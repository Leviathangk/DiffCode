//! Flows the styled runs of source lines into rows: where text wraps, where a picture stands in its line, how
//! tall each line is, and from that where the caret is for a place in the text and which place a point is at.
//!
//! The unit is a block: one source line, or several that flow as one paragraph (inside rendered HTML). Places in a
//! block are bytes counted from its start, so a block that only moved (something was typed above it) is kept as
//! it is.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use super::figure::Figure;
use super::math::MathCache;
use super::model::{Attrs, BoxContent, LineAlign, LineLook, MdBox, MdMetrics, Measure, Pictures, Reveal, Runs, StyledLine};
use crate::geom::{Color, Point, Rect, Size};
use crate::paint::{Backend, ColorRun, Font, TextRequest, TextStyle};

/// Where each character of a piece of text starts when laid out on one line (byte offset and x), then its end.
pub type Advances = Rc<[(u32, f32)]>;

/// Text laid out once to learn where its characters start, kept by text and face.
#[derive(Default)]
pub struct MeasureCache {
    by_font: HashMap<Font, HashMap<Box<str>, Advances>>,
    count: usize,
}

impl MeasureCache {
    /// Characters kept in all; past that everything is dropped and measured again as it is needed.
    const LIMIT: usize = 1_500_000;

    pub fn advances(&mut self, backend: &dyn Backend, text: &str, font: Font) -> Advances {
        if let Some(found) = self.by_font.get(&font).and_then(|m| m.get(text)) {
            return found.clone();
        }
        let style = TextStyle::new(font);
        let layout = backend.layout(&TextRequest { text: Arc::from(text), style, runs: Vec::new(), bold_ranges: Vec::new() });
        let advances: Advances = layout.clusters(text).into_iter().map(|(byte, x)| (byte as u32, x)).collect::<Vec<_>>().into();
        if self.count > Self::LIMIT {
            self.clear();
        }
        self.count += advances.len();
        self.by_font.entry(font).or_default().insert(text.into(), advances.clone());
        advances
    }

    pub fn clear(&mut self) {
        self.by_font.clear();
        self.count = 0;
    }
}

/// Measures text for the styler (a badge's, a placeholder's width).
pub struct Measurer<'a> {
    pub backend: &'a dyn Backend,
    pub cache: &'a mut MeasureCache,
}

impl Measure for Measurer<'_> {
    fn text_width(&mut self, text: &str, font: Font) -> f32 {
        self.cache.advances(self.backend, text, font).last().map_or(0.0, |end| end.1)
    }
}

/// What a source of lines says of them, for laying them out. The styler is one.
pub trait LineSource {
    fn text(&self) -> &str;
    fn line_count(&self) -> usize;
    /// The bytes of a line, without its line break.
    fn line_range(&self, index: usize) -> Range<usize>;
    /// Everything a line's look depends on, as one number: two lines with the same key are laid out alike.
    fn key(&self, index: usize, reveal: &Reveal) -> u64;
    /// Whether the next line flows on from this one.
    fn joins_next(&self, index: usize, reveal: &Reveal) -> bool;
    /// `width`: how wide the text may be (a picture is no wider than what is left of it after the line's indent).
    fn style(&mut self, index: usize, reveal: &Reveal, width: f32, pictures: &mut dyn Pictures, measure: &mut dyn Measure) -> StyledLine;
    fn table_cells(&mut self, table: usize, reveal: &Reveal, pictures: &mut dyn Pictures) -> TableCells;
}

/// The cells of a table as they read: the header's first. A row may have fewer cells than the header.
#[derive(Clone, Debug, Default)]
pub struct TableCells {
    pub rows: Vec<Vec<TableCell>>,
    pub alignments: Vec<LineAlign>,
    /// The cell being edited (row, column), which shows as written.
    pub open: Option<(usize, usize)>,
    /// The table's lines in the document.
    pub range: Range<usize>,
}

#[derive(Clone, Debug)]
pub struct TableCell {
    /// The cell's text, the markers in it hidden. Empty for an empty cell.
    pub runs: Runs,
    /// Where the cell's text is in the document (an empty cell's is where its text would go).
    pub source: Range<usize>,
    /// Shown in place of the text: the cell is a picture and nothing else.
    pub picture: Option<(PathBuf, Size)>,
}

// MARK: - Pieces

#[derive(Clone, Debug)]
pub enum PieceKind {
    Text,
    Box(MdBox),
    /// A table, laid out.
    Table(Rc<TableLayout>),
    /// A formula or a diagram, laid out (#42).
    Figure(Rc<Figure>),
    /// The room between two source lines that flow as one.
    Join,
}

/// A stretch of a block drawn in one way: text in one face, or something that stands in the text's place.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Bytes counted from the block's start.
    pub source: Range<u32>,
    pub kind: PieceKind,
    pub font: Font,
    /// The colour of each part of it, as bytes of the piece's own text, in order.
    pub colors: Vec<ColorRun>,
    pub chip: bool,
    pub link: Option<Arc<str>>,
    pub strike: bool,
    pub underline: bool,
    pub marked: bool,
    pub rise: f32,
    /// Where its characters start (bytes of the piece); empty for what is not text.
    pub advances: Advances,
}

impl Piece {
    fn of(attrs: &Attrs, source: Range<u32>, kind: PieceKind) -> Piece {
        Piece {
            colors: vec![ColorRun { range: 0..source.end - source.start, color: attrs.color }],
            source,
            kind,
            font: attrs.font,
            chip: attrs.chip,
            link: attrs.link.clone(),
            strike: attrs.strike,
            underline: attrs.underline,
            marked: attrs.marked,
            rise: attrs.rise,
            advances: Rc::from(Vec::new()),
        }
    }

    fn continues(&self, attrs: &Attrs, start: u32) -> bool {
        matches!(self.kind, PieceKind::Text)
            && self.source.end == start
            && self.font == attrs.font
            && self.chip == attrs.chip
            && self.link == attrs.link
            && self.strike == attrs.strike
            && self.underline == attrs.underline
            && self.marked == attrs.marked
            && self.rise == attrs.rise
    }

    /// The x of a byte of the piece, counted from where the piece starts when it is all on one line.
    fn x_at(&self, byte: u32) -> f32 {
        let i = self.advances.partition_point(|a| a.0 < byte);
        self.advances.get(i).or(self.advances.last()).map_or(0.0, |a| a.1)
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, PieceKind::Text)
    }

    /// The colour at a byte of the piece.
    pub fn color_at(&self, byte: u32) -> Color {
        self.colors.iter().find(|c| c.range.contains(&byte)).or(self.colors.last()).map_or(Color::hex(0), |c| c.color)
    }
}

/// The pieces of runs, what is hidden left out. `base` is where the block starts in the document.
fn pieces_of(runs: &Runs, base: usize, into: &mut Vec<Piece>) {
    for run in &runs.runs {
        if run.attrs.hidden {
            continue;
        }
        let source = (run.range.start - base) as u32..(run.range.end - base) as u32;
        if let Some(boxed) = &run.attrs.boxed {
            into.push(Piece::of(&run.attrs, source, PieceKind::Box(boxed.clone())));
            continue;
        }
        match into.last_mut() {
            Some(last) if last.continues(&run.attrs, source.start) => {
                let from = last.source.end - last.source.start;
                let to = source.end - last.source.start;
                match last.colors.last_mut() {
                    Some(c) if c.color == run.attrs.color => c.range.end = to,
                    _ => last.colors.push(ColorRun { range: from..to, color: run.attrs.color }),
                }
                last.source.end = source.end;
            }
            _ => into.push(Piece::of(&run.attrs, source, PieceKind::Text)),
        }
    }
}

// MARK: - Flow

/// A part of a piece on one row.
#[derive(Clone, Debug, PartialEq)]
pub struct Frag {
    pub piece: u32,
    /// Bytes counted from the block's start.
    pub bytes: Range<u32>,
    pub x: f32,
    pub w: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// From the top of the block.
    pub top: f32,
    pub height: f32,
    /// From the row's top.
    pub baseline: f32,
    /// Which of the block's frags are on it.
    pub frags: Range<u32>,
    /// Where its text starts and how wide it is, the spaces it ends with not counted.
    pub x: f32,
    pub width: f32,
    /// The bytes of the block it shows, what is hidden before and after its text included.
    pub bytes: Range<u32>,
    /// Where its text ends, before the spaces it wraps at.
    pub text_end: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    /// A character of a script written without spaces: a row may end before and after it.
    Wide,
    /// Punctuation that does not start a row.
    Closing,
    /// The same, of a script written without spaces: a row may end after it, whatever comes next.
    WideClosing,
    /// Punctuation that does not end a row.
    Opening,
    Other,
    Box,
}

struct Item {
    piece: u32,
    bytes: Range<u32>,
    w: f32,
    class: Class,
}

fn class_of(c: char) -> Class {
    match c {
        ' ' | '\t' => Class::Space,
        '，' | '。' | '、' | '；' | '：' | '？' | '！' | '）' | '」' | '』' | '】' | '》' | '〉' | '〕' | '］' | '｝' | '％' => Class::WideClosing,
        '”' | '’' | '…' | ')' | ']' | '}' | ',' | '.' | ';' | ':' | '!' | '?' | '%' => Class::Closing,
        '（' | '「' | '『' | '【' | '《' | '〈' | '〔' | '［' | '｛' | '“' | '‘' | '(' | '[' | '{' => Class::Opening,
        '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}' => {
            Class::Wide
        }
        _ => Class::Other,
    }
}

/// Whether a row may end between two items next to each other.
fn may_break(before: Class, after: Class) -> bool {
    match (before, after) {
        (_, Class::Space) | (_, Class::Closing) | (_, Class::WideClosing) => false,
        (Class::Opening, _) => false,
        (Class::Space, _) => true,
        (Class::Box, _) | (_, Class::Box) => true,
        (Class::Wide, _) | (_, Class::Wide) => true,
        (Class::WideClosing, _) => true,
        _ => false,
    }
}

/// Rows of items that fit `width`: where a row ends (the index of the item the next one starts with).
fn row_ends(items: &[Item], width: f32) -> Vec<usize> {
    let mut ends = Vec::new();
    let mut row_start = 0;
    let mut x = 0.0f32;
    let mut last_break: Option<usize> = None;
    for k in 0..items.len() {
        let allowed = k > row_start && may_break(items[k - 1].class, items[k].class);
        if allowed {
            last_break = Some(k);
        }
        // Spaces at the end of a row hang over its edge.
        if items[k].class != Class::Space && x + items[k].w > width + 0.01 && k > row_start {
            let at = last_break.filter(|b| *b > row_start).unwrap_or(k);
            ends.push(at);
            x = items[at..k].iter().map(|i| i.w).sum();
            row_start = at;
            last_break = None;
        }
        x += items[k].w;
    }
    ends.push(items.len());
    ends
}

/// Pieces flowed into rows.
#[derive(Clone, Debug, Default)]
pub struct Flow {
    pub pieces: Vec<Piece>,
    pub frags: Vec<Frag>,
    pub rows: Vec<Row>,
    /// The widest row, and all the rows' height.
    pub width: f32,
    pub height: f32,
}

/// How the rows of a flow are placed.
struct RowRules {
    width: f32,
    height: f32,
    font: Font,
    align: LineAlign,
    /// Added to every x: where the text starts.
    left: f32,
    /// Room above the first row and below the last.
    before: f32,
    after: f32,
}

/// How far the background of code reaches past its text, on either side.
pub const CHIP_PADDING: f32 = 4.0;

fn centred_baseline(backend: &dyn Backend, font: Font, height: f32) -> f32 {
    let m = backend.metrics(font);
    ((height - (m.ascent + m.descent)) / 2.0 + m.ascent).round()
}

impl Flow {
    /// Flows `pieces` (their text is `text` from `base` on). `len` is the length of what they stand for.
    fn build(mut pieces: Vec<Piece>, text: &str, base: usize, len: u32, rules: &RowRules, backend: &dyn Backend, measures: &mut MeasureCache) -> Flow {
        let mut items: Vec<Item> = Vec::new();
        for (index, piece) in pieces.iter_mut().enumerate() {
            match &piece.kind {
                PieceKind::Text => {
                    let slice = &text[base + piece.source.start as usize..base + piece.source.end as usize];
                    piece.advances = measures.advances(backend, slice, piece.font);
                    for pair in piece.advances.windows(2) {
                        let c = slice[pair[0].0 as usize..].chars().next().unwrap_or(' ');
                        items.push(Item {
                            piece: index as u32,
                            bytes: piece.source.start + pair[0].0..piece.source.start + pair[1].0,
                            w: (pair[1].1 - pair[0].1).max(0.0),
                            class: class_of(c),
                        });
                    }
                }
                PieceKind::Box(b) => {
                    let class = if b.content == BoxContent::Spacer { Class::Other } else { Class::Box };
                    items.push(Item { piece: index as u32, bytes: piece.source.clone(), w: b.size.w, class });
                }
                PieceKind::Table(table) => items.push(Item { piece: index as u32, bytes: piece.source.clone(), w: table.size.w, class: Class::Box }),
                PieceKind::Figure(figure) => items.push(Item { piece: index as u32, bytes: piece.source.clone(), w: figure.size.w, class: Class::Box }),
                PieceKind::Join => items.push(Item { piece: index as u32, bytes: piece.source.clone(), w: (rules.font.size * 0.3).round(), class: Class::Space }),
            }
        }

        let line_baseline = centred_baseline(backend, rules.font, rules.height);
        let ends = row_ends(&items, rules.width.max(1.0));
        let mut flow = Flow { pieces, ..Flow::default() };
        let mut start = 0;
        let mut top = 0.0f32;
        let count = ends.len();
        for (r, end) in ends.into_iter().enumerate() {
            let row_items = &items[start..end];
            let (mut height, mut baseline) = (rules.height, line_baseline);
            // Something taller than the text stands in this row.
            for item in row_items {
                let (size, descent) = match &flow.pieces[item.piece as usize].kind {
                    PieceKind::Box(b) if b.size.h > 0.0 => (b.size, b.descent()),
                    PieceKind::Table(t) => (t.size, 0.0),
                    PieceKind::Figure(f) => (f.size, f.descent),
                    _ => continue,
                };
                let rise = size.h - descent + 3.0;
                if rise > baseline {
                    height += rise - baseline;
                    baseline = rise;
                }
                let fall = descent + 3.0;
                if fall > height - baseline {
                    height = baseline + fall;
                }
            }
            let before = if r == 0 { rules.before } else { 0.0 };
            let after = if r + 1 == count { rules.after } else { 0.0 };
            // The row's width, without the spaces it ends with.
            let shown = row_items.iter().rposition(|i| i.class != Class::Space).map_or(0, |i| i + 1);
            let width: f32 = row_items[..shown].iter().map(|i| i.w).sum();
            let shift = match rules.align {
                LineAlign::Left => 0.0,
                LineAlign::Center => ((rules.width - width) / 2.0).max(0.0).round(),
                LineAlign::Right => (rules.width - width).max(0.0).round(),
            };
            // Code a row starts with keeps its background in the column: the row starts that much further in.
            let leads = rules.align == LineAlign::Left && row_items.first().is_some_and(|item| flow.pieces[item.piece as usize].chip);
            let shift = shift + if leads { CHIP_PADDING } else { 0.0 };
            let first_frag = flow.frags.len() as u32;
            let mut x = rules.left + shift;
            for item in row_items {
                let on_this_row = flow.frags.len() as u32 > first_frag;
                match flow.frags.last_mut() {
                    Some(last) if on_this_row && last.piece == item.piece && last.bytes.end == item.bytes.start => {
                        last.bytes.end = item.bytes.end;
                        last.w += item.w;
                    }
                    _ => flow.frags.push(Frag { piece: item.piece, bytes: item.bytes.clone(), x, w: item.w }),
                }
                x += item.w;
            }
            let from = if r == 0 { 0 } else { row_items.first().map_or(len, |i| i.bytes.start) };
            let to = if r + 1 == count { len } else { items[end].bytes.start };
            let text_end = if r + 1 == count { len } else { row_items[..shown].last().map_or(from, |i| i.bytes.end) };
            flow.rows.push(Row {
                top: top + before,
                height,
                baseline,
                frags: first_frag..flow.frags.len() as u32,
                x: rules.left + shift,
                width,
                bytes: from..to,
                text_end,
            });
            flow.width = flow.width.max(width);
            top += before + height + after;
            start = end;
        }
        flow.height = top;
        flow
    }

    /// Rectangles covering a range of the flow's bytes, one for each row it reaches, from the flow's top left. `len`:
    /// how long what the flow stands for is.
    pub(crate) fn range_rects(&self, range: Range<u32>, len: u32, into: &mut Vec<Rect>) {
        for (r, row) in self.rows.iter().enumerate() {
            let (from, to) = (row.bytes.start, row.bytes.end);
            if to < range.start || from >= range.end || (to == range.start && r + 1 < self.rows.len()) {
                continue;
            }
            let a = if range.start > from { self.x_of(range.start, r) } else { row.x };
            let mut b = if range.end < to { self.x_of(range.end, r) } else { (row.x + row.width).max(a) };
            // The selection goes on past the end of the line: a little of the line break shows as selected.
            if range.end > to && (r + 1 < self.rows.len() || range.end > len) {
                b += 6.0;
            }
            if b > a {
                into.push(Rect::new(a, row.top, b - a, row.height));
            }
        }
    }

    fn row_of(&self, byte: u32) -> usize {
        // The last row that starts at or before the byte: at the place a row wraps, the caret is on the new row.
        self.rows.partition_point(|r| r.bytes.start <= byte).saturating_sub(1)
    }

    /// The x of a byte on its row.
    fn x_of(&self, byte: u32, row: usize) -> f32 {
        let Some(r) = self.rows.get(row) else { return 0.0 };
        let frags = &self.frags[r.frags.start as usize..r.frags.end as usize];
        // The last frag that starts at or before the byte.
        let i = frags.partition_point(|f| f.bytes.start <= byte);
        let Some(frag) = i.checked_sub(1).map(|i| &frags[i]) else {
            return frags.first().map_or(r.x, |f| f.x);
        };
        if byte >= frag.bytes.end {
            return frag.x + frag.w;
        }
        let piece = &self.pieces[frag.piece as usize];
        if !piece.is_text() {
            return frag.x;
        }
        frag.x + piece.x_at(byte - piece.source.start) - piece.x_at(frag.bytes.start - piece.source.start)
    }

    /// The byte closest to a point given from the flow's top left.
    pub(crate) fn byte_at(&self, p: Point) -> u32 {
        let Some(row) = self.rows.iter().rposition(|r| p.y >= r.top).map(|i| &self.rows[i]).or(self.rows.first()) else { return 0 };
        let frags = &self.frags[row.frags.start as usize..row.frags.end as usize];
        let Some(frag) = frags.iter().rev().find(|f| p.x >= f.x).or(frags.first()) else { return row.bytes.start };
        if p.x <= frag.x {
            return frag.bytes.start;
        }
        if p.x >= frag.x + frag.w {
            // Past the end of the row: before the space the row wraps at, not after it (which is the next row).
            return frag.bytes.end.min(row.text_end.max(frag.bytes.start));
        }
        let piece = &self.pieces[frag.piece as usize];
        if !piece.is_text() {
            return if p.x < frag.x + frag.w / 2.0 { frag.bytes.start } else { frag.bytes.end };
        }
        let origin = piece.x_at(frag.bytes.start - piece.source.start);
        let target = p.x - frag.x + origin;
        let (from, to) = (frag.bytes.start - piece.source.start, frag.bytes.end - piece.source.start);
        let mut best = (frag.bytes.start, f32::MAX);
        for a in piece.advances.iter().filter(|a| a.0 >= from && a.0 <= to) {
            let distance = (a.1 - target).abs();
            if distance < best.1 {
                best = (piece.source.start + a.0, distance);
            }
        }
        best.0
    }
}

/// The runs of one line of `text` (bytes counted from its start) flowed into rows `width` wide, each at least
/// `line_height` tall: text drawn on its own, outside a page, as a commit's message is (#129).
pub(crate) fn flow_line(runs: &Runs, text: &str, width: f32, line_height: f32, font: Font, backend: &dyn Backend, measures: &mut MeasureCache) -> Flow {
    let mut pieces = Vec::new();
    pieces_of(runs, 0, &mut pieces);
    let rules = RowRules { width, height: line_height, font, align: LineAlign::Left, left: 0.0, before: 0.0, after: 0.0 };
    Flow::build(pieces, text, 0, text.len() as u32, &rules, backend, measures)
}

// MARK: - Tables

#[derive(Clone, Debug)]
pub struct CellLayout {
    pub flow: Flow,
    /// Where the cell's text starts, from the start of the table's block, for the flow's bytes. (Not from the
    /// start of the document: a table that only moved keeps its layout.)
    pub base: usize,
    /// The cell's text, from the start of the table's block; None for a cell its row does not have.
    pub source: Option<Range<usize>>,
    pub picture: Option<(PathBuf, Size)>,
}

/// A table as it is drawn: its cells flowed into their columns.
#[derive(Clone, Debug, Default)]
pub struct TableLayout {
    /// The header first.
    pub cells: Vec<Vec<CellLayout>>,
    pub columns: Vec<f32>,
    pub rows: Vec<f32>,
    pub size: Size,
    /// A header of empty cells takes no room: the table is one of pictures or of plain rows.
    pub empty_header: bool,
    /// The cell being edited (row, column).
    pub open: Option<(usize, usize)>,
    /// The table's lines, from the start of its block.
    pub bytes: Range<usize>,
}

impl TableLayout {
    pub const PADDING_X: f32 = 12.0;
    pub const PADDING_Y: f32 = 7.0;
    /// The widest a picture is asked to be before the table is fitted into the page.
    const PICTURE_WIDTH: f32 = 420.0;

    /// The size a picture is drawn at in a column this wide.
    pub fn fitted(size: Size, width: f32) -> Size {
        let scale = (width / size.w.max(1.0)).min(1.0);
        Size::new((size.w * scale).round(), (size.h * scale).round())
    }

    /// `text` is the document's and `start` where the table's block starts in it.
    fn build(cells: &TableCells, text: &str, start: usize, available: f32, cx: &mut LayoutContext) -> TableLayout {
        let (metrics, backend, measures) = (cx.metrics, cx.backend, &mut *cx.measures);
        let count = cells.alignments.len().max(1);
        let rules = |width: f32, align: LineAlign| RowRules { width, height: metrics.line_height, font: metrics.body, align, left: 0.0, before: 0.0, after: 0.0 };
        let flow_of = |cell: &TableCell, width: f32, align: LineAlign, measures: &mut MeasureCache| {
            let range = cell.runs.range();
            let mut pieces = Vec::new();
            pieces_of(&cell.runs, range.start, &mut pieces);
            Flow::build(pieces, text, range.start, (range.end - range.start) as u32, &rules(width, align), backend, measures)
        };
        let align = |column: usize| cells.alignments.get(column).copied().unwrap_or_default();
        // The width each column would like: its longest cell on one line.
        let mut natural = vec![0.0f32; count];
        for row in &cells.rows {
            for (column, cell) in row.iter().enumerate().take(count) {
                let wanted = match &cell.picture {
                    Some((_, size)) => size.w.min(Self::PICTURE_WIDTH),
                    None => flow_of(cell, f32::MAX, LineAlign::Left, measures).width.ceil() + 1.0,
                };
                natural[column] = natural[column].max(wanted);
            }
        }
        let natural: Vec<f32> = natural.iter().map(|w| w.max(24.0) + Self::PADDING_X * 2.0).collect();
        let mut widths = natural.clone();
        if natural.iter().sum::<f32>() > available {
            // The narrow columns keep their width; the rest share what is left equally.
            let floor = Self::PADDING_X * 2.0 + 40.0;
            let mut left = available.max(floor * count as f32);
            let mut open: Vec<usize> = (0..count).collect();
            open.sort_by(|a, b| natural[*a].total_cmp(&natural[*b]));
            while let Some(&narrowest) = open.first() {
                let share = (left / open.len() as f32).floor();
                if natural[narrowest] <= share {
                    widths[narrowest] = natural[narrowest];
                    left -= natural[narrowest];
                    open.remove(0);
                } else {
                    for column in &open {
                        widths[*column] = share.max(floor);
                    }
                    break;
                }
            }
        }
        let empty_header = cells.rows.first().is_some_and(|row| row.iter().all(|c| c.runs.runs.is_empty() && c.picture.is_none()));
        let mut laid: Vec<Vec<CellLayout>> = Vec::new();
        let mut heights = Vec::new();
        for (index, row) in cells.rows.iter().enumerate() {
            let mut line = Vec::new();
            let mut height = 0.0f32;
            for (column, width) in widths.iter().enumerate() {
                let inner = width - Self::PADDING_X * 2.0;
                let cell = row.get(column);
                let flow = cell.map_or_else(Flow::default, |c| flow_of(c, inner, align(column), measures));
                let picture = cell.and_then(|c| c.picture.clone());
                height = height.max(match &picture {
                    Some((_, size)) => Self::fitted(*size, inner).h,
                    None => flow.height,
                });
                let source = cell.map(|c| c.source.start.saturating_sub(start)..c.source.end.saturating_sub(start));
                line.push(CellLayout { flow, base: source.as_ref().map_or(0, |s| s.start), source, picture });
            }
            heights.push(if index == 0 && empty_header { 0.0 } else { height.max(16.0) + Self::PADDING_Y * 2.0 });
            laid.push(line);
        }
        let size = Size::new(widths.iter().sum(), heights.iter().sum());
        let bytes = cells.range.start.saturating_sub(start)..cells.range.end.saturating_sub(start);
        TableLayout { cells: laid, columns: widths, rows: heights, size, empty_header, open: cells.open, bytes }
    }

    /// A cell's rectangle, from the table's top left.
    pub fn cell_rect(&self, row: usize, column: usize) -> Rect {
        let x: f32 = self.columns[..column.min(self.columns.len())].iter().sum();
        let y: f32 = self.rows[..row.min(self.rows.len())].iter().sum();
        Rect::new(x, y, self.columns.get(column).copied().unwrap_or(0.0), self.rows.get(row).copied().unwrap_or(0.0))
    }

    /// Where a cell's text starts, from the table's top left.
    pub fn text_origin(&self, row: usize, column: usize) -> Point {
        let rect = self.cell_rect(row, column);
        Point::new(rect.x + Self::PADDING_X, rect.y + Self::PADDING_Y)
    }

    /// The cells that show and have text, in reading order: (row, column, text from the block's start).
    pub fn text_cells(&self) -> impl Iterator<Item = (usize, usize, Range<usize>)> + '_ {
        self.cells.iter().enumerate().filter(|(row, _)| self.rows[*row] > 0.0).flat_map(|(row, cells)| {
            cells.iter().enumerate().filter_map(move |(column, cell)| cell.source.clone().map(|source| (row, column, source)))
        })
    }

    /// The cell whose text holds a byte (from the block's start, the text's ends included), else the closest one.
    pub fn cell_of(&self, byte: usize) -> Option<(usize, usize)> {
        let mut best: Option<((usize, usize), usize)> = None;
        for (row, column, source) in self.text_cells() {
            let distance = if byte < source.start {
                source.start - byte
            } else {
                byte.saturating_sub(source.end)
            };
            if best.is_none_or(|(_, d)| distance < d) {
                best = Some(((row, column), distance));
            }
        }
        best.map(|(cell, _)| cell)
    }

    /// The byte of the block's text closest to a point given from the table's top left: in the cell under it (a
    /// point outside the table is taken to the cell nearest it).
    pub fn byte_at(&self, p: Point) -> Option<usize> {
        let inside = Point::new(p.x.clamp(0.0, (self.size.w - 0.01).max(0.0)), p.y.clamp(0.0, (self.size.h - 0.01).max(0.0)));
        let (row, column) = self.cell_at(inside)?;
        let cell = self.cells.get(row)?.get(column)?;
        match &cell.source {
            Some(source) => {
                let origin = self.text_origin(row, column);
                let byte = cell.flow.byte_at(Point::new(p.x - origin.x, p.y - origin.y)) as usize;
                Some((cell.base + byte).min(source.end))
            }
            // A cell its row does not have: the end of the row's last one.
            None => self.cells[row].iter().rev().find_map(|c| c.source.as_ref().map(|s| s.end)),
        }
    }

    /// Where the caret stands for a byte in one of its cells, from the table's top left.
    pub fn caret(&self, byte: usize) -> Option<CaretPlace> {
        let (row, column) = self.cell_of(byte)?;
        let cell = &self.cells[row][column];
        let source = cell.source.clone()?;
        let at = (byte.clamp(source.start, source.end) - cell.base) as u32;
        let origin = self.text_origin(row, column);
        let r = cell.flow.row_of(at);
        let found = cell.flow.rows.get(r)?;
        Some(CaretPlace { x: origin.x + cell.flow.x_of(at, r), top: origin.y + found.top, height: found.height, baseline: found.baseline })
    }

    /// Rectangles covering what of a range of the block's text is in its cells: a cell the range goes past on either
    /// side is covered whole.
    fn range_rects(&self, range: Range<usize>, into: &mut Vec<Rect>) {
        for (row, column, source) in self.text_cells() {
            if range.end < source.start || range.start > source.end {
                continue;
            }
            let rect = self.cell_rect(row, column);
            if range.start <= source.start && range.end >= source.end && (range.start < source.start || range.end > source.end || source.is_empty()) {
                into.push(rect.inset(1.0));
                continue;
            }
            let cell = &self.cells[row][column];
            let (a, b) = (range.start.max(source.start) - cell.base, range.end.min(source.end) - cell.base);
            if a < b {
                let origin = self.text_origin(row, column);
                let mut rects = Vec::new();
                cell.flow.range_rects(a as u32..b as u32, (source.end - source.start) as u32, &mut rects);
                into.extend(rects.into_iter().map(|r| r.offset(origin.x, origin.y)));
            }
        }
    }

    /// The cell at a point counted from the table's top left corner.
    pub fn cell_at(&self, p: Point) -> Option<(usize, usize)> {
        if p.x < 0.0 || p.y < 0.0 || p.x >= self.size.w || p.y >= self.size.h {
            return None;
        }
        let (mut row, mut y) = (0, 0.0);
        while row + 1 < self.rows.len() && p.y >= y + self.rows[row] {
            y += self.rows[row];
            row += 1;
        }
        let (mut column, mut x) = (0, 0.0);
        while column + 1 < self.columns.len() && p.x >= x + self.columns[column] {
            x += self.columns[column];
            column += 1;
        }
        Some((row, column))
    }
}

// MARK: - Blocks

/// One source line laid out, or several that flow as one paragraph.
#[derive(Clone, Debug)]
pub struct BlockLayout {
    /// Where each of its lines starts in bytes from the block's start, then the block's length (without the
    /// line break after its last line).
    pub line_starts: Vec<u32>,
    /// The look of each of its lines; what is drawn around the block is the first line's.
    pub looks: Vec<LineLook>,
    pub flow: Flow,
    pub height: f32,
    /// A formula or a diagram drawn under the source it is typed in (#42).
    pub preview: Option<Rc<Preview>>,
}

/// What a block of source being typed in makes, drawn under it (#42).
#[derive(Debug)]
pub struct Preview {
    pub figure: Figure,
    /// Its top left, from the block's.
    pub origin: Point,
    /// What it adds to the block's height.
    pub room: f32,
}

/// The room above a preview and below it.
const PREVIEW_GAP: f32 = 10.0;

impl BlockLayout {
    pub fn line_count(&self) -> usize {
        self.looks.len()
    }

    pub fn len(&self) -> u32 {
        *self.line_starts.last().unwrap_or(&0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn look(&self) -> &LineLook {
        &self.looks[0]
    }
}

/// Where the caret stands, down the page from the layout's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaretPlace {
    pub x: f32,
    /// The top of the row it is on, the row's height, and the baseline from that top.
    pub top: f32,
    pub height: f32,
    pub baseline: f32,
}

/// A whole document laid out at one width.
#[derive(Default)]
pub struct DocLayout {
    pub blocks: Vec<Rc<BlockLayout>>,
    /// The first line of each block, and the number of lines at the end.
    pub first_lines: Vec<usize>,
    /// Where each block starts in the document (bytes), and the document's length at the end.
    pub starts: Vec<usize>,
    /// Where each block starts down the page, and the whole height at the end.
    pub tops: Vec<f32>,
    pub width: f32,
    /// The blocks by what they were laid out from, so that the next layout keeps those that did not change.
    kept: HashMap<u64, Rc<BlockLayout>>,
}

/// What laying out needs besides the lines.
pub struct LayoutContext<'a> {
    pub backend: &'a dyn Backend,
    pub measures: &'a mut MeasureCache,
    pub pictures: &'a mut dyn Pictures,
    pub metrics: &'a MdMetrics,
    /// The text formulas are set in.
    pub math: &'a mut MathCache,
}

impl DocLayout {
    /// Lays the lines out at `width`, keeping the blocks of `self` that are the same as before.
    pub fn update(&mut self, source: &mut dyn LineSource, reveal: &Reveal, width: f32, cx: &mut LayoutContext) {
        let count = source.line_count();
        let mut kept: HashMap<u64, Rc<BlockLayout>> = HashMap::new();
        self.blocks.clear();
        self.first_lines.clear();
        self.starts.clear();
        self.tops.clear();
        self.width = width;
        let mut top = 0.0f32;
        let mut line = 0;
        while line < count {
            let mut end = line + 1;
            while end < count && source.joins_next(end - 1, reveal) {
                end += 1;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            width.to_bits().hash(&mut hasher);
            for index in line..end {
                source.key(index, reveal).hash(&mut hasher);
            }
            let key = hasher.finish();
            let block = match self.kept.get(&key).or(kept.get(&key)) {
                Some(found) => found.clone(),
                None => Rc::new(Self::block(source, line..end, reveal, width, cx)),
            };
            kept.insert(key, block.clone());
            self.first_lines.push(line);
            self.starts.push(source.line_range(line).start);
            self.tops.push(top);
            top += block.height;
            self.blocks.push(block);
            line = end;
        }
        self.first_lines.push(count);
        self.starts.push(source.text().len());
        self.tops.push(top);
        self.kept = kept;
    }

    fn block(source: &mut dyn LineSource, lines: Range<usize>, reveal: &Reveal, width: f32, cx: &mut LayoutContext) -> BlockLayout {
        let base = source.line_range(lines.start).start;
        let mut looks = Vec::new();
        let mut line_starts = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();
        for index in lines.clone() {
            let range = source.line_range(index);
            let styled = {
                let mut measurer = Measurer { backend: cx.backend, cache: cx.measures };
                source.style(index, reveal, width, cx.pictures, &mut measurer)
            };
            line_starts.push((range.start - base) as u32);
            pieces_of(&styled.runs, base, &mut pieces);
            if index + 1 < lines.end {
                // The line break stands for a little room.
                let at = (range.end - base) as u32;
                let mut join = Piece::of(&Attrs::plain(styled.look.font, Color::hex(0)), at..at + 1, PieceKind::Join);
                join.colors.clear();
                pieces.push(join);
            }
            looks.push(styled.look);
        }
        let len = (source.line_range(lines.end - 1).end - base) as u32;
        line_starts.push(len);
        let look = looks[0].clone();
        let inner = (width - look.indent - look.padding * 2.0).max(40.0);
        // A table, a formula or a diagram is laid out before the line it stands in, which is as tall as it.
        for piece in &mut pieces {
            let PieceKind::Box(MdBox { content, .. }) = &piece.kind else { continue };
            if let BoxContent::Table(table) = content {
                let cells = source.table_cells(*table, reveal, cx.pictures);
                let layout = TableLayout::build(&cells, source.text(), base, inner.max(120.0), cx);
                piece.kind = PieceKind::Table(Rc::new(layout));
            } else if let Some(figure) = Figure::lay_out(content, piece.font, cx.metrics.mono, inner, cx.backend, cx.math) {
                piece.kind = PieceKind::Figure(Rc::new(figure));
            }
        }
        let after = looks.last().map_or(0.0, |l| l.space_after);
        if look.collapsed && pieces.is_empty() {
            // Nothing of it shows: it is as tall as its look says (a hidden fence is a block's padding) and has no rows.
            let height = if look.height < 1.0 { 0.0 } else { look.height };
            return BlockLayout { line_starts, looks, flow: Flow::default(), height: look.gap_before + look.space_before + height + after, preview: None };
        }
        let rules = RowRules {
            width: inner,
            height: look.height,
            font: look.font,
            align: look.align,
            left: look.indent + look.padding,
            before: look.gap_before + look.space_before,
            after,
        };
        let flow = Flow::build(pieces, source.text(), base, len, &rules, cx.backend, cx.measures);
        let mut height = flow.height;
        let last = looks.last().unwrap_or(&look);
        let preview = last.preview.as_ref().and_then(|content| {
            let figure = Figure::lay_out(content, cx.metrics.body, cx.metrics.mono, inner, cx.backend, cx.math)?;
            let room = PREVIEW_GAP * 2.0 + figure.size.h;
            Some(Rc::new(Preview { origin: Point::new(last.indent + last.padding, height + PREVIEW_GAP), room, figure }))
        });
        height += preview.as_ref().map_or(0.0, |preview| preview.room);
        BlockLayout { line_starts, looks, flow, height, preview }
    }

    pub fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    pub fn line_count(&self) -> usize {
        self.first_lines.last().copied().unwrap_or(0)
    }

    /// The block a line is in.
    pub fn block_of_line(&self, line: usize) -> usize {
        self.first_lines[..self.blocks.len()].partition_point(|first| *first <= line).saturating_sub(1)
    }

    /// The block a byte of the document is in (the line break after a block counts as its end).
    pub fn block_of_offset(&self, offset: usize) -> usize {
        self.starts[..self.blocks.len()].partition_point(|start| *start <= offset).saturating_sub(1)
    }

    /// The block at a height down the page.
    pub fn block_at(&self, y: f32) -> usize {
        self.tops[..self.blocks.len()].partition_point(|top| *top <= y).saturating_sub(1)
    }

    /// The blocks that show between two heights.
    pub fn blocks_between(&self, top: f32, bottom: f32) -> Range<usize> {
        if self.blocks.is_empty() {
            return 0..0;
        }
        let first = self.block_at(top);
        let mut last = first;
        while last < self.blocks.len() && self.tops[last] < bottom {
            last += 1;
        }
        first..last
    }

    pub fn block_rect(&self, block: usize) -> Rect {
        Rect::new(0.0, self.tops[block], self.width, self.blocks[block].height)
    }

    /// The part of the page a line takes: its block's.
    pub fn line_rect(&self, line: usize) -> Rect {
        if self.blocks.is_empty() {
            return Rect::new(0.0, 0.0, self.width, 0.0);
        }
        self.block_rect(self.block_of_line(line.min(self.line_count().saturating_sub(1))))
    }

    /// Where a row of a table drawn as one is (the header is row 0), for a table that stands on `header_line`;
    /// None while it shows as written.
    pub fn table_row_rect(&self, header_line: usize, row: usize) -> Option<Rect> {
        if self.blocks.is_empty() || header_line >= self.line_count() {
            return None;
        }
        let index = self.block_of_line(header_line);
        let block = &self.blocks[index];
        for flow_row in &block.flow.rows {
            for frag in &block.flow.frags[flow_row.frags.start as usize..flow_row.frags.end as usize] {
                let piece = &block.flow.pieces[frag.piece as usize];
                let PieceKind::Table(table) = &piece.kind else { continue };
                let frame = frag_rect(flow_row, frag, piece).offset(0.0, self.tops[index]);
                let Some(height) = table.rows.get(row) else { return Some(frame) };
                let above: f32 = table.rows[..row].iter().sum();
                return Some(Rect::new(frame.x, frame.y + above, frame.w, *height));
            }
        }
        None
    }

    /// The table a block draws as one, where it is (from the layout's top left) and its layout.
    pub fn table_in(&self, block: usize) -> Option<(Rect, &TableLayout)> {
        let b = self.blocks.get(block)?;
        for row in &b.flow.rows {
            for frag in &b.flow.frags[row.frags.start as usize..row.frags.end as usize] {
                let piece = &b.flow.pieces[frag.piece as usize];
                if let PieceKind::Table(table) = &piece.kind {
                    return Some((frag_rect(row, frag, piece).offset(0.0, self.tops[block]), table));
                }
            }
        }
        None
    }

    /// The table drawn as one that a byte of the document is in: the block that draws it, where, and its layout.
    pub fn table_at(&self, offset: usize) -> Option<(usize, Rect, &TableLayout)> {
        if self.blocks.is_empty() {
            return None;
        }
        // Its lines after the first take no room: the first line's block draws it.
        let mut block = self.block_of_offset(offset);
        while self.blocks[block].flow.rows.is_empty() && block > 0 {
            block -= 1;
        }
        let (frame, table) = self.table_in(block)?;
        let start = self.starts[block];
        (offset >= start + table.bytes.start && offset <= start + table.bytes.end).then_some((block, frame, table))
    }

    /// The byte at a point on a table drawn as one (a point beside it goes to the cell nearest it).
    fn table_offset(&self, block: usize, frame: Rect, table: &TableLayout, p: Point) -> Option<usize> {
        table.byte_at(Point::new(p.x - frame.x, p.y - frame.y)).map(|byte| self.starts[block] + byte)
    }

    /// A move up or down from a byte in a table drawn as one: to the row of its cell's text above or below, else to
    /// the cell above or below. None when the move leaves the table.
    pub fn table_step(&self, offset: usize, x: f32, down: bool) -> Option<usize> {
        let (block, frame, table) = self.table_at(offset)?;
        let start = self.starts[block];
        let (row, column) = table.cell_of(offset - start)?;
        let cell = &table.cells[row][column];
        let source = cell.source.clone()?;
        let at = ((offset - start).clamp(source.start, source.end) - cell.base) as u32;
        let flow_row = cell.flow.row_of(at);
        let origin = table.text_origin(row, column);
        if (down && flow_row + 1 < cell.flow.rows.len()) || (!down && flow_row > 0) {
            let target = &cell.flow.rows[if down { flow_row + 1 } else { flow_row - 1 }];
            let byte = cell.flow.byte_at(Point::new(x - frame.x - origin.x, target.top + target.height / 2.0)) as usize;
            return Some(start + cell.base + byte);
        }
        let mut next = row;
        loop {
            if down {
                next += 1;
                if next >= table.rows.len() {
                    return None;
                }
            } else {
                next = next.checked_sub(1)?;
            }
            if table.rows[next] > 0.0 {
                break;
            }
        }
        let rect = table.cell_rect(next, 0);
        let y = if down { rect.y + 1.0 } else { rect.bottom() - 1.0 };
        self.table_offset(block, frame, table, Point::new(x, frame.y + y))
    }

    /// Where a move up or down lands in a table a block draws, coming from above (`down`) or below: its first row
    /// that shows, or its last.
    pub fn table_entry(&self, block: usize, x: f32, down: bool) -> Option<usize> {
        let (frame, table) = self.table_in(block)?;
        let y = if down { table.rows.iter().position(|h| *h > 0.0).map_or(0.0, |row| table.cell_rect(row, 0).y + 1.0) } else { table.size.h - 1.0 };
        self.table_offset(block, frame, table, Point::new(x, frame.y + y))
    }

    /// The start and end of the row of a cell's text that a byte in a table drawn as one is on.
    pub fn table_row_ends(&self, offset: usize) -> Option<(usize, usize)> {
        let (block, _, table) = self.table_at(offset)?;
        let start = self.starts[block];
        let (row, column) = table.cell_of(offset - start)?;
        let cell = &table.cells[row][column];
        let source = cell.source.clone()?;
        let at = ((offset - start).clamp(source.start, source.end) - cell.base) as u32;
        let r = cell.flow.row_of(at);
        let found = cell.flow.rows.get(r)?;
        let base = start + cell.base;
        let end = if r + 1 < cell.flow.rows.len() { base + found.text_end as usize } else { start + source.end };
        Some(((base + found.bytes.start as usize).max(start + source.start), end))
    }

    /// Where the caret stands for a byte of the document.
    pub fn caret(&self, offset: usize) -> CaretPlace {
        if self.blocks.is_empty() {
            return CaretPlace { x: 0.0, top: 0.0, height: 20.0, baseline: 15.0 };
        }
        // In a table drawn as one: in its cell.
        if let Some((block, frame, table)) = self.table_at(offset) {
            if let Some(place) = table.caret(offset - self.starts[block]) {
                return CaretPlace { x: frame.x + place.x, top: frame.y + place.top, ..place };
            }
        }
        let index = self.block_of_offset(offset);
        let block = &self.blocks[index];
        let byte = (offset - self.starts[index]).min(block.len() as usize) as u32;
        let top = self.tops[index];
        if block.flow.rows.is_empty() {
            let look = block.look();
            return CaretPlace { x: look.indent + look.padding, top, height: block.height.max(1.0), baseline: block.height };
        }
        let row = block.flow.row_of(byte);
        let r = &block.flow.rows[row];
        CaretPlace { x: block.flow.x_of(byte, row), top: top + r.top, height: r.height, baseline: r.baseline }
    }

    /// The byte of the document closest to a point given from the layout's top left.
    pub fn offset_at(&self, p: Point) -> usize {
        if self.blocks.is_empty() {
            return 0;
        }
        let mut index = self.block_at(p.y.max(0.0));
        // A block that shows nothing (a hidden fence) hands the point to its neighbour with rows.
        while self.blocks[index].flow.rows.is_empty() && index + 1 < self.blocks.len() {
            index += 1;
        }
        while self.blocks[index].flow.rows.is_empty() && index > 0 {
            index -= 1;
        }
        // On a table drawn as one: in the cell under the point.
        if let Some((frame, table)) = self.table_in(index) {
            if let Some(offset) = self.table_offset(index, frame, table, p) {
                return offset;
            }
        }
        let block = &self.blocks[index];
        self.starts[index] + block.flow.byte_at(Point::new(p.x, p.y - self.tops[index])) as usize
    }

    /// The face of the text the caret at a byte stands in: the text before it on its line, or else after it.
    pub fn font_at(&self, offset: usize) -> Option<Font> {
        if self.blocks.is_empty() {
            return None;
        }
        let index = self.block_of_offset(offset);
        let block = &self.blocks[index];
        let byte = (offset - self.starts[index]).min(block.len() as usize) as u32;
        let line = block.line_starts.partition_point(|start| *start <= byte).saturating_sub(1);
        let line_start = block.line_starts.get(line).copied().unwrap_or(0);
        let text = |p: &&Piece| p.is_text();
        let before = block.flow.pieces.iter().filter(text).find(|p| p.source.start < byte && byte <= p.source.end && p.source.end > line_start);
        let after = block.flow.pieces.iter().filter(text).find(|p| p.source.start <= byte && byte < p.source.end);
        before.or(after).map(|p| p.font)
    }

    /// What is drawn at a point given from the layout's top left: the point is on it, not merely closest to it.
    pub fn frag_at(&self, p: Point) -> Option<FragHit<'_>> {
        if self.blocks.is_empty() || p.y < 0.0 {
            return None;
        }
        let index = self.block_at(p.y);
        let block = &self.blocks[index];
        let top = self.tops[index];
        for row in &block.flow.rows {
            if p.y < top + row.top || p.y >= top + row.top + row.height {
                continue;
            }
            for frag in &block.flow.frags[row.frags.start as usize..row.frags.end as usize] {
                let piece = &block.flow.pieces[frag.piece as usize];
                let rect = frag_rect(row, frag, piece).offset(0.0, top);
                if rect.contains(p) {
                    return Some(FragHit { block: index, row, frag, piece, rect });
                }
            }
        }
        None
    }

    /// The row a byte is on: its block and its row there.
    pub fn row_of(&self, offset: usize) -> (usize, usize) {
        if self.blocks.is_empty() {
            return (0, 0);
        }
        let index = self.block_of_offset(offset);
        let block = &self.blocks[index];
        let byte = (offset - self.starts[index]).min(block.len() as usize) as u32;
        (index, block.flow.row_of(byte))
    }

    /// The bytes of the document a row shows.
    pub fn row_bytes(&self, block: usize, row: usize) -> Range<usize> {
        let b = &self.blocks[block];
        match b.flow.rows.get(row) {
            Some(r) => self.starts[block] + r.bytes.start as usize..self.starts[block] + r.bytes.end as usize,
            None => self.starts[block]..self.starts[block] + b.len() as usize,
        }
    }

    /// Rectangles covering a range of the document, one for each row it reaches, from the layout's top left.
    pub fn range_rects(&self, range: Range<usize>) -> Vec<Rect> {
        let mut rects = Vec::new();
        if self.blocks.is_empty() || range.start >= range.end {
            return rects;
        }
        // A range that starts in a table drawn as one starts at the block that draws it.
        let first = self.table_at(range.start).map_or_else(|| self.block_of_offset(range.start), |(block, _, _)| block);
        for index in first..self.blocks.len() {
            let start = self.starts[index];
            if start >= range.end {
                break;
            }
            if let Some((frame, table)) = self.table_in(index) {
                let mut cells = Vec::new();
                table.range_rects(range.start.saturating_sub(start)..range.end - start, &mut cells);
                rects.extend(cells.into_iter().map(|r| r.offset(frame.x, frame.y)));
                continue;
            }
            let block = &self.blocks[index];
            let end = start + block.len() as usize;
            for (r, row) in block.flow.rows.iter().enumerate() {
                let (from, to) = (start + row.bytes.start as usize, start + row.bytes.end as usize);
                if to < range.start || from >= range.end || (to == range.start && r + 1 < block.flow.rows.len()) {
                    continue;
                }
                let a = if range.start > from { block.flow.x_of((range.start - start) as u32, r) } else { row.x };
                let mut b = if range.end < to { block.flow.x_of((range.end - start) as u32, r) } else { (row.x + row.width).max(a) };
                // The selection goes on past the end of the line: a little of the line break shows as selected.
                if range.end > to && (r + 1 < block.flow.rows.len() || range.end > end) {
                    b += 6.0;
                }
                if b > a {
                    rects.push(Rect::new(a, self.tops[index] + row.top, b - a, row.height));
                }
            }
        }
        rects
    }
}

/// What `DocLayout::frag_at` found.
pub struct FragHit<'a> {
    pub block: usize,
    pub row: &'a Row,
    pub frag: &'a Frag,
    pub piece: &'a Piece,
    /// From the layout's top left.
    pub rect: Rect,
}

/// Where a frag is drawn, from its block's top left: text takes its row's height, a box stands on the baseline.
pub fn frag_rect(row: &Row, frag: &Frag, piece: &Piece) -> Rect {
    match &piece.kind {
        PieceKind::Box(b) => Rect::new(frag.x, row.top + row.baseline - (b.size.h - b.descent()), b.size.w, b.size.h),
        PieceKind::Table(t) => Rect::new(frag.x, row.top + row.baseline - t.size.h, t.size.w, t.size.h),
        PieceKind::Figure(f) => Rect::new(frag.x, row.top + row.baseline - (f.size.h - f.descent), f.size.w, f.size.h),
        _ => Rect::new(frag.x, row.top, frag.w, row.height),
    }
}

/// The request that lays out a frag's own text for drawing.
pub fn frag_request(piece: &Piece, frag: &Frag, text: &str, block_start: usize) -> TextRequest {
    let slice = &text[block_start + frag.bytes.start as usize..block_start + frag.bytes.end as usize];
    let shift = frag.bytes.start - piece.source.start;
    let len = frag.bytes.end - frag.bytes.start;
    let mut runs = Vec::new();
    for c in &piece.colors {
        let start = c.range.start.max(shift);
        let end = c.range.end.min(shift + len);
        if start < end {
            runs.push(ColorRun { range: start - shift..end - shift, color: c.color });
        }
    }
    TextRequest { text: Arc::from(slice), style: TextStyle::new(piece.font), runs, bold_ranges: Vec::new() }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::paint::{Caret, FontMetrics, ImageSource, TextLayout};
    use std::any::Any;
    use std::path::Path;

    /// A backend where every character is half its face's size wide (a wide one, all of it).
    pub struct FakeBackend;

    struct FakeLayout {
        text: String,
        size: f32,
    }

    fn advance(c: char, size: f32) -> f32 {
        if class_of(c) == Class::Wide || class_of(c) == Class::Closing {
            size
        } else {
            size / 2.0
        }
    }

    impl TextLayout for FakeLayout {
        fn size(&self) -> Size {
            Size::new(self.text.chars().map(|c| advance(c, self.size)).sum(), self.size * 1.2)
        }
        fn baseline(&self) -> f32 {
            self.size
        }
        fn line_count(&self) -> usize {
            1
        }
        fn is_truncated(&self) -> bool {
            false
        }
        fn hit_test(&self, _p: Point) -> usize {
            0
        }
        fn caret(&self, byte: usize) -> Caret {
            Caret { x: self.text[..byte].chars().map(|c| advance(c, self.size)).sum(), top: 0.0, height: self.size * 1.2 }
        }
        fn range_rects(&self, _range: Range<usize>) -> Vec<Rect> {
            Vec::new()
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    impl Backend for FakeBackend {
        fn layout(&self, request: &TextRequest) -> Rc<dyn TextLayout> {
            Rc::new(FakeLayout { text: request.text.to_string(), size: request.style.font.size })
        }
        fn metrics(&self, font: Font) -> FontMetrics {
            FontMetrics { ascent: font.size * 0.8, descent: font.size * 0.2, char_width: font.size / 2.0 }
        }
        fn image_size(&self, _image: &ImageSource) -> Option<Size> {
            None
        }
    }

    pub struct NoPictures;

    impl Pictures for NoPictures {
        fn resolve(&mut self, _reference: &str) -> Option<PathBuf> {
            None
        }
        fn size(&mut self, _path: &Path) -> Option<Size> {
            None
        }
    }

    /// Lines of plain text, each as it is, in a face of size 10 (so a character is 5 wide, a wide one 10) and
    /// rows 20 tall. `[x]` in a line is a box 30 wide and 50 tall; a line ending in `\` flows into the next;
    /// `~…~` is hidden.
    struct Plain {
        text: String,
        lines: Vec<Range<usize>>,
    }

    impl Plain {
        fn new(text: &str) -> Plain {
            let mut lines = Vec::new();
            let mut start = 0;
            for line in text.split('\n') {
                lines.push(start..start + line.len());
                start += line.len() + 1;
            }
            Plain { text: text.to_string(), lines }
        }
    }

    impl LineSource for Plain {
        fn text(&self) -> &str {
            &self.text
        }
        fn line_count(&self) -> usize {
            self.lines.len()
        }
        fn line_range(&self, index: usize) -> Range<usize> {
            self.lines[index].clone()
        }
        fn key(&self, index: usize, _reveal: &Reveal) -> u64 {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.text[self.lines[index].clone()].hash(&mut h);
            h.finish()
        }
        fn joins_next(&self, index: usize, _reveal: &Reveal) -> bool {
            self.text[self.lines[index].clone()].ends_with('\\')
        }
        fn style(&mut self, index: usize, _reveal: &Reveal, _width: f32, _pictures: &mut dyn Pictures, _measure: &mut dyn Measure) -> StyledLine {
            let range = self.lines[index].clone();
            let font = Font::ui(10.0);
            let mut runs = Runs::new(range.clone(), Attrs::plain(font, Color::hex(0)));
            let line = &self.text[range.clone()];
            if let Some(at) = line.find("[x]") {
                let start = range.start + at;
                runs.apply(start..start + 1, |a| a.boxed = Some(MdBox { content: BoxContent::Placeholder("x".into()), size: Size::new(30.0, 50.0) }));
                runs.apply(start + 1..start + 3, |a| a.hidden = true);
            }
            if let (Some(a), Some(b)) = (line.find('~'), line.rfind('~')) {
                if b > a {
                    runs.apply(range.start + a..range.start + b + 1, |a| a.hidden = true);
                }
            }
            if line.ends_with('\\') {
                runs.apply(range.end - 1..range.end, |a| a.hidden = true);
            }
            StyledLine { look: LineLook::new(20.0, font), runs }
        }
        fn table_cells(&mut self, _table: usize, _reveal: &Reveal, _pictures: &mut dyn Pictures) -> TableCells {
            TableCells::default()
        }
    }

    fn layout(text: &str, width: f32) -> (DocLayout, Plain) {
        let mut source = Plain::new(text);
        let mut doc = DocLayout::default();
        let (mut measures, mut pictures) = (MeasureCache::default(), NoPictures);
        let metrics = MdMetrics::new(12.0);
        let mut math = MathCache::default();
        let mut cx = LayoutContext { backend: &FakeBackend, measures: &mut measures, pictures: &mut pictures, metrics: &metrics, math: &mut math };
        doc.update(&mut source, &Reveal::default(), width, &mut cx);
        (doc, source)
    }

    fn rows(doc: &DocLayout, source: &Plain) -> Vec<String> {
        let mut out = Vec::new();
        for (index, block) in doc.blocks.iter().enumerate() {
            for row in &block.flow.rows {
                let mut line = String::new();
                for frag in &block.flow.frags[row.frags.start as usize..row.frags.end as usize] {
                    let piece = &block.flow.pieces[frag.piece as usize];
                    match piece.kind {
                        PieceKind::Text => line.push_str(&source.text[doc.starts[index] + frag.bytes.start as usize..doc.starts[index] + frag.bytes.end as usize]),
                        PieceKind::Join => line.push('␣'),
                        _ => line.push('▢'),
                    }
                }
                out.push(line);
            }
        }
        out
    }

    #[test]
    fn text_wraps_at_spaces_and_between_wide_characters() {
        // 5 per character: 50 wide holds ten.
        let (doc, source) = layout("one two three four", 50.0);
        assert_eq!(rows(&doc, &source), ["one two ", "three four"]);
        assert_eq!(doc.height(), 40.0);
        let (doc, source) = layout("中文也可以断行，没有空格。", 50.0);
        assert_eq!(rows(&doc, &source), ["中文也可以", "断行，没有", "空格。"]);
        // A word longer than the row breaks where it must.
        let (doc, source) = layout("abcdefghijklmno", 50.0);
        assert_eq!(rows(&doc, &source), ["abcdefghij", "klmno"]);
        // The spaces a row ends with hang over its edge and do not make a row of their own.
        let (doc, source) = layout("abcdefghij   k", 50.0);
        assert_eq!(rows(&doc, &source), ["abcdefghij   ", "k"]);
    }

    #[test]
    fn punctuation_stays_with_what_it_belongs_to() {
        // After a mark of a script written without spaces a row may end, whatever comes next: names in a list
        // do not stay together as one long word.
        let (doc, source) = layout("名称、Kotlin、Java、Swifts", 50.0);
        assert_eq!(rows(&doc, &source), ["名称、", "Kotlin、", "Java、", "Swifts"]);
        // What opens does not end a row, what closes does not start one.
        let (doc, source) = layout("中文也可「引用」后", 50.0);
        assert_eq!(rows(&doc, &source), ["中文也可", "「引用」后"]);
        let (doc, source) = layout("中文中文(中文)", 50.0);
        assert_eq!(rows(&doc, &source), ["中文中文", "(中文)"]);
        let (doc, source) = layout("中文中文中)", 50.0);
        assert_eq!(rows(&doc, &source), ["中文中文", "中)"]);
        let (doc, source) = layout("中文中文“引用”", 50.0);
        assert_eq!(rows(&doc, &source), ["中文中文", "“引用”"]);
        // In words written with spaces nothing changes: an apostrophe is no place to break.
        let (doc, source) = layout("aaaa don’t", 40.0);
        assert_eq!(rows(&doc, &source), ["aaaa ", "don’t"]);
    }

    #[test]
    fn the_caret_and_a_point_agree() {
        let (doc, _) = layout("one two three four\nsecond", 50.0);
        assert_eq!(doc.caret(0), CaretPlace { x: 0.0, top: 0.0, height: 20.0, baseline: doc.caret(0).baseline });
        assert_eq!(doc.caret(3).x, 15.0);
        // Where the line wraps, the caret is at the start of the new row.
        assert_eq!((doc.caret(8).x, doc.caret(8).top), (0.0, 20.0));
        assert_eq!((doc.caret(18).x, doc.caret(18).top), (50.0, 20.0));
        assert_eq!((doc.caret(19).x, doc.caret(19).top), (0.0, 40.0));
        for offset in [0, 2, 7, 9, 13, 18, 19, 22, 25] {
            let place = doc.caret(offset);
            assert_eq!(doc.offset_at(Point::new(place.x + 0.5, place.top + 5.0)), offset, "offset {offset}");
        }
        // Past the end of a row, and below the last line.
        assert_eq!(doc.offset_at(Point::new(400.0, 5.0)), 7);
        assert_eq!(doc.offset_at(Point::new(400.0, 500.0)), 25);
        assert_eq!(doc.offset_at(Point::new(-10.0, 45.0)), 19);
    }

    #[test]
    fn a_box_makes_its_row_taller_and_is_one_place() {
        let (doc, source) = layout("ab [x] cd", 200.0);
        assert_eq!(rows(&doc, &source), ["ab ▢ cd"]);
        let block = &doc.blocks[0];
        let row = &block.flow.rows[0];
        // 50 tall, 5 below the baseline, 3 clear above: the baseline is 48 down.
        assert_eq!((row.baseline, row.height), (48.0, 56.0));
        assert_eq!(doc.caret(3).x, 15.0);
        // After the box, with what it hides: the same place as after its first character.
        assert_eq!(doc.caret(4).x, 45.0);
        assert_eq!(doc.caret(6).x, 45.0);
        assert_eq!(doc.caret(7).x, 50.0);
        assert_eq!(doc.offset_at(Point::new(20.0, 10.0)), 3);
        assert_eq!(doc.offset_at(Point::new(40.0, 10.0)), 4);
    }

    #[test]
    fn hidden_text_takes_no_room_and_the_caret_passes_it() {
        let (doc, source) = layout("a~bc~d", 200.0);
        assert_eq!(rows(&doc, &source), ["ad"]);
        assert_eq!([doc.caret(1).x, doc.caret(2).x, doc.caret(4).x, doc.caret(5).x, doc.caret(6).x], [5.0, 5.0, 5.0, 5.0, 10.0]);
        // A line that hides its start still has its caret where the text starts.
        let (doc, _) = layout("~##~ title", 200.0);
        assert_eq!(doc.caret(0).x, 0.0);
        assert_eq!(doc.caret(4).x, 0.0);
        assert_eq!(doc.caret(5).x, 5.0);
    }

    #[test]
    fn lines_that_join_flow_as_one_paragraph() {
        let (doc, source) = layout("one\\\ntwo\\\nthree\nlast", 500.0);
        assert_eq!(rows(&doc, &source), ["one␣two␣three", "last"]);
        assert_eq!(doc.blocks.len(), 2);
        assert_eq!(doc.first_lines, [0, 3, 4]);
        assert_eq!((doc.block_of_line(0), doc.block_of_line(2), doc.block_of_line(3)), (0, 0, 1));
        assert_eq!(doc.block_of_offset(6), 0);
        assert_eq!(doc.starts, [0, 16, 20]);
        // The second source line starts after the room that joins it to the first.
        assert_eq!(doc.caret(5).x, 15.0 + 3.0);
    }

    #[test]
    fn blocks_that_did_not_change_are_kept() {
        let mut source = Plain::new("first\nsecond\nthird");
        let mut doc = DocLayout::default();
        let (mut measures, mut pictures) = (MeasureCache::default(), NoPictures);
        let metrics = MdMetrics::new(12.0);
        let mut math = MathCache::default();
        let mut cx = LayoutContext { backend: &FakeBackend, measures: &mut measures, pictures: &mut pictures, metrics: &metrics, math: &mut math };
        doc.update(&mut source, &Reveal::default(), 100.0, &mut cx);
        let before: Vec<*const BlockLayout> = doc.blocks.iter().map(Rc::as_ptr).collect();
        let mut source = Plain::new("first\nsecond line\nthird");
        doc.update(&mut source, &Reveal::default(), 100.0, &mut cx);
        let after: Vec<*const BlockLayout> = doc.blocks.iter().map(Rc::as_ptr).collect();
        assert_eq!(before[0], after[0]);
        assert_ne!(before[1], after[1]);
        assert_eq!(before[2], after[2]);
        assert_eq!(doc.starts, [0, 6, 18, 23]);
        // Another width lays everything out again.
        doc.update(&mut source, &Reveal::default(), 40.0, &mut cx);
        assert_ne!(Rc::as_ptr(&doc.blocks[0]), after[0]);
    }

    #[test]
    fn a_selection_is_a_rectangle_on_each_row_it_reaches() {
        let (doc, _) = layout("one two three four\nsecond", 50.0);
        assert_eq!(doc.range_rects(1..3), [Rect::new(5.0, 0.0, 10.0, 20.0)]);
        // Over the wrap: to the end of the first row's text, then from the start of the second.
        assert_eq!(doc.range_rects(4..10), [Rect::new(20.0, 0.0, 15.0 + 6.0, 20.0), Rect::new(0.0, 20.0, 10.0, 20.0)]);
        // Over the line break: a little of it shows after the line's end.
        assert_eq!(doc.range_rects(16..21), [Rect::new(40.0, 20.0, 10.0 + 6.0, 20.0), Rect::new(0.0, 40.0, 10.0, 20.0)]);
        assert!(doc.range_rects(3..3).is_empty());
    }
}
