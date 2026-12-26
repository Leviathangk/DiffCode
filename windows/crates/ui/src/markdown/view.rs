//! Rendered Markdown on screen: the text of the file being shown, drawn as it reads and typed into in place.
//!
//! The text belongs to the code canvas (its document and editing session); this is a second view of it. Every
//! change made here goes through the canvas, so undo, saving and the diff are the code view's, and whatever
//! changes the text there (typing in the other pane, the file changing on disk) shows here on the next frame.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::editing::{self, EditContext, MdEdit, Smart};
use super::figure;
use super::math::MathCache;
use super::layout::{frag_rect, frag_request, BlockLayout, DocLayout, Flow, LayoutContext, LineSource, MeasureCache, Measurer, PieceKind, TableLayout, CHIP_PADDING};
use super::model::{BoxContent, LineLook, Marker, MdBox, MdMetrics, MdTheme, Measure, Panel, Reveal};
use super::pictures::{PictureLoader, PictureStore};
use super::styler::{self, Styler};
use crate::canvas::CodeCanvas;
use crate::core::diff::{Content, HunkKind, Side};
use crate::core::editor_session::{EditKind, Selection};
use crate::core::markdown::{Alignment, Flavor, LineKind, SpanKind};
use crate::core::markdown_assets;
use crate::core::text_editing::{self, TextPosition};
use crate::geom::{Color, Point, Rect, Size};
use crate::icons::Icon;
use crate::input::{EditCommand, Event, Key, Modifiers};
use crate::paint::{CursorIcon, Font, Placement, TextStyle, VectorPath, Weight};
use crate::text_field::Clipboard;
use crate::theme::Theme;
use crate::ui::{Id, Ui};
use crate::widgets::{vscrollbar, Scroll};

/// The room left of the text for the bars that mark changes, and at least this much on its right.
const MARGIN: f32 = 28.0;
/// The room above the first line and below the last.
const TOP: f32 = 30.0;
const BOTTOM: f32 = 40.0;

/// The cell of a table the caret is in, for the page's menu (#42).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableSpot {
    pub row: usize,
    pub column: usize,
    pub columns: usize,
    pub alignment: Alignment,
}

/// What the page's menu does to a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableChange {
    RowAbove,
    RowBelow,
    ColumnLeft,
    ColumnRight,
    DeleteRow,
    DeleteColumn,
    Align(Alignment),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellStep {
    Next,
    Back,
    Down,
}

/// A place of the page to go to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PagePlace {
    /// This line in view, with the caret on it.
    Line(usize),
    /// This line in view as its file is opened. What is typed goes there, but the page shows as it reads: nobody has put the
    /// caret anywhere yet.
    Start(usize),
    /// This line at the top of what shows, and how far into it the top is. The caret, too, as for `Start`.
    Top(usize, f32),
}

/// What the view has to tell whoever shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum MdAction {
    /// A link was clicked: where it leads, as written.
    OpenLink(String),
    /// Escape with nothing to drop.
    Exit,
    /// The text was changed here.
    Edited,
    /// It scrolled, other than to follow the code view.
    Scrolled,
    /// It was scrolled by hand.
    UserScrolled,
    /// Ctrl+wheel: a size up or down.
    Zoom(i32),
    /// A right click, at a place of the window: the link under it, as written, if there is one.
    ContextMenu { at: Point, link: Option<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grain {
    Character,
    Word,
    Line,
}

/// A selection being dragged out: what the press selected, which the drag extends from.
#[derive(Clone, Debug)]
struct Drag {
    grain: Grain,
    origin: Range<usize>,
}

#[derive(Clone, Debug, PartialEq)]
struct Laid {
    text: u64,
    width: f32,
    look: u64,
    pictures: u64,
}

pub struct MarkdownView {
    styler: Styler,
    layout: DocLayout,
    measures: MeasureCache,
    /// The text of the formulas on the page.
    math: MathCache,
    pictures: PictureStore,
    /// The canvas's document and edit counts the text was read at.
    stamp: Option<(u64, u64)>,
    /// Moves on whenever the text here is read again.
    text_revision: u64,
    look_revision: u64,
    pictures_revision: u64,
    pictures_checked: Instant,
    code_size: f32,
    families: (Option<Arc<str>>, bool),
    laid: Option<Laid>,
    reveal: Reveal,
    /// The selection, in bytes of the text: where it started and where the caret is.
    anchor: usize,
    head: usize,
    /// The caret was put somewhere, with the mouse or a key. Until then (a file just opened) nothing shows as it
    /// is written: the page is read first, and what happens to stand at its start does not open by itself.
    placed: bool,
    /// The match Find is at, while nothing is being edited here: it shows as the selection would, so a match in
    /// what is hidden (a link's address) opens the thing it is in.
    found: Option<Range<usize>>,
    /// Where moves up and down try to stay.
    goal_x: Option<f32>,
    scroll: Scroll,
    editable: bool,
    blink_from: Instant,
    drag: Option<Drag>,
    /// The caret moved or the text changed: scroll it into view once the text is laid out.
    reveal_pending: bool,
    /// Where to go once the text is laid out.
    going_to: Option<PagePlace>,
    /// A line to put at the top once the text is laid out, and how far into it the top is.
    pending_top: Option<(usize, f32)>,
    /// A line to bring into view once the text is laid out.
    pending_line: Option<usize>,
    /// A line to put near the top of what shows (a heading picked in the outline).
    pending_near_top: Option<usize>,
    /// The match Find was at when it was last looked at here, to follow it when it moves.
    seen_match: Option<(usize, u64)>,
    bounds: Rect,
    column_x: f32,
    column_w: f32,
    actions: Vec<MdAction>,
}

/// The range of the word at a place of a line (or of the one character there that is not part of a word).
fn word_range(text: &str, column: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let pivot = text_editing::floor_boundary(text, column.min(text.len() - 1));
    let Some(c) = text[pivot..].chars().next() else { return pivot..pivot };
    if !is_word(c) {
        return pivot..pivot + c.len_utf8();
    }
    // A run of Chinese, Japanese or Korean has no spaces to stop at: one character is taken.
    if !c.is_ascii() && !c.is_alphabetic() || ('\u{2E80}'..='\u{9FFF}').contains(&c) {
        return pivot..pivot + c.len_utf8();
    }
    let wordy = |c: char| is_word(c) && !('\u{2E80}'..='\u{9FFF}').contains(&c);
    let start = text[..pivot].char_indices().rev().take_while(|(_, c)| wordy(*c)).last().map_or(pivot, |(i, _)| i);
    let end = pivot + text[pivot..].char_indices().find(|(_, c)| !wordy(*c)).map_or(text.len() - pivot, |(i, _)| i);
    start..end
}

impl MarkdownView {
    pub fn new(theme: &Theme) -> MarkdownView {
        MarkdownView {
            styler: Styler::new(MdTheme::of(theme), MdMetrics::new(theme.code_size)),
            layout: DocLayout::default(),
            measures: MeasureCache::default(),
            math: MathCache::default(),
            pictures: PictureStore::default(),
            stamp: None,
            text_revision: 0,
            look_revision: 0,
            pictures_revision: 0,
            pictures_checked: Instant::now(),
            code_size: theme.code_size,
            families: (theme.code_family.clone(), theme.dark),
            laid: None,
            reveal: Reveal::default(),
            anchor: 0,
            head: 0,
            placed: false,
            found: None,
            goal_x: None,
            scroll: Scroll::default(),
            editable: false,
            blink_from: Instant::now(),
            drag: None,
            reveal_pending: false,
            going_to: None,
            pending_top: None,
            pending_line: None,
            pending_near_top: None,
            seen_match: None,
            bounds: Rect::default(),
            column_x: 0.0,
            column_w: 0.0,
            actions: Vec::new(),
        }
    }

    // MARK: What it shows

    /// Another file is shown: the caret and the view go back to its start. `base` is the file's folder and `root`
    /// its repository's, for the pictures it names (None where they are not on this computer).
    pub fn reset(&mut self, base: Option<PathBuf>, root: Option<PathBuf>) {
        self.pictures.set_place(base, root);
        self.pictures_revision += 1;
        self.anchor = 0;
        self.head = 0;
        self.placed = false;
        self.found = None;
        self.goal_x = None;
        self.scroll = Scroll::default();
        self.drag = None;
        self.reveal_pending = false;
        self.going_to = None;
        self.pending_top = None;
        self.pending_line = None;
        self.pending_near_top = None;
        self.seen_match = None;
        self.stamp = None;
    }

    fn text(&self) -> &str {
        self.styler.text()
    }

    /// Where a commit's version reads its pictures from, how pictures on the web are fetched (None: they are not),
    /// and what wakes the interface when one read in the background arrives.
    pub fn set_picture_sources(&mut self, revision: Option<super::pictures::Revision>, web: Option<crate::platform::HttpBytes>, waker: Option<crate::platform::Waker>) {
        if self.pictures.set_sources(revision, web, waker) {
            self.pictures_revision += 1;
        }
    }

    /// The text shown and how it was read.
    pub fn document(&self) -> (&str, &crate::core::markdown::MarkdownDocument) {
        (self.styler.text(), self.styler.doc())
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn selected_text(&self) -> Option<String> {
        let selection = self.selection();
        (!selection.is_empty()).then(|| self.text()[selection].to_string())
    }

    pub fn is_editable(&self) -> bool {
        self.editable
    }

    /// A place of the text as a line and a column of it, as the code view counts them.
    pub fn position_of(&self, offset: usize) -> TextPosition {
        let doc = self.styler.doc();
        if doc.lines.is_empty() {
            return TextPosition::new(0, 0);
        }
        let row = doc.line_index(offset);
        let range = &doc.lines[row].range;
        TextPosition::new(row, offset.clamp(range.start, range.end) - range.start)
    }

    pub fn offset_of(&self, position: TextPosition) -> usize {
        let doc = self.styler.doc();
        if doc.lines.is_empty() {
            return 0;
        }
        let line = &doc.lines[position.row.min(doc.lines.len() - 1)];
        let text = &self.text()[line.range.clone()];
        line.range.start + text_editing::floor_boundary(text, position.column.min(text.len()))
    }

    fn canvas_selection(&self) -> Selection {
        Selection { anchor: self.position_of(self.anchor), head: self.position_of(self.head) }
    }

    /// Reads the text again if the canvas's changed. Returns whether it did.
    fn sync(&mut self, canvas: &CodeCanvas, take_caret: bool) -> bool {
        let is_text = canvas.document().is_some_and(|d| matches!(d.content, Content::Text));
        self.editable = is_text && canvas.editor.is_some();
        let stamp = (canvas.document_count, canvas.edit_count);
        if self.stamp == Some(stamp) {
            return false;
        }
        self.stamp = Some(stamp);
        let lines: &[String] = match canvas.document() {
            Some(d) if is_text => d.right.lines(),
            _ => &[],
        };
        let mut text = String::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            text.push_str(line);
        }
        if text == self.text() {
            if take_caret {
                self.take_canvas_caret(canvas);
            }
            return false;
        }
        // The selection stays with the text it was in: what is before the change keeps its place, what is
        // after it moves with it.
        let old = self.styler.shared_text().clone();
        let (a, b) = (old.as_bytes(), text.as_bytes());
        let limit = a.len().min(b.len());
        let mut prefix = (0..limit).find(|i| a[*i] != b[*i]).unwrap_or(limit);
        while !text.is_char_boundary(prefix) || !old.is_char_boundary(prefix) {
            prefix -= 1;
        }
        let mut suffix = (0..limit - prefix).find(|i| a[a.len() - 1 - i] != b[b.len() - 1 - i]).unwrap_or(limit - prefix);
        while !text.is_char_boundary(text.len() - suffix) || !old.is_char_boundary(old.len() - suffix) {
            suffix -= 1;
        }
        let (old_end, new_end) = (old.len() - suffix, text.len() - suffix);
        let moved = |offset: usize| {
            if offset <= prefix {
                offset
            } else if offset >= old_end {
                offset - old_end + new_end
            } else {
                offset.min(new_end)
            }
        };
        self.anchor = moved(self.anchor);
        self.head = moved(self.head);
        self.styler.set_text(Arc::from(text));
        self.text_revision += 1;
        if take_caret {
            self.take_canvas_caret(canvas);
        }
        true
    }

    /// The caret goes where the code view's is: after an undo, or what an input method composes.
    fn take_canvas_caret(&mut self, canvas: &CodeCanvas) {
        if let Some(selection) = canvas.edit_selection() {
            self.anchor = self.offset_of(selection.anchor);
            self.head = self.offset_of(selection.head);
            self.placed = true;
            self.goal_x = None;
            self.reveal_pending = true;
            self.blink_from = Instant::now();
        }
    }

    fn set_look(&mut self, theme: &Theme) {
        let families = (theme.code_family.clone(), theme.dark);
        let changed = self.styler.set_look(MdTheme::of(theme), MdMetrics::new(theme.code_size));
        if changed || self.code_size != theme.code_size || self.families != families {
            // Another size or face: nothing measured before holds.
            self.code_size = theme.code_size;
            self.families = families;
            self.measures.clear();
            self.look_revision += 1;
        }
    }

    /// Puts the column of text in the middle of the view, no wider than reads well.
    fn place_column(&mut self, rect: Rect) {
        let width = (rect.w - MARGIN * 2.0).min(self.styler.metrics().max_width).max(120.0);
        self.column_w = width.floor();
        self.column_x = rect.x + MARGIN.max(((rect.w - self.column_w) / 2.0).floor());
    }

    fn ensure_layout(&mut self, ui: &mut Ui, focused: bool) {
        // What a drag passes over stays as it is drawn until the button is let go.
        let reveal = if self.drag.is_some() {
            self.reveal.clone()
        } else if focused && self.editable && self.placed {
            Reveal::editing(self.selection())
        } else if let Some(found) = self.found.clone() {
            Reveal::at(found)
        } else {
            Reveal::default()
        };
        if self.pictures.take_arrivals() {
            self.pictures_revision += 1;
        }
        if self.pictures_checked.elapsed() > Duration::from_secs(2) {
            self.pictures_checked = Instant::now();
            if self.pictures.any_changed() {
                self.pictures_revision += 1;
            }
        }
        let laid = Laid { text: self.text_revision, width: self.column_w, look: self.look_revision, pictures: self.pictures_revision };
        if self.laid.as_ref() == Some(&laid) && reveal == self.reveal {
            return;
        }
        if self.laid.as_ref().is_some_and(|l| l.pictures != laid.pictures || l.look != laid.look) {
            // Lines are kept by what they say, and a picture's file or the look is not part of that.
            self.layout = DocLayout::default();
        }
        self.reveal = reveal;
        let metrics = *self.styler.metrics();
        let mut loader = PictureLoader { store: &mut self.pictures, backend: ui.backend };
        let mut cx = LayoutContext { backend: ui.backend, measures: &mut self.measures, pictures: &mut loader, metrics: &metrics, math: &mut self.math };
        self.layout.update(&mut self.styler, &self.reveal, self.column_w, &mut cx);
        self.laid = Some(laid);
    }

    // MARK: Printing

    /// For printing (#42): `text` laid out in `column`, as it reads (no caret, nothing found, no change marked), in
    /// the look of `ui`'s theme.
    pub fn lay_out_for_print(&mut self, ui: &mut Ui, text: &str, column: Rect) {
        self.set_look(ui.theme);
        if text != self.text() {
            self.styler.set_text(Arc::from(text));
            self.text_revision += 1;
        }
        self.editable = false;
        self.placed = false;
        self.bounds = column;
        self.column_x = column.x;
        self.column_w = column.w.floor();
        self.ensure_layout(ui, false);
    }

    /// Where the pages break, as parts of the layout's height of `height` at most: between blocks, a heading kept
    /// with what follows it, and between the rows of a block that a page cannot hold. A page starts below the room
    /// its first block leaves above itself.
    pub fn page_parts(&self, height: f32) -> Vec<Range<f32>> {
        let layout = &self.layout;
        let total = layout.height();
        let (_, doc) = self.document();
        let kind = |block: usize| doc.lines.get(layout.first_lines[block]).map(|l| &l.kind);
        let mut parts = Vec::new();
        let mut start = 0.0f32;
        while start < total - 0.5 && height > 1.0 {
            let limit = start + height;
            if limit >= total {
                parts.push(start..total);
                break;
            }
            let mut cut = start;
            let mut last_whole = None;
            for (b, block) in layout.blocks.iter().enumerate() {
                let top = layout.tops[b];
                let bottom = top + block.height;
                if bottom <= start + 0.5 {
                    continue;
                }
                if bottom <= limit {
                    cut = bottom;
                    last_whole = Some(b);
                    continue;
                }
                if block.height > height || top <= start + 0.5 {
                    // As many of its rows as the page holds.
                    for row in &block.flow.rows {
                        let row_bottom = top + row.top + row.height;
                        if row_bottom <= limit && row_bottom > cut {
                            cut = row_bottom;
                        }
                    }
                    last_whole = None;
                }
                break;
            }
            // A heading at the foot of a page goes over with what it heads (blank lines after it go along).
            let mut b = last_whole;
            while let Some(index) = b {
                match kind(index) {
                    Some(LineKind::Blank) if index > 0 => b = Some(index - 1),
                    Some(LineKind::Heading { .. } | LineKind::SetextUnderline { .. }) => {
                        let first = (0..=index).rev().take_while(|&i| matches!(kind(i), Some(LineKind::Heading { .. } | LineKind::SetextUnderline { .. }))).last().unwrap_or(index);
                        if layout.tops[first] > start + 0.5 {
                            cut = layout.tops[first];
                        }
                        break;
                    }
                    _ => break,
                }
            }
            if cut <= start + 0.5 {
                cut = limit;
            }
            parts.push(start..cut);
            // The next page starts with its first block's text, not the room above it.
            let next = layout.block_at(cut + 0.01);
            let gap = if layout.tops.get(next).is_some_and(|&top| (top - cut).abs() < 0.5) { layout.blocks[next].look().gap_before } else { 0.0 };
            start = cut + gap.min(height / 4.0);
        }
        if parts.is_empty() {
            parts.push(0.0..total.max(1.0));
        }
        parts
    }

    /// Paints the part `part` of the layout (a page's) with its top at the top of `column`, inside `clip`.
    pub fn draw_part(&mut self, ui: &mut Ui, column: Rect, part: Range<f32>, clip: Rect) {
        self.bounds = Rect::new(column.x, column.y, column.w, part.end - part.start);
        self.column_x = column.x;
        self.scroll.offset = part.start + TOP;
        let canvas = CodeCanvas::new();
        ui.clipped(clip, |ui| self.draw(ui, false, &canvas));
    }

    /// The file a picture's reference names, on this computer (or read for it), if there is one.
    pub fn picture_file(&self, reference: &str) -> Option<PathBuf> {
        self.pictures.resolve(reference)
    }

    // MARK: Places

    /// Where the layout's top left corner is in the window.
    fn origin(&self) -> Point {
        Point::new(self.column_x, self.bounds.y + TOP - self.scroll.offset)
    }

    fn content_height(&self) -> f32 {
        TOP + self.layout.height() + BOTTOM
    }

    fn in_layout(&self, p: Point) -> Point {
        let origin = self.origin();
        Point::new(p.x - origin.x, p.y - origin.y)
    }

    /// The line at the top of what shows, and how far into it the top is (0 up to 1).
    pub fn top_line_position(&self) -> (usize, f32) {
        let y = self.scroll.offset - TOP;
        if y <= 0.0 || self.layout.blocks.is_empty() {
            return (0, 0.0);
        }
        let block = self.layout.block_at(y);
        let rect = self.layout.block_rect(block);
        let fraction = if rect.h > 0.0 { ((y - rect.y) / rect.h).clamp(0.0, 0.999) } else { 0.0 };
        (self.layout.first_lines[block], fraction)
    }

    /// Whether all of a line is in view.
    #[cfg(test)]
    pub fn shows_line(&self, line: usize) -> bool {
        let rect = self.mark_rect(line).offset(0.0, TOP - self.scroll.offset);
        rect.y >= 0.0 && rect.bottom() <= self.bounds.h
    }

    /// Scrolls so that the line is at the top of what shows, `fraction` of its height above the top.
    pub fn scroll_to_line(&mut self, line: usize, fraction: f32) {
        self.pending_top = Some((line, fraction));
    }

    /// Goes to a place of the text the canvas has now, once that is laid out.
    pub fn go_to(&mut self, place: PagePlace) {
        self.going_to = Some(place);
    }

    /// Where the page is, or is going.
    pub fn place(&self) -> PagePlace {
        let (line, fraction) = self.top_line_position();
        self.going_to.unwrap_or(PagePlace::Top(line, fraction))
    }

    fn arrive(&mut self) {
        let Some(place) = self.going_to.take() else { return };
        // Lines taken away at the end of the text are marked at its last line.
        let last = self.styler.doc().lines.len().saturating_sub(1);
        match place {
            PagePlace::Line(line) | PagePlace::Start(line) => {
                self.set_caret_line(line.min(last), matches!(place, PagePlace::Line(_)));
                self.pending_line = Some(line.min(last));
            }
            PagePlace::Top(line, fraction) => {
                self.set_caret_line(line.min(last), false);
                self.scroll_to_line(line.min(last), fraction);
            }
        }
    }

    /// Puts a line near the top of what shows, with the caret at its start: where a heading picked in the outline goes.
    pub fn show_line_near_top(&mut self, line: usize) {
        self.set_caret_line(line, true);
        self.pending_near_top = Some(line);
    }

    fn set_caret_line(&mut self, line: usize, placed: bool) {
        if let Some(start) = self.styler.doc().lines.get(line).map(|found| found.text_start()) {
            // In a row of a table drawn as one, the text of its first cell.
            self.anchor = self.snapped_in_table(start, None).unwrap_or(start);
            self.head = self.anchor;
            self.placed = placed;
            self.goal_x = None;
        }
    }

    /// How far below the top of what shows a line starts, as a share of the height that shows: less than 0 above it.
    pub fn place_in_view(&self, line: usize) -> f32 {
        (TOP + self.mark_rect(line).y - self.scroll.offset) / self.bounds.h.max(1.0)
    }

    fn apply_pending_scroll(&mut self) {
        let view = self.bounds.h;
        if let Some((line, fraction)) = self.pending_top.take() {
            if self.layout.line_count() > 0 {
                let rect = self.layout.line_rect(line);
                self.scroll.offset = if line == 0 && fraction <= 0.0 { 0.0 } else { TOP + rect.y + rect.h * fraction };
            }
        }
        if let Some(line) = self.pending_near_top.take() {
            if self.layout.line_count() > 0 {
                self.scroll.offset = (TOP + self.layout.line_rect(line).y - view * 0.08).max(0.0);
            }
        }
        if let Some(line) = self.pending_line.take() {
            if self.layout.line_count() > 0 {
                let rect = self.mark_rect(line).offset(0.0, TOP);
                if rect.y < self.scroll.offset + 20.0 || rect.bottom() > self.scroll.offset + view - 40.0 {
                    self.scroll.offset = (rect.y - view * 0.3).max(0.0);
                }
            }
        }
        if std::mem::take(&mut self.reveal_pending) && !self.layout.blocks.is_empty() {
            let place = self.layout.caret(self.head);
            self.scroll.reveal(TOP + place.top - 14.0, place.height + 28.0, view);
        }
        self.scroll.clamp(self.content_height(), view);
    }

    /// Keeps a place out of the markers before a line's text, which are not shown.
    /// `from`: where it was before, for a move made with the keyboard; `on_line`: the move stays on its line.
    fn snapped(&self, offset: usize, from: Option<usize>, on_line: bool, is_range_end: bool) -> usize {
        let offset = offset.min(self.text().len());
        if let Some(snapped) = self.snapped_in_table(offset, from) {
            // Out of the table onto the line past it: that place is snapped in turn, into the next table's cell or the
            // source of a formula drawn there.
            let block = |at: usize| self.layout.table_at(at).map(|(block, _, _)| block);
            if block(snapped) != block(offset) {
                return self.snapped_in_table(snapped, from).or_else(|| self.snapped_in_figure(snapped, from)).unwrap_or(snapped);
            }
            return snapped;
        }
        if let Some(snapped) = self.snapped_in_figure(offset, from) {
            return snapped;
        }
        let doc = self.styler.doc();
        if doc.lines.is_empty() {
            return 0;
        }
        let line = &doc.lines[doc.line_index(offset)];
        let (start, content) = (line.range.start, line.text_start());
        let inside = if is_range_end { offset > start && offset < content } else { offset >= start && offset < content };
        if !inside {
            return offset;
        }
        // Leftwards from the start of the text is the end of the line above.
        if !on_line && from == Some(content) && start > 0 {
            return start - 1;
        }
        content
    }

    /// The source of a formula or a diagram drawn in place of its block (#42) that `offset` is on: from the start of
    /// its first line between the fences to the end of its last (the end of the opening fence when it has none).
    fn figure_at(&self, offset: usize) -> Option<Range<usize>> {
        let doc = self.styler.doc();
        let (code, lines) = self.drawn_lines(doc.line_index(offset))?;
        let mut source = doc.lines[lines.start..lines.end.min(doc.lines.len())].iter().filter(|line| line.kind == LineKind::Code(code));
        let first = source.next();
        let last = source.next_back().or(first);
        Some(match (first, last) {
            (Some(first), Some(last)) => first.content_start.min(first.range.end)..last.range.end,
            _ => {
                let end = doc.lines[lines.start].range.end;
                end..end
            }
        })
    }

    /// The block of code line `line` is in, and its lines, when a formula or a diagram is drawn in its place (#42):
    /// its first line's block holds the figure.
    fn drawn_lines(&self, line: usize) -> Option<(usize, Range<usize>)> {
        let doc = self.styler.doc();
        let code = match doc.lines.get(line)?.kind {
            LineKind::FenceOpen(code) | LineKind::Code(code) | LineKind::FenceClose(code) => code,
            _ => return None,
        };
        let lines = doc.code_blocks.get(code)?.lines.clone();
        let block = self.layout.first_lines.binary_search(&lines.start).ok()?;
        let drawn = self.layout.blocks.get(block)?.flow.pieces.iter().any(|piece| matches!(piece.kind, PieceKind::Figure(_)));
        drawn.then_some((code, lines))
    }

    /// Takes a place on a formula or a diagram into its source, which then shows (#42): coming from before it, the
    /// start of the source; from after it, or clicked, the end.
    fn snapped_in_figure(&self, offset: usize, from: Option<usize>) -> Option<usize> {
        let source = self.figure_at(offset)?;
        Some(match from {
            Some(from) if from < offset => source.start,
            _ => source.end,
        })
    }

    /// Keeps a place in a table drawn as one in a cell's text (#42): past a cell's end it goes on at the next cell's
    /// start, before a cell's start back at the end of the one before, and past the first or last cell out of the
    /// table. None for a place in a cell, or not in such a table.
    fn snapped_in_table(&self, offset: usize, from: Option<usize>) -> Option<usize> {
        let (block, _, table) = self.layout.table_at(offset)?;
        let start = self.layout.starts[block];
        let at = offset - start;
        let cells: Vec<Range<usize>> = table.text_cells().map(|(_, _, source)| source).collect();
        if cells.iter().any(|cell| cell.start <= at && at <= cell.end) {
            return None;
        }
        let (first, last, length) = (start + table.bytes.start, start + table.bytes.end, self.text().len());
        Some(if from.is_some_and(|from| from > offset) {
            match cells.iter().rev().find(|cell| cell.end < at) {
                Some(cell) => start + cell.end,
                None => match self.text_past_table(block, false) {
                    Some(line) => line,
                    None if first > 0 => first - 1,
                    None => cells.first().map_or(offset, |cell| start + cell.start),
                },
            }
        } else {
            match cells.iter().find(|cell| cell.start > at) {
                Some(cell) => start + cell.start,
                None => match self.text_past_table(block, true) {
                    Some(line) => line,
                    None if last < length => last + 1,
                    None => cells.last().map_or(offset, |cell| start + cell.end),
                },
            }
        })
    }

    /// The table block `block` draws, its lines, and where the nearest line with text after it starts (`down`) or the
    /// one before it ends: a line right next to a table would be one of its rows, so the caret leaving it goes past
    /// the blank lines by it (#42).
    fn text_past_table(&self, block: usize, down: bool) -> Option<usize> {
        let doc = self.styler.doc();
        let first = self.layout.first_lines[block];
        let lines = doc.tables.iter().find(|t| t.lines.contains(&first))?.lines.clone();
        if down {
            doc.lines[lines.end..].iter().find(|line| line.kind != LineKind::Blank).map(|line| line.text_start())
        } else {
            doc.lines[..lines.start].iter().rev().find(|line| line.kind != LineKind::Blank).map(|line| line.range.end)
        }
    }

    /// Moves the caret, or with `select` only the end of the selection it is at.
    fn move_to(&mut self, canvas: &mut CodeCanvas, offset: usize, select: bool, by_keyboard: bool, on_line: bool) {
        let from = by_keyboard.then_some(self.head);
        if select {
            let target = self.snapped(offset, from, on_line, true);
            self.head = target;
        } else {
            self.head = self.snapped(offset, from, on_line, false);
            self.anchor = self.head;
        }
        self.selection_moved(canvas);
    }

    /// After the selection was changed by hand: the code view's caret follows.
    fn selection_moved(&mut self, canvas: &mut CodeCanvas) {
        self.placed = true;
        self.blink_from = Instant::now();
        self.reveal_pending = true;
        if self.editable {
            let selection = self.canvas_selection();
            canvas.set_rendered_selection(selection.anchor, selection.head);
        }
    }

    fn line_at(&self, offset: usize) -> Option<(usize, Range<usize>, usize)> {
        let doc = self.styler.doc();
        if doc.lines.is_empty() {
            return None;
        }
        let index = doc.line_index(offset);
        let line = &doc.lines[index];
        Some((index, line.range.clone(), line.text_start()))
    }

    fn character_before(&self, offset: usize) -> usize {
        let Some((_, range, _)) = self.line_at(offset) else { return 0 };
        if offset <= range.start {
            return offset.saturating_sub(1);
        }
        range.start + text_editing::character_boundary(&self.text()[range.clone()], offset - range.start, false)
    }

    fn character_after(&self, offset: usize) -> usize {
        let Some((_, range, _)) = self.line_at(offset) else { return 0 };
        if offset >= range.end {
            return (offset + 1).min(self.text().len());
        }
        range.start + text_editing::character_boundary(&self.text()[range.clone()], offset - range.start, true)
    }

    fn word_before(&self, offset: usize) -> usize {
        let Some((_, range, content)) = self.line_at(offset) else { return 0 };
        if offset <= content {
            return range.start.saturating_sub(1).min(offset);
        }
        (range.start + text_editing::word_boundary(&self.text()[range.clone()], offset - range.start, false)).max(content)
    }

    fn word_after(&self, offset: usize) -> usize {
        let Some((_, range, _)) = self.line_at(offset) else { return 0 };
        if offset >= range.end {
            return (offset + 1).min(self.text().len());
        }
        range.start + text_editing::word_boundary(&self.text()[range.clone()], offset - range.start, true)
    }

    /// The start of the row the caret is on, and its end.
    fn row_ends(&self) -> (usize, usize) {
        if self.layout.blocks.is_empty() {
            return (0, 0);
        }
        if let Some(ends) = self.layout.table_row_ends(self.head) {
            return ends;
        }
        let (block, row) = self.layout.row_of(self.head);
        let bytes = self.layout.row_bytes(block, row);
        let flow = &self.layout.blocks[block].flow;
        let end = match flow.rows.get(row) {
            Some(found) if row + 1 < flow.rows.len() => self.layout.starts[block] + found.text_end as usize,
            _ => bytes.end,
        };
        (bytes.start, end.max(bytes.start))
    }

    /// Where a move by `rows` rows lands (negative: up), keeping to the x the moves started at.
    fn vertical_target(&mut self, rows: isize) -> usize {
        if self.layout.blocks.is_empty() {
            return 0;
        }
        let place = self.layout.caret(self.head);
        let x = *self.goal_x.get_or_insert(place.x);
        let down = rows > 0;
        // In a table drawn as one, its cells' rows come first (#42).
        if let Some(target) = self.layout.table_step(self.head, x, down) {
            return target;
        }
        let from_table = self.layout.table_at(self.head).is_some();
        let (mut block, mut row) = match self.layout.table_at(self.head) {
            Some((block, _, _)) => (block, if down { self.layout.blocks[block].flow.rows.len().saturating_sub(1) } else { 0 }),
            None => self.layout.row_of(self.head),
        };
        let mut left = rows.unsigned_abs();
        while left > 0 {
            if rows < 0 {
                if row > 0 {
                    row -= 1;
                } else {
                    // The block above that has rows.
                    let Some(above) = (0..block).rev().find(|b| !self.layout.blocks[*b].flow.rows.is_empty()) else { return 0 };
                    block = above;
                    row = self.layout.blocks[block].flow.rows.len() - 1;
                }
            } else if row + 1 < self.layout.blocks[block].flow.rows.len() {
                row += 1;
            } else {
                let Some(below) = (block + 1..self.layout.blocks.len()).find(|b| !self.layout.blocks[*b].flow.rows.is_empty()) else {
                    return self.text().len();
                };
                block = below;
                row = 0;
            }
            left -= 1;
        }
        // Out of a table: past the blank lines by it, onto text (#42). What is typed on a blank line right after a
        // table is one of its rows.
        if from_table {
            let doc = self.styler.doc();
            while doc.lines.get(self.layout.first_lines[block]).is_some_and(|line| line.kind == LineKind::Blank) {
                let has_rows = |b: &usize| !self.layout.blocks[*b].flow.rows.is_empty();
                let next = if down { (block + 1..self.layout.blocks.len()).find(has_rows) } else { (0..block).rev().find(has_rows) };
                let Some(next) = next else { break };
                block = next;
                row = if down { 0 } else { self.layout.blocks[block].flow.rows.len() - 1 };
            }
        }
        // Into a table from above or below: its first row, or its last.
        if let Some(target) = self.layout.table_entry(block, x, down) {
            return target;
        }
        let found = &self.layout.blocks[block].flow.rows[row];
        self.layout.offset_at(Point::new(x, self.layout.tops[block] + found.top + found.height / 2.0))
    }

    // MARK: Tables (#42)

    /// Down (or right) out of the last row of a table with nothing but blank lines after it, or up (left) out of the
    /// first with nothing but blank lines before it: two blank lines are made there and the caret goes past them, out
    /// of the table, as on the Mac. A line of text right next to a table would be one of its rows.
    fn room_past_table(&mut self, canvas: &mut CodeCanvas, down: bool, sideways: bool) -> bool {
        if !self.editable || !self.selection().is_empty() {
            return false;
        }
        let Some((block, _, _)) = self.layout.table_at(self.head) else { return false };
        if sideways {
            // A cell past this one: the move goes there. (With nothing past the table, it stays where it is.)
            let next = if down { self.character_after(self.head) } else { self.character_before(self.head) };
            let next = self.snapped(next, Some(self.head), false, false);
            if next != self.head && self.layout.table_at(next).is_some_and(|(found, _, _)| found == block) {
                return false;
            }
        } else {
            let place = self.layout.caret(self.head);
            let x = *self.goal_x.get_or_insert(place.x);
            // A row past this one: the move goes there.
            if self.layout.table_step(self.head, x, down).is_some() {
                return false;
            }
        }
        if self.text_past_table(block, down).is_some() {
            return false;
        }
        let doc = self.styler.doc();
        let first = self.layout.first_lines[block];
        let Some(lines) = doc.tables.iter().find(|t| t.lines.contains(&first)).map(|t| t.lines.clone()) else { return false };
        let past = if down { lines.end..doc.lines.len() } else { 0..lines.start };
        let missing = 2usize.saturating_sub(past.len());
        let length = self.text().len();
        let edit = if down {
            MdEdit { range: length..length, text: "\n".repeat(missing), selection: length + missing..length + missing }
        } else {
            MdEdit { range: 0..0, text: "\n".repeat(missing), selection: 0..0 }
        };
        self.apply(canvas, edit)
    }

    /// The cell of a table drawn as one that a place is in (its text's ends included): the table, row, column, and
    /// the cell's text.
    fn cell_at(&self, offset: usize) -> Option<(usize, usize, usize, Range<usize>)> {
        self.layout.table_at(offset)?;
        let doc = self.styler.doc();
        let table = match doc.lines.get(doc.line_index(offset))?.kind {
            LineKind::TableHeader(table) | LineKind::TableDelimiter(table) | LineKind::TableRow { table, .. } => table,
            _ => return None,
        };
        let info = doc.tables.get(table)?;
        info.rows.iter().enumerate().find_map(|(row, cells)| {
            cells.iter().position(|cell| cell.start <= offset && offset <= cell.end).map(|column| (table, row, column, cells[column].clone()))
        })
    }

    /// The cell the whole selection is in.
    fn selection_cell(&self) -> Option<(usize, usize, usize, Range<usize>)> {
        let selection = self.selection();
        self.cell_at(selection.start).filter(|cell| selection.end <= cell.3.end)
    }

    /// Whether the text before `at` ends with a backslash that escapes what comes next.
    fn escapes_next(&self, at: usize) -> bool {
        self.text().as_bytes()[..at].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
    }

    /// What replaces a selection that reaches over cells of one table drawn as one: what it holds of their text
    /// taken out, `put` in the first of them, the pipes and lines kept. None for a selection not like that.
    fn over_cells(&self, put: &str) -> Option<MdEdit> {
        let selection = self.selection();
        if selection.is_empty() || self.selection_cell().is_some() {
            return None;
        }
        let (block, _, table) = self.layout.table_at(selection.start)?;
        let start = self.layout.starts[block];
        if selection.end > start + table.bytes.end {
            return None;
        }
        let mut text = String::new();
        let (mut at, mut caret) = (selection.start, None);
        for (_, _, cell) in table.text_cells() {
            let cell = start + cell.start..start + cell.end;
            if cell.end < selection.start || cell.start > selection.end {
                continue;
            }
            let (from, to) = (cell.start.max(selection.start), cell.end.min(selection.end));
            if from > at {
                text.push_str(&self.text()[at..from]);
            }
            if caret.is_none() {
                text.push_str(put);
                caret = Some(selection.start + text.len());
            }
            at = at.max(to);
        }
        if at < selection.end {
            text.push_str(&self.text()[at..selection.end]);
        }
        let caret = caret.unwrap_or(selection.start);
        Some(MdEdit { range: selection, text, selection: caret..caret })
    }

    /// Typed or pasted text put into the cell the selection is in, or over the cells it reaches. Whether it was.
    fn put_in_cells(&mut self, canvas: &mut CodeCanvas, text: &str) -> bool {
        let selection = self.selection();
        if let Some(edit) = self.over_cells(&editing::cell_text(text, false)) {
            self.apply(canvas, edit);
            return true;
        }
        let Some((_, _, _, cell)) = self.selection_cell() else { return false };
        let text = editing::cell_text(text, self.escapes_next(selection.start));
        if cell.is_empty() && selection.is_empty() {
            if let Some(edit) = editing::into_empty_cell(self.context(&selection), cell.start, &text) {
                self.apply(canvas, edit);
                return true;
            }
        }
        let wrapped = editing::wrap_selection(self.context(&selection), &text);
        if !self.smart(canvas, wrapped) {
            self.insert(canvas, &text);
        }
        true
    }

    /// Keys that work on the cells of a table drawn as one. Whether the key was taken.
    fn table_key(&mut self, command: &EditCommand, canvas: &mut CodeCanvas) -> bool {
        let selection = self.selection();
        if matches!(command, EditCommand::Backspace { .. } | EditCommand::Delete { .. }) {
            if let Some(edit) = self.over_cells("") {
                self.apply(canvas, edit);
                return true;
            }
        }
        let Some((table, row, column, cell)) = self.selection_cell() else { return false };
        match *command {
            // A cell's text ends where it does: its pipes are never taken away.
            EditCommand::Backspace { word } if selection.is_empty() => {
                let head = self.head;
                if head > cell.start {
                    let target = if word { self.word_before(head) } else { self.character_before(head) }.max(cell.start);
                    self.apply(canvas, MdEdit { range: target..head, text: String::new(), selection: target..target });
                }
            }
            EditCommand::Delete { word } if selection.is_empty() => {
                let head = self.head;
                if head < cell.end {
                    let target = if word { self.word_after(head) } else { self.character_after(head) }.min(cell.end);
                    self.apply(canvas, MdEdit { range: head..target, text: String::new(), selection: head..head });
                }
            }
            EditCommand::Tab { back } => self.step_cell(canvas, table, row, column, if back { CellStep::Back } else { CellStep::Next }),
            EditCommand::Newline => self.step_cell(canvas, table, row, column, CellStep::Down),
            _ => return false,
        }
        true
    }

    /// Tab, Shift+Tab and Return in a cell: the next cell, the one before, the one below. Past the last row a new
    /// row is made for Tab and Return.
    fn step_cell(&mut self, canvas: &mut CodeCanvas, table: usize, row: usize, column: usize, step: CellStep) {
        let Some(info) = self.styler.doc().tables.get(table).cloned() else { return };
        let shown: Vec<usize> = match self.layout.table_at(self.head) {
            Some((_, _, layout)) => (0..info.rows.len()).filter(|r| layout.rows.get(*r).is_some_and(|h| *h > 0.0)).collect(),
            None => (0..info.rows.len()).collect(),
        };
        let last_of = |r: usize| info.rows[r].len().saturating_sub(1);
        let target = match step {
            CellStep::Next if column + 1 < info.rows[row].len() => Some((row, column + 1)),
            CellStep::Next => shown.iter().find(|r| **r > row).map(|r| (*r, 0)),
            CellStep::Back if column > 0 => Some((row, column - 1)),
            CellStep::Back => shown.iter().rev().find(|r| **r < row).map(|r| (*r, last_of(*r))),
            CellStep::Down => shown.iter().find(|r| **r > row).map(|r| (*r, column.min(last_of(*r)))),
        };
        match target {
            Some((r, c)) => {
                if let Some(cell) = info.rows[r].get(c) {
                    self.goal_x = None;
                    self.move_to(canvas, cell.end, false, false, true);
                }
            }
            None if step != CellStep::Back => {
                let selection = self.selection();
                let column = if step == CellStep::Down { column } else { 0 };
                if let Some(edit) = editing::table_insert_row(self.context(&selection), table, info.rows.len() - 1, column) {
                    self.apply(canvas, edit);
                }
            }
            None => {}
        }
    }

    /// The cell of a table the caret is in, for the page's menu: what can be done to the table there.
    pub fn table_spot(&self) -> Option<TableSpot> {
        if !self.editable {
            return None;
        }
        let (table, row, column, _) = self.cell_at(self.head)?;
        let info = &self.styler.doc().tables[table];
        Some(TableSpot { row, column, columns: info.alignments.len(), alignment: info.alignments.get(column).copied().unwrap_or(Alignment::None) })
    }

    /// Changes the table the caret is in: rows and columns put in and taken out, a column aligned.
    pub fn change_table(&mut self, canvas: &mut CodeCanvas, change: TableChange) -> bool {
        if !self.editable || canvas.has_composition() {
            return false;
        }
        let Some((table, row, column, _)) = self.cell_at(self.head) else { return false };
        let selection = self.selection();
        let cx = self.context(&selection);
        let edit = match change {
            TableChange::RowAbove if row > 0 => editing::table_insert_row(cx, table, row - 1, column),
            TableChange::RowAbove => None,
            TableChange::RowBelow => editing::table_insert_row(cx, table, row, column),
            TableChange::ColumnLeft => editing::table_insert_column(cx, table, row, column, false),
            TableChange::ColumnRight => editing::table_insert_column(cx, table, row, column, true),
            TableChange::DeleteRow => editing::table_delete_row(cx, table, row, column),
            TableChange::DeleteColumn => editing::table_delete_column(cx, table, row, column),
            TableChange::Align(alignment) => editing::table_align(cx, table, column, alignment),
        };
        edit.is_some_and(|edit| self.apply(canvas, edit))
    }

    // MARK: Changing the text

    fn context<'a>(&'a self, selection: &'a Range<usize>) -> EditContext<'a> {
        EditContext { text: self.styler.text(), doc: self.styler.doc(), selection }
    }

    /// Makes a change of the text through the canvas, which keeps it. Returns whether it was made.
    fn apply(&mut self, canvas: &mut CodeCanvas, edit: MdEdit) -> bool {
        if !self.editable || edit.range.end > self.text().len() {
            return false;
        }
        if edit.text == self.text()[edit.range.clone()] {
            // Nothing to change: the selection is all there is to it.
            self.anchor = edit.selection.start;
            self.head = edit.selection.end;
            self.selection_moved(canvas);
            return true;
        }
        let kind = if edit.range.is_empty() && !edit.text.contains('\n') && edit.text.chars().count() <= 8 {
            EditKind::Typing
        } else if edit.text.is_empty() && self.text()[edit.range.clone()].chars().count() <= 2 {
            EditKind::Deleting
        } else {
            EditKind::Other
        };
        let (from, to) = (self.position_of(edit.range.start), self.position_of(edit.range.end));
        let before = self.canvas_selection();
        if !canvas.apply_rendered_edit(from, to, &edit.text, kind, before) {
            return false;
        }
        self.sync(canvas, false);
        let length = self.text().len();
        self.anchor = edit.selection.start.min(length);
        self.head = edit.selection.end.min(length);
        self.placed = true;
        // The code view's caret is where this one's is, so that undo comes back to the right place.
        let selection = self.canvas_selection();
        canvas.set_selection(selection.anchor, selection.head);
        self.goal_x = None;
        self.blink_from = Instant::now();
        self.reveal_pending = true;
        self.actions.push(MdAction::Edited);
        true
    }

    /// Replaces the selection, the caret going after what replaced it.
    /// Whether a place of the window is on the page.
    pub fn contains(&self, at: Point) -> bool {
        self.bounds.contains(at)
    }

    /// Picture files dropped on the page at a place of the window: the Markdown that shows them goes in there.
    /// Returns whether they were taken (they are pictures, and the page can be typed in).
    pub fn drop_pictures(&mut self, canvas: &mut CodeCanvas, files: &[std::path::PathBuf], at: Point) -> bool {
        if !self.editable || files.is_empty() || !files.iter().all(|file| markdown_assets::is_picture(file)) || self.layout.blocks.is_empty() {
            return false;
        }
        let offset = self.layout.offset_at(self.in_layout(at));
        self.put_pictures(canvas, files, None, Some(offset))
    }

    /// Puts pictures where `markdown_assets` places them and the Markdown that shows them at `offset` (the
    /// selection when None).
    fn put_pictures(&mut self, canvas: &mut CodeCanvas, files: &[std::path::PathBuf], png: Option<&[u8]>, offset: Option<usize>) -> bool {
        let (Some(folder), root) = self.pictures.place() else { return false };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let Some(markdown) = markdown_assets::place(files, png, folder, root, now) else { return false };
        let range = offset.map_or_else(|| self.selection(), |at| at..at);
        let caret = range.start + markdown.len();
        self.apply(canvas, MdEdit { range, text: markdown, selection: caret..caret })
    }

    fn insert(&mut self, canvas: &mut CodeCanvas, text: &str) -> bool {
        let range = self.selection();
        let caret = range.start + text.len();
        self.apply(canvas, MdEdit { range, text: text.to_string(), selection: caret..caret })
    }

    fn smart(&mut self, canvas: &mut CodeCanvas, smart: Smart) -> bool {
        match smart {
            Smart::Pass => false,
            Smart::Nothing => true,
            Smart::Edit(edit) => {
                self.apply(canvas, edit);
                true
            }
        }
    }

    fn delete(&mut self, canvas: &mut CodeCanvas, target: impl FnOnce(&Self, usize) -> usize) {
        let mut range = self.selection();
        if range.is_empty() {
            let other = target(self, self.head);
            range = other.min(self.head)..other.max(self.head);
        }
        if !range.is_empty() {
            let caret = range.start;
            self.apply(canvas, MdEdit { range, text: String::new(), selection: caret..caret });
        }
    }

    /// Ticks a task or takes its tick away.
    fn toggle_task(&mut self, canvas: &mut CodeCanvas, line: usize) {
        let selection = self.selection();
        let (anchor, head, placed) = (self.anchor, self.head, self.placed);
        if let Smart::Edit(mut edit) = editing::toggle_task(self.context(&selection), line) {
            edit.selection = selection;
            if self.apply(canvas, edit) {
                // The box is as long ticked as not: the selection is where it was, the way round it was. (And a
                // tick is not the caret being put anywhere.)
                self.anchor = anchor;
                self.head = head;
                self.placed = placed;
                let mirrored = self.canvas_selection();
                canvas.set_selection(mirrored.anchor, mirrored.head);
                self.reveal_pending = false;
            }
        }
    }

    // MARK: The keyboard

    fn handle_input(&mut self, ui: &mut Ui, canvas: &mut CodeCanvas, clipboard: &mut dyn Clipboard) {
        if ui.is_consumed() {
            return;
        }
        let Some(event) = ui.event.clone() else { return };
        let handled = match &event {
            Event::Key { key, mods, .. } => self.handle_key(*key, *mods, canvas, clipboard),
            Event::Text(text) => self.handle_text(text, canvas),
            Event::Preedit { text, caret } => self.handle_preedit(text, *caret, canvas),
            _ => false,
        };
        if handled {
            ui.consume();
            self.blink_from = Instant::now();
        }
    }

    fn handle_text(&mut self, text: &str, canvas: &mut CodeCanvas) -> bool {
        if !self.editable {
            return false;
        }
        if canvas.has_composition() {
            // What the input method composed becomes text: the canvas, which holds the composition, ends it.
            canvas.commit_text(text);
            self.sync(canvas, true);
            self.actions.push(MdAction::Edited);
            return true;
        }
        let typed: String = text.chars().filter(|c| !c.is_control()).collect();
        if typed.is_empty() {
            return true;
        }
        if self.put_in_cells(canvas, &typed) {
            return true;
        }
        let selection = self.selection();
        let wrapped = editing::wrap_selection(self.context(&selection), &typed);
        if !self.smart(canvas, wrapped) {
            self.insert(canvas, &typed);
        }
        true
    }

    fn handle_preedit(&mut self, text: &str, caret: Option<usize>, canvas: &mut CodeCanvas) -> bool {
        if !self.editable {
            return false;
        }
        if !canvas.has_composition() {
            if text.is_empty() {
                return false;
            }
            // In an empty cell the composition goes in after the space that follows its pipe, not against the pipe
            // after it (#42).
            if let Some((_, _, _, cell)) = self.selection_cell().filter(|c| c.3.is_empty() && self.anchor == self.head) {
                let bytes = self.text().as_bytes();
                let spaces = bytes[..cell.start].iter().rev().take_while(|b| **b == b' ' || **b == b'\t').count();
                if spaces >= 2 && bytes.get(cell.start - spaces - 1) == Some(&b'|') {
                    self.head = cell.start - spaces + 1;
                    self.anchor = self.head;
                }
            }
            let selection = self.canvas_selection();
            canvas.set_selection(selection.anchor, selection.head);
        }
        let handled = canvas.compose(text, caret);
        self.sync(canvas, true);
        handled
    }

    fn handle_key(&mut self, key: Key, mods: Modifiers, canvas: &mut CodeCanvas, clipboard: &mut dyn Clipboard) -> bool {
        if canvas.has_composition() {
            // The input method has the keys while it composes.
            return true;
        }
        if key == Key::Escape && mods.none() {
            if self.anchor != self.head {
                self.anchor = self.head;
                self.selection_moved(canvas);
            } else {
                self.actions.push(MdAction::Exit);
            }
            return true;
        }
        if !self.editable {
            return self.handle_viewing_key(key, mods, clipboard);
        }
        let selection = self.selection();
        if mods == Modifiers::CTRL {
            match key {
                Key::Char('b') => {
                    let toggled = editing::toggle(self.context(&selection), SpanKind::Strong, "**");
                    self.smart(canvas, toggled);
                    return true;
                }
                Key::Char('i') => {
                    let toggled = editing::toggle(self.context(&selection), SpanKind::Emphasis, "*");
                    self.smart(canvas, toggled);
                    return true;
                }
                Key::Up | Key::Down => {
                    let step = self.styler.metrics().line_height;
                    self.scroll.offset += if key == Key::Up { -step } else { step };
                    self.actions.push(MdAction::UserScrolled);
                    return true;
                }
                // A row below the one the caret is in (#42).
                Key::Enter if self.selection_cell().is_some() => {
                    self.change_table(canvas, TableChange::RowBelow);
                    return true;
                }
                _ => {}
            }
        }
        let Some(command) = EditCommand::from_key(key, mods) else { return false };
        if self.table_key(&command, canvas) {
            if !matches!(command, EditCommand::Up { .. } | EditCommand::Down { .. }) {
                self.goal_x = None;
            }
            return true;
        }
        if !matches!(command, EditCommand::Up { .. } | EditCommand::Down { .. } | EditCommand::PageUp { .. } | EditCommand::PageDown { .. }) {
            self.goal_x = None;
        }
        match command {
            EditCommand::Left { word, select } if !word && !select && selection.is_empty() && self.room_past_table(canvas, false, true) => {}
            EditCommand::Right { word, select } if !word && !select && selection.is_empty() && self.room_past_table(canvas, true, true) => {}
            EditCommand::Left { word, select } => {
                let target = if !select && !selection.is_empty() && !word {
                    selection.start
                } else if word {
                    self.word_before(self.head)
                } else {
                    self.character_before(self.head)
                };
                self.move_to(canvas, target, select, true, false);
            }
            EditCommand::Right { word, select } => {
                let target = if !select && !selection.is_empty() && !word {
                    selection.end
                } else if word {
                    self.word_after(self.head)
                } else {
                    self.character_after(self.head)
                };
                self.move_to(canvas, target, select, true, false);
            }
            EditCommand::Up { select } => {
                if select || !self.room_past_table(canvas, false, false) {
                    let target = self.vertical_target(-1);
                    self.move_to(canvas, target, select, true, true);
                }
            }
            EditCommand::Down { select } => {
                if select || !self.room_past_table(canvas, true, false) {
                    let target = self.vertical_target(1);
                    self.move_to(canvas, target, select, true, true);
                }
            }
            EditCommand::Home { select } => {
                let target = self.row_ends().0;
                self.move_to(canvas, target, select, true, true);
            }
            EditCommand::End { select } => {
                let target = self.row_ends().1;
                self.move_to(canvas, target, select, true, true);
            }
            EditCommand::DocStart { select } => self.move_to(canvas, 0, select, true, true),
            EditCommand::DocEnd { select } => {
                let end = self.text().len();
                self.move_to(canvas, end, select, true, true);
            }
            EditCommand::PageUp { select } | EditCommand::PageDown { select } => {
                let up = matches!(command, EditCommand::PageUp { .. });
                let page = (self.bounds.h - self.styler.metrics().line_height * 2.0).max(self.styler.metrics().line_height);
                let place = self.layout.caret(self.head);
                let x = *self.goal_x.get_or_insert(place.x);
                let y = place.top + place.height / 2.0 + if up { -page } else { page };
                let target = self.layout.offset_at(Point::new(x, y.clamp(0.0, self.layout.height())));
                self.scroll.offset += if up { -page } else { page };
                self.move_to(canvas, target, select, true, true);
            }
            EditCommand::Backspace { word } => {
                let marker = if selection.is_empty() && !word { editing::delete_marker(self.context(&selection)) } else { Smart::Pass };
                if !self.smart(canvas, marker) {
                    self.delete(canvas, |view, at| if word { view.word_before(at) } else { view.character_before(at) });
                }
            }
            EditCommand::Delete { word } => {
                self.delete(canvas, |view, at| if word { view.word_after(at) } else { view.character_after(at) });
            }
            EditCommand::SelectAll => {
                self.anchor = 0;
                self.head = self.text().len();
                self.selection_moved(canvas);
                self.reveal_pending = false;
            }
            EditCommand::Copy => self.copy(clipboard),
            EditCommand::Cut => self.cut(canvas, clipboard),
            EditCommand::Paste => self.paste(canvas, clipboard),
            EditCommand::Undo | EditCommand::Redo => {
                if command == EditCommand::Undo {
                    canvas.undo();
                } else {
                    canvas.redo();
                }
                self.sync(canvas, true);
                self.actions.push(MdAction::Edited);
            }
            EditCommand::Newline => {
                let broken = editing::break_line(self.context(&selection), mods.shift);
                if !self.smart(canvas, broken) {
                    self.insert(canvas, "\n");
                }
            }
            EditCommand::Tab { back } => {
                let shifted = editing::shift_lines(self.context(&selection), back);
                if !self.smart(canvas, shifted) && !back {
                    self.insert(canvas, "\t");
                }
            }
        }
        true
    }

    /// Keys of a text that cannot be typed in: scrolling, copying.
    fn handle_viewing_key(&mut self, key: Key, mods: Modifiers, clipboard: &mut dyn Clipboard) -> bool {
        let line = self.styler.metrics().line_height;
        let page = (self.bounds.h - line * 2.0).max(line);
        let ctrl_only = mods == Modifiers::CTRL;
        match key {
            Key::Down if mods.none() => self.scroll.offset += line * 3.0,
            Key::Up if mods.none() => self.scroll.offset -= line * 3.0,
            Key::Down if ctrl_only => self.scroll.offset += line,
            Key::Up if ctrl_only => self.scroll.offset -= line,
            Key::PageDown if mods.none() => self.scroll.offset += page,
            Key::PageUp if mods.none() => self.scroll.offset -= page,
            Key::Space if mods.none() || mods == Modifiers::SHIFT => self.scroll.offset += if mods.shift { -page } else { page },
            Key::Home if mods.none() || ctrl_only => self.scroll.offset = 0.0,
            Key::End if mods.none() || ctrl_only => self.scroll.offset = f32::MAX,
            Key::Char('a') if ctrl_only => {
                self.anchor = 0;
                self.head = self.text().len();
                return true;
            }
            Key::Char('c') | Key::Insert if ctrl_only => {
                self.copy(clipboard);
                return true;
            }
            _ => return false,
        }
        self.actions.push(MdAction::UserScrolled);
        true
    }

    pub fn select_all(&mut self, canvas: &mut CodeCanvas) {
        self.anchor = 0;
        self.head = self.text().len();
        self.selection_moved(canvas);
    }

    /// Puts `marker` around the selection, or takes it away (bold, italic and the like from a menu).
    pub fn format(&mut self, canvas: &mut CodeCanvas, kind: SpanKind, marker: &str) {
        if !self.editable || canvas.has_composition() {
            return;
        }
        let selection = self.selection();
        let toggled = editing::toggle(self.context(&selection), kind, marker);
        self.smart(canvas, toggled);
    }

    pub fn copy(&mut self, clipboard: &mut dyn Clipboard) {
        if let Some(text) = self.selected_text() {
            clipboard.set(&text);
        }
    }

    pub fn cut(&mut self, canvas: &mut CodeCanvas, clipboard: &mut dyn Clipboard) {
        if self.editable && !self.selection().is_empty() && !canvas.has_composition() {
            self.copy(clipboard);
            // Over cells of a table their text goes, the table stays.
            match self.over_cells("") {
                Some(edit) => {
                    self.apply(canvas, edit);
                }
                None => self.delete(canvas, |_, at| at),
            }
        }
    }

    /// Pastes the clipboard's text. An address pasted over selected words makes them a link to it.
    pub fn paste(&mut self, canvas: &mut CodeCanvas, clipboard: &mut dyn Clipboard) {
        if !self.editable || canvas.has_composition() {
            return;
        }
        // Picture files copied in the file manager, or a picture itself (a screenshot) with no text beside it.
        let files = clipboard.files();
        if !files.is_empty() {
            if files.iter().all(|file| markdown_assets::is_picture(file)) && self.put_pictures(canvas, &files, None, None) {
                return;
            }
        } else if clipboard.get().is_none_or(|t| t.is_empty()) {
            if let Some(png) = clipboard.image() {
                self.put_pictures(canvas, &[], Some(&png), None);
            }
            return;
        }
        let Some(pasted) = clipboard.get().filter(|t| !t.is_empty()) else { return };
        let pasted = pasted.replace("\r\n", "\n").replace('\r', "\n");
        // Into a cell of a table: on its one line, its pipes escaped.
        if self.put_in_cells(canvas, &pasted) {
            return;
        }
        let selection = self.selection();
        let link = editing::paste_link(self.context(&selection), &pasted);
        if !self.smart(canvas, link) {
            self.insert(canvas, &pasted);
        }
    }

    // MARK: The mouse

    /// Where the tick box of a task line stands, from the layout's top left.
    fn tick_box(&self, block: usize, backend: &dyn crate::paint::Backend) -> Option<Rect> {
        let laid = self.layout.blocks.get(block)?;
        let look = laid.look();
        if !matches!(look.marker, Some(Marker::Task { .. })) {
            return None;
        }
        let row = laid.flow.rows.first()?;
        let metrics = self.styler.metrics();
        let baseline = self.layout.tops[block] + row.top + row.baseline;
        let size = (metrics.base * 0.95).round();
        let right = look.marker_x + metrics.list_indent - (metrics.base * 0.45).round();
        let cap = backend.metrics(metrics.body).ascent * 0.74;
        Some(Rect::new(right - size, (baseline - cap / 2.0 - size / 2.0).round(), size, size))
    }

    /// Where the link under a point leads (the point given from the layout's top left).
    fn link_at(&self, p: Point) -> Option<Arc<str>> {
        self.layout.frag_at(p).and_then(|hit| hit.piece.link.clone())
    }

    fn handle_mouse(&mut self, ui: &mut Ui, id: Id, r: &crate::ui::Response, canvas: &mut CodeCanvas) {
        let p = self.in_layout(ui.mouse());
        if r.secondary {
            ui.focus(id);
            if !self.layout.blocks.is_empty() {
                // As in other editors, a right click outside the selection moves the caret there first.
                let offset = self.layout.offset_at(p);
                let selection = self.selection();
                if selection.is_empty() || offset < selection.start || offset > selection.end {
                    self.anchor = offset;
                    self.head = offset;
                    self.goal_x = None;
                    self.selection_moved(canvas);
                }
            }
            let link = self.link_at(p).map(|link| link.to_string());
            self.actions.push(MdAction::ContextMenu { at: ui.mouse(), link });
            ui.consume();
            return;
        }
        if r.hovered && self.drag.is_none() {
            let block = if self.layout.blocks.is_empty() { None } else { Some(self.layout.block_at(p.y.max(0.0))) };
            let over_tick = self.editable && block.and_then(|b| self.tick_box(b, ui.backend)).is_some_and(|b| b.inset(-3.0).contains(p));
            let over_link = !self.editable && self.link_at(p).is_some();
            ui.set_cursor(if over_tick || over_link { CursorIcon::Hand } else { CursorIcon::Text });
        }
        if r.pressed {
            ui.focus(id);
            if canvas.has_composition() {
                // A click ends whatever an input method was composing.
                canvas.commit_composition();
                canvas.ime_cancel = false;
                ui.st.ime_reset = true;
                self.sync(canvas, true);
                self.actions.push(MdAction::Edited);
            }
            self.goal_x = None;
            self.blink_from = Instant::now();
            if self.layout.blocks.is_empty() {
                return;
            }
            let block = self.layout.block_at(p.y.max(0.0));
            if self.editable && self.tick_box(block, ui.backend).is_some_and(|b| b.inset(-3.0).contains(p)) {
                self.toggle_task(canvas, self.layout.first_lines[block]);
                return;
            }
            if r.mods.ctrl || !self.editable {
                if let Some(link) = self.link_at(p) {
                    self.actions.push(MdAction::OpenLink(link.to_string()));
                    return;
                }
            }
            let offset = self.layout.offset_at(p);
            if r.triple_clicked {
                // In a cell of a table: the cell's text (#42).
                let range = match self.cell_at(offset) {
                    Some((_, _, _, cell)) => cell,
                    None => self.line_at(offset).map_or(0..0, |(_, range, content)| content.min(range.end)..range.end),
                };
                self.anchor = range.start;
                self.head = range.end;
                self.drag = Some(Drag { grain: Grain::Line, origin: range });
            } else if r.double_clicked {
                let range = self.line_at(offset).map_or(0..0, |(_, range, _)| {
                    let word = word_range(&self.text()[range.clone()], offset - range.start);
                    range.start + word.start..range.start + word.end
                });
                self.anchor = range.start;
                self.head = range.end;
                self.drag = Some(Drag { grain: Grain::Word, origin: range });
            } else {
                let offset = self.snapped(offset, None, true, false);
                if r.mods.shift {
                    self.head = offset;
                } else {
                    self.anchor = offset;
                    self.head = offset;
                }
                self.drag = Some(Drag { grain: Grain::Character, origin: self.anchor..self.anchor });
            }
            return;
        }
        if r.dragging {
            let Some(drag) = self.drag.clone() else { return };
            // Past the top or the bottom the view follows the mouse.
            let mouse = ui.mouse();
            if mouse.y < self.bounds.y {
                self.scroll.offset -= ((self.bounds.y - mouse.y) * 0.4).clamp(2.0, 40.0);
                ui.request_repaint();
            } else if mouse.y > self.bounds.bottom() {
                self.scroll.offset += ((mouse.y - self.bounds.bottom()) * 0.4).clamp(2.0, 40.0);
                ui.request_repaint();
            }
            self.scroll.clamp(self.content_height(), self.bounds.h);
            let offset = self.layout.offset_at(self.in_layout(mouse));
            let reach = match drag.grain {
                Grain::Character => offset..offset,
                Grain::Word => self.line_at(offset).map_or(offset..offset, |(_, range, _)| {
                    let word = word_range(&self.text()[range.clone()], offset - range.start);
                    range.start + word.start..range.start + word.end
                }),
                Grain::Line => self.line_at(offset).map_or(offset..offset, |(_, range, content)| content.min(range.end)..range.end),
            };
            if reach.start < drag.origin.start {
                self.anchor = drag.origin.end;
                self.head = if drag.grain == Grain::Character { self.snapped(reach.start, None, true, true) } else { reach.start };
            } else {
                self.anchor = drag.origin.start;
                self.head = if drag.grain == Grain::Character { self.snapped(reach.end, None, true, true) } else { reach.end.max(drag.origin.end) };
            }
            self.blink_from = Instant::now();
            return;
        }
        if self.drag.take().is_some() {
            // The button was let go: what the selection is in shows as written now.
            self.selection_moved(canvas);
            self.reveal_pending = false;
        }
    }

    // MARK: A frame

    /// Draws the view in `rect` and handles this frame's event. The canvas holds the text.
    pub fn show(&mut self, ui: &mut Ui, id: Id, rect: Rect, canvas: &mut CodeCanvas, clipboard: &mut dyn Clipboard) -> Vec<MdAction> {
        let focused = ui.has_focus(id);
        self.bounds = rect;
        self.set_look(ui.theme);
        self.sync(canvas, false);
        self.note_find(canvas);
        self.place_column(rect);
        self.ensure_layout(ui, focused);
        self.arrive();
        let (scrolled_from, following) = (self.scroll.offset, self.pending_top.is_some());

        // Like the code view, it does not call itself a text field: the commands' shortcuts work from it as they
        // do from there (Ctrl+F finds in the file, Ctrl+Z past the first edit undoes the last rollback).
        if focused {
            self.handle_input(ui, canvas, clipboard);
        } else if canvas.has_composition() && !ui.has_focus(crate::app::ids::canvas()) {
            // Whatever an input method was composing goes in as typed, rather than being lost.
            canvas.commit_composition();
            self.actions.push(MdAction::Edited);
        }
        if let Some(delta) = ui.scroll_target(id.with("scroll"), rect) {
            if ui.mods().ctrl {
                if delta.y.abs() > 0.5 {
                    self.actions.push(MdAction::Zoom(if delta.y < 0.0 { 1 } else { -1 }));
                }
            } else {
                self.scroll.offset += delta.y;
                self.actions.push(MdAction::UserScrolled);
            }
        }
        let response = ui.interact(id, rect);
        self.handle_mouse(ui, id, &response, canvas);

        // What the event changed is laid out before it is drawn.
        self.sync(canvas, false);
        self.note_find(canvas);
        self.ensure_layout(ui, ui.has_focus(id));
        self.follow_find(canvas);
        self.apply_pending_scroll();

        let focused = ui.has_focus(id);
        ui.clipped(rect, |ui| self.draw(ui, focused, canvas));
        let before = self.scroll.offset;
        vscrollbar(ui, id.with("bar"), rect, self.content_height(), &mut self.scroll);
        if self.scroll.offset != before {
            self.scroll.clamp(self.content_height(), rect.h);
            self.actions.push(MdAction::UserScrolled);
            ui.request_repaint();
        }
        // Whatever moved it (the wheel, the bar, a key, the caret going out of sight), the code view beside it
        // follows; not when this one was following that one.
        self.actions.retain(|a| *a != MdAction::Scrolled);
        if self.scroll.offset != scrolled_from && !following {
            self.actions.push(MdAction::Scrolled);
        }
        if std::mem::take(&mut canvas.ime_cancel) {
            ui.st.ime_reset = true;
        }
        if focused {
            canvas.leave_caret_to_rendered();
        }
        std::mem::take(&mut self.actions)
    }

    /// Where in the text the match Find is at stands.
    fn note_find(&mut self, canvas: &CodeCanvas) {
        let found = canvas.current_match.and_then(|index| canvas.matches.get(index)).filter(|m| m.side == Side::Right);
        self.found = found.map(|m| {
            self.offset_of(TextPosition::new(m.line, m.range.start))..self.offset_of(TextPosition::new(m.line, m.range.end))
        });
    }

    /// Brings the match Find is at into view when it moves on to another.
    fn follow_find(&mut self, canvas: &CodeCanvas) {
        let now = canvas.current_match.map(|index| (index, canvas.edit_count));
        if now == self.seen_match {
            return;
        }
        self.seen_match = now;
        let Some(found) = canvas.current_match.and_then(|index| canvas.matches.get(index)).filter(|m| m.side == Side::Right) else { return };
        if self.layout.blocks.is_empty() {
            return;
        }
        let place = self.layout.caret(self.offset_of(TextPosition::new(found.line, found.range.start)));
        let (top, view) = (TOP + place.top, self.bounds.h);
        if top < self.scroll.offset + 20.0 || top + place.height > self.scroll.offset + view - 40.0 {
            self.scroll.offset = (top - view * 0.3).max(0.0);
        }
    }

    // MARK: Drawing

    /// The panel a line is in, from the layout's top left: the background of its whole block.
    fn panel_rect(&self, line: usize) -> Option<Rect> {
        let lines = self.styler.block_lines(line)?;
        if lines.is_empty() {
            return None;
        }
        let first = self.layout.block_of_line(lines.start);
        let last = self.layout.block_of_line(lines.end - 1);
        let look = self.layout.blocks[first].look();
        let top = self.layout.tops[first] + look.gap_before;
        // A preview under the source is not in its panel.
        let preview = self.layout.blocks[last].preview.as_ref().map_or(0.0, |preview| preview.room);
        let bottom = self.layout.tops[last] + self.layout.blocks[last].height - preview;
        Some(Rect::new(look.panel_x, top, self.column_w - look.panel_x, bottom - top))
    }

    fn draw(&mut self, ui: &mut Ui, focused: bool, canvas: &CodeCanvas) {
        let theme = self.styler.theme().clone();
        let metrics = *self.styler.metrics();
        let bounds = self.bounds;
        ui.fill(bounds, theme.background);
        if self.layout.blocks.is_empty() {
            return;
        }
        let origin = self.origin();
        let at = |r: Rect| r.offset(origin.x, origin.y);
        let (view_top, view_bottom) = (bounds.y - origin.y, bounds.bottom() - origin.y);
        let visible = self.layout.blocks_between(view_top, view_bottom);
        let blocks: Vec<(usize, Rc<BlockLayout>, f32)> = visible.clone().map(|b| (b, self.layout.blocks[b].clone(), self.layout.tops[b])).collect();
        let text = self.styler.shared_text().clone();
        let selection = self.selection();

        // Behind the text: the backgrounds of blocks, the bars of quotes, rules.
        let mut drawn: Vec<Panel> = Vec::new();
        for (index, block, top) in &blocks {
            let look = block.look();
            if let Some(panel) = look.panel.filter(|p| !drawn.contains(p)) {
                drawn.push(panel);
                if let Some(rect) = self.panel_rect(self.layout.first_lines[*index]) {
                    ui.round(at(rect), 7.0, theme.code_background);
                }
            }
            for (order, bar) in look.quote_bars.iter().enumerate() {
                // A bar that starts with this line starts under the room above it.
                let gap = if order < look.quote_bars_above { 0.0 } else { look.gap_before };
                ui.fill(at(Rect::new(*bar, top + gap, 3.0, block.height - gap)), theme.quote_bar);
            }
            if look.rule {
                let middle = top + look.gap_before + (block.height - look.gap_before) / 2.0;
                ui.round(at(Rect::new(look.indent, middle.round() - 1.0, self.column_w - look.indent, 2.0)), 1.0, theme.hairline);
            }
            if look.underline && !look.collapsed {
                let after = block.looks.last().map_or(0.0, |l| l.space_after);
                let y = top + block.height - after + (metrics.base * 0.2).round();
                ui.fill(at(Rect::new(look.indent, y, self.column_w - look.indent, 1.0)), theme.hairline);
            }
        }
        for (index, block, top) in &blocks {
            let block_origin = Point::new(origin.x, origin.y + top);
            draw_backgrounds(ui, &block.flow, block_origin, &theme, bounds);
            let _ = index;
        }

        // What Find found, and the selection.
        self.draw_matches(ui, canvas, &blocks, &theme);
        if !selection.is_empty() {
            let color = if focused { theme.selection } else { theme.selection.alpha(theme.selection.a * 0.6) };
            for rect in self.layout.range_rects(selection.clone()) {
                if rect.bottom() >= view_top && rect.y <= view_bottom {
                    ui.fill(at(rect), color);
                }
            }
        }

        // The text.
        for (index, block, top) in &blocks {
            let start = self.layout.starts[*index];
            draw_text(ui, &block.flow, &text, start, Point::new(origin.x, origin.y + top), &theme, bounds);
        }

        // Over the text: what stands before list items, pictures, tables.
        for (index, block, top) in &blocks {
            if let Some(preview) = &block.preview {
                let rect = at(Rect::new(preview.origin.x, top + preview.origin.y, preview.figure.size.w, preview.figure.size.h));
                figure::draw(ui, &preview.figure, rect, &theme, metrics.mono, &mut self.math);
            }
            let look = block.look();
            if let (Some(marker), Some(row)) = (&look.marker, block.flow.rows.first()) {
                let baseline = origin.y + top + row.top + row.baseline;
                self.draw_marker(ui, marker, look, *index, baseline);
            }
            let start = self.layout.starts[*index];
            for row in &block.flow.rows {
                for frag in &block.flow.frags[row.frags.start as usize..row.frags.end as usize] {
                    let piece = &block.flow.pieces[frag.piece as usize];
                    let rect = at(frag_rect(row, frag, piece).offset(0.0, *top));
                    match &piece.kind {
                        PieceKind::Box(boxed) => self.draw_box(ui, boxed, rect, &theme),
                        // A table keeps its cells' places from where its block starts.
                        PieceKind::Table(table) => draw_table(ui, table, rect.origin(), &text[start..], &theme, &mut self.pictures, bounds),
                        PieceKind::Figure(figure) => figure::draw(ui, figure, rect, &theme, self.styler.metrics().mono, &mut self.math),
                        _ => continue,
                    }
                    let place = start + frag.bytes.start as usize;
                    if !selection.is_empty() && selection.contains(&place) && !matches!(&piece.kind, PieceKind::Box(b) if b.content == BoxContent::Spacer) {
                        ui.fill(rect, theme.selection.alpha(theme.selection.a * 0.45));
                    }
                }
            }
        }
        self.draw_language_labels(ui, &blocks, &theme);
        self.draw_changes(ui, canvas, visible, &theme);
        self.draw_composition(ui, canvas, &theme);
        // No caret before it was put somewhere: a file just opened is a page, and its first line may not even show.
        if focused && self.editable && self.placed {
            self.draw_caret(ui, &theme, &metrics);
        }
    }

    fn draw_matches(&self, ui: &mut Ui, canvas: &CodeCanvas, blocks: &[(usize, Rc<BlockLayout>, f32)], theme: &MdTheme) {
        let (Some(first), Some(last)) = (blocks.first(), blocks.last()) else { return };
        if canvas.matches.is_empty() {
            return;
        }
        let lines = self.layout.first_lines[first.0]..self.layout.first_lines[last.0 + 1];
        let origin = self.origin();
        for (index, found) in canvas.matches.iter().enumerate() {
            if found.side != Side::Right || !lines.contains(&found.line) {
                continue;
            }
            let start = self.offset_of(TextPosition::new(found.line, found.range.start));
            let end = self.offset_of(TextPosition::new(found.line, found.range.end));
            let color = if canvas.current_match == Some(index) { theme.search_current } else { theme.search_match };
            for rect in self.layout.range_rects(start..end) {
                ui.round(rect.offset(origin.x, origin.y).inset_xy(-1.0, 2.0), 3.0, color);
            }
        }
    }

    fn draw_marker(&self, ui: &mut Ui, marker: &Marker, look: &LineLook, block: usize, baseline: f32) {
        let (theme, metrics) = (self.styler.theme(), self.styler.metrics());
        let origin = self.origin();
        let right = origin.x + look.marker_x + metrics.list_indent - (metrics.base * 0.55).round();
        let body = ui.backend.metrics(metrics.body);
        match marker {
            Marker::Bullet(level) => {
                let size = (metrics.base * 0.36).round();
                let x_height = body.ascent * 0.52;
                let center = Point::new(right - size / 2.0, baseline - x_height / 2.0);
                let color = theme.text.alpha(0.72);
                match level % 3 {
                    0 => ui.painter.fill_ellipse(center, size / 2.0, size / 2.0, color),
                    1 => ui.painter.stroke_ellipse(center, size / 2.0 - 0.6, size / 2.0 - 0.6, 1.2, color),
                    _ => ui.fill(Rect::new(center.x - size / 2.0 + 0.4, center.y - size / 2.0 + 0.4, size - 0.8, size - 0.8), color),
                }
            }
            Marker::Number(text) => {
                let layout = ui.text_layout(text, TextStyle::new(metrics.body));
                let width = layout.size().w;
                ui.painter.text(layout.as_ref(), Point::new(right - width + 2.0, baseline - layout.baseline()), theme.secondary);
            }
            Marker::Task { checked } => {
                let Some(rect) = self.tick_box(block, ui.backend) else { return };
                let rect = rect.offset(origin.x, origin.y);
                let inner = rect.inset(0.75);
                if *checked {
                    ui.round(inner, 3.5, theme.accent);
                    let mut tick = VectorPath::new();
                    tick.move_to(rect.w * 0.26, rect.h * 0.52).line_to(rect.w * 0.43, rect.h * 0.69).line_to(rect.w * 0.75, rect.h * 0.33);
                    ui.painter.stroke_path(&tick, Placement { offset: rect.origin(), scale: 1.0 }, 1.7, Color::WHITE);
                } else {
                    ui.painter.stroke_round_rect(inner, 3.5, 1.3, theme.text.alpha(0.4));
                }
            }
        }
    }

    fn draw_box(&mut self, ui: &mut Ui, boxed: &MdBox, rect: Rect, theme: &MdTheme) {
        if !ui.is_visible(&rect) {
            return;
        }
        match &boxed.content {
            // A table, a formula and a diagram are laid out as pieces of their own.
            BoxContent::Spacer | BoxContent::Table(_) | BoxContent::Math { .. } | BoxContent::Diagram(_) => {}
            BoxContent::Image(path) => match self.pictures.picture(path, ui.backend) {
                Some((source, _)) => ui.painter.image(&source, rect),
                None => ui.round(rect, 5.0, theme.chip_background),
            },
            BoxContent::Badge { label, message, color } => {
                let mut measurer = Measurer { backend: ui.backend, cache: &mut self.measures };
                let label_width = styler::badge_width(label, &mut measurer).min(rect.w);
                let fill = Color::hex(*color);
                ui.round(rect, 4.0, if label.is_empty() { fill } else { Color::hex(0x555555) });
                if !label.is_empty() && rect.w > label_width {
                    let rest = Rect::new(rect.x + label_width, rect.y, rect.w - label_width, rect.h);
                    ui.round(rest, 4.0, fill);
                    ui.fill(rest.with_w(rest.w.min(4.0)), fill);
                }
                // Light badges (white, yellow) take dark text.
                let luminance = 0.299 * ((color >> 16) & 0xFF) as f32 + 0.587 * ((color >> 8) & 0xFF) as f32 + 0.114 * (color & 0xFF) as f32;
                let on_fill = if luminance > 170.0 { Color::hex(0x333333) } else { Color::WHITE };
                let write = |ui: &mut Ui, text: &str, x: f32, color: Color| {
                    if text.is_empty() {
                        return;
                    }
                    let layout = ui.text_layout(text, TextStyle::new(styler::BADGE_FONT));
                    let y = rect.y + ((rect.h - layout.size().h) / 2.0).round();
                    ui.painter.text(layout.as_ref(), Point::new(x + styler::BADGE_PADDING, y), color);
                };
                write(ui, label, rect.x, Color::WHITE);
                write(ui, message, rect.x + label_width, on_fill);
            }
            BoxContent::Placeholder(name) => {
                ui.round(rect, 5.0, theme.chip_background);
                let icon = Rect::new(rect.x + 7.0, rect.y + (rect.h - 14.0) / 2.0, 14.0, 14.0);
                ui.icon(Icon::Image, icon, theme.secondary);
                let room = Rect::new(icon.right() + 5.0, rect.y, (rect.right() - icon.right() - 11.0).max(0.0), rect.h);
                ui.label(room, name, styler::PLACEHOLDER_FONT, theme.secondary);
            }
        }
    }

    /// The name of a block's language, in its top right corner, while the block is not being edited.
    fn draw_language_labels(&self, ui: &mut Ui, blocks: &[(usize, Rc<BlockLayout>, f32)], theme: &MdTheme) {
        let doc = self.styler.doc();
        let origin = self.origin();
        for (index, block, _) in blocks {
            let line = self.layout.first_lines[*index];
            let look = block.look();
            let (Some(LineKind::FenceOpen(code)), Some(Panel::Code(_)), true) = (doc.lines.get(line).map(|l| &l.kind), look.panel, look.collapsed) else {
                continue;
            };
            let Some(info) = doc.code_blocks.get(*code).filter(|b| b.flavor == Flavor::Fenced && !b.language.is_empty()) else { continue };
            let Some(panel) = self.panel_rect(line) else { continue };
            let layout = ui.text_layout(&info.language, TextStyle::new(Font::ui(10.5).weight(Weight::Medium)));
            let x = panel.right() - layout.size().w - 10.0;
            // Not over a first line that reaches this far.
            let reaches = info.lines.contains(&(line + 1))
                && self.layout.blocks.get(index + 1).and_then(|b| b.flow.rows.first()).is_some_and(|row| row.x + row.width > x - 12.0);
            if !reaches {
                ui.painter.text(layout.as_ref(), Point::new(origin.x + x, origin.y + panel.y + 6.0), theme.tertiary);
            }
        }
    }

    /// The bars left of the lines that differ from the version the file is compared with, as the code view has
    /// them (they move with what is typed until the diff is worked out again).
    fn draw_changes(&self, ui: &mut Ui, canvas: &CodeCanvas, visible: Range<usize>, theme: &MdTheme) {
        let Some(doc) = canvas.document().filter(|d| !d.is_plain_file) else { return };
        if visible.is_empty() {
            return;
        }
        let lines = self.with_whole_tables(self.layout.first_lines[visible.start]..self.layout.first_lines[visible.end]);
        let origin = self.origin();
        let x = origin.x - 14.0;
        let count = self.layout.line_count();
        for hunk in doc.hunks() {
            let changed = hunk.right_start..hunk.right_start + hunk.right_count;
            if changed.is_empty() {
                let line = changed.start;
                if !(lines.contains(&line) || line > 0 && lines.contains(&(line - 1))) {
                    continue;
                }
                // Lines were taken out here: a mark between the two that stand.
                let y = if line < count { self.mark_rect(line).y } else { self.layout.height() };
                let mut mark = VectorPath::new();
                mark.move_to(0.0, -4.0).line_to(6.0, 0.0).line_to(0.0, 4.0).close();
                ui.painter.fill_path(&mark, Placement { offset: Point::new(x, origin.y + y), scale: 1.0 }, theme.deleted);
                continue;
            }
            if changed.start >= lines.end || changed.end <= lines.start || changed.start >= count {
                continue;
            }
            let top = self.mark_rect(changed.start);
            let bottom = self.mark_rect((changed.end - 1).min(count - 1));
            let color = if hunk.kind() == HunkKind::Added { theme.added } else { theme.modified };
            ui.round(Rect::new(x, origin.y + top.y + 1.0, 3.0, (bottom.bottom() - top.y - 2.0).max(4.0)), 1.5, color);
        }
    }

    /// Where a line shows, for the marks of what changed: a line of a table drawn as one is its row there (the
    /// delimiter line, `| --- |`, the header's), since the table's own lines take no room.
    fn mark_rect(&self, line: usize) -> Rect {
        if let Some(table) = self.styler.doc().tables.iter().find(|t| t.lines.contains(&line)) {
            if let Some(rect) = self.layout.table_row_rect(table.lines.start, line.saturating_sub(table.lines.start + 1)) {
                return rect;
            }
        }
        // A line of a formula or a diagram drawn in place of its block is the figure (#42).
        if let Some((_, lines)) = self.drawn_lines(line) {
            return self.layout.line_rect(lines.start);
        }
        self.layout.line_rect(line)
    }

    /// The lines with every table any of them is in: the rows of a table drawn as one all stand in its header
    /// line's block, so the blocks that show may hold only that line.
    fn with_whole_tables(&self, lines: Range<usize>) -> Range<usize> {
        let (mut start, mut end) = (lines.start, lines.end);
        let doc = self.styler.doc();
        // A formula's or a diagram's lines stand in its first line's block too (#42).
        for lines in doc.tables.iter().map(|t| &t.lines).chain(doc.code_blocks.iter().map(|b| &b.lines)) {
            if lines.start < end && lines.end > start {
                start = start.min(lines.start);
                end = end.max(lines.end);
            }
        }
        start..end
    }

    /// What an input method is still composing is underlined in place.
    fn draw_composition(&self, ui: &mut Ui, canvas: &CodeCanvas, theme: &MdTheme) {
        let Some((row, range)) = canvas.editor.as_ref().and_then(|e| e.marked().cloned()) else { return };
        let start = self.offset_of(TextPosition::new(row, range.start));
        let end = self.offset_of(TextPosition::new(row, range.end));
        let origin = self.origin();
        for rect in self.layout.range_rects(start..end) {
            ui.fill(Rect::new(origin.x + rect.x, origin.y + rect.bottom() - 3.0, rect.w, 1.0), theme.text);
        }
    }

    /// The caret, as tall as the text it stands in: a line here has room above and below it, or a picture in it.
    fn draw_caret(&mut self, ui: &mut Ui, theme: &MdTheme, metrics: &MdMetrics) {
        let place = self.layout.caret(self.head);
        let font = self.layout.font_at(self.head).unwrap_or_else(|| {
            let doc = self.styler.doc();
            match doc.lines.get(doc.line_index(self.head)).map(|l| &l.kind) {
                Some(LineKind::Heading { level, .. }) => metrics.heading_font(*level),
                Some(LineKind::Code(_) | LineKind::FenceOpen(_) | LineKind::FenceClose(_)) => metrics.mono,
                _ => metrics.body,
            }
        });
        let measured = ui.backend.metrics(font);
        let (ascent, descent) = (measured.ascent.ceil() + 2.0, measured.descent.ceil() + 2.0);
        let top = (place.top + place.baseline - ascent).max(place.top);
        let bottom = (place.top + place.baseline + descent).min(place.top + place.height).max(top + 4.0);
        let origin = self.origin();
        let rect = Rect::new((origin.x + place.x - 1.0).round(), origin.y + top, 2.0, bottom - top);
        let elapsed = self.blink_from.elapsed().as_millis() as u64;
        let on = elapsed < 550 || ((elapsed - 550) / 530) % 2 == 1;
        if on && self.anchor == self.head {
            ui.fill(rect, theme.text);
        }
        let wait = if elapsed < 550 { 550 - elapsed } else { 530 - (elapsed - 550) % 530 };
        ui.repaint_after(Duration::from_millis(wait.max(1)));
        // Where the input method puts its windows.
        if self.bounds.intersects(&rect) {
            ui.st.ime_area = Some(rect);
        }
    }
}

/// The rounded backgrounds behind code in a line, and the marker pen's behind text HTML marks.
fn draw_backgrounds(ui: &mut Ui, flow: &Flow, origin: Point, theme: &MdTheme, bounds: Rect) {
    for row in &flow.rows {
        let y = origin.y + row.top;
        if y + row.height < bounds.y || y > bounds.bottom() {
            continue;
        }
        let frags = &flow.frags[row.frags.start as usize..row.frags.end as usize];
        let mut index = 0;
        while index < frags.len() {
            let piece = &flow.pieces[frags[index].piece as usize];
            if piece.marked && piece.is_text() {
                let m = ui.backend.metrics(piece.font);
                let band = Rect::new(origin.x + frags[index].x, y + row.baseline - m.ascent - 1.0, frags[index].w, m.ascent + m.descent + 2.0);
                ui.fill(band, theme.mark);
            }
            if !piece.chip {
                index += 1;
                continue;
            }
            // One background for a run of code on a row, whatever faces its markers and its text are in.
            let mut end = index;
            while end + 1 < frags.len() && flow.pieces[frags[end + 1].piece as usize].chip {
                end += 1;
            }
            let (left, right) = (frags[index].x, frags[end].x + frags[end].w);
            if right - left > 0.5 {
                let m = ui.backend.metrics(piece.font);
                let top = y + row.baseline - m.ascent.ceil() - 2.0;
                let height = m.ascent.ceil() + m.descent.ceil() + 4.0;
                ui.round(Rect::new(origin.x + left - CHIP_PADDING, top, right - left + CHIP_PADDING * 2.0, height), 4.0, theme.chip_background);
            }
            index = end + 1;
        }
    }
}

/// The text of a flow, `base` being where its bytes are counted from in `text`.
fn draw_text(ui: &mut Ui, flow: &Flow, text: &str, base: usize, origin: Point, theme: &MdTheme, bounds: Rect) {
    for row in &flow.rows {
        let y = origin.y + row.top;
        if y + row.height < bounds.y || y > bounds.bottom() {
            continue;
        }
        for frag in &flow.frags[row.frags.start as usize..row.frags.end as usize] {
            let piece = &flow.pieces[frag.piece as usize];
            if !piece.is_text() || frag.bytes.is_empty() {
                continue;
            }
            let layout = ui.layout(frag_request(piece, frag, text, base));
            let baseline = y + row.baseline - piece.rise;
            let x = origin.x + frag.x;
            ui.painter.text(layout.as_ref(), Point::new(x, baseline - layout.baseline()), theme.text);
            if piece.strike {
                let middle = (baseline - piece.font.size * 0.28).round();
                ui.fill(Rect::new(x, middle, frag.w, 1.0), theme.secondary);
            }
            if piece.underline {
                let color = piece.color_at(frag.bytes.start - piece.source.start);
                ui.fill(Rect::new(x, (baseline + 2.0).round(), frag.w, 1.0), color);
            }
        }
    }
}

/// Draws a table with its top left corner at `origin`.
fn draw_table(ui: &mut Ui, table: &TableLayout, origin: Point, text: &str, theme: &MdTheme, pictures: &mut PictureStore, bounds: Rect) {
    let frame = Rect::new(origin.x, origin.y, table.size.w, table.size.h);
    if frame.bottom() < bounds.y || frame.y > bounds.bottom() || table.size.w < 1.0 {
        return;
    }
    const RADIUS: f32 = 6.0;
    let mut y = origin.y;
    for (index, height) in table.rows.iter().enumerate() {
        let rect = Rect::new(origin.x, y, table.size.w, *height);
        if *height > 0.0 {
            let color = if index == 0 && !table.empty_header {
                Some(theme.table_header)
            } else if index % 2 == 0 {
                Some(theme.table_stripe)
            } else {
                None
            };
            if let Some(color) = color {
                let first = y <= origin.y + 0.5;
                let last = rect.bottom() >= frame.bottom() - 0.5;
                fill_rounded(ui, rect, if first { RADIUS } else { 0.0 }, if last { RADIUS } else { 0.0 }, color);
            }
        }
        y += height;
    }
    let mut y = origin.y;
    for height in table.rows.iter().take(table.rows.len().saturating_sub(1)) {
        if *height > 0.0 {
            y += height;
            ui.fill(Rect::new(origin.x, y - 0.5, table.size.w, 1.0), theme.hairline);
        }
    }
    let mut x = origin.x;
    for width in table.columns.iter().take(table.columns.len().saturating_sub(1)) {
        x += width;
        ui.fill(Rect::new(x - 0.5, origin.y, 1.0, table.size.h), theme.hairline);
    }
    ui.painter.stroke_round_rect(frame.inset(0.5), RADIUS, 1.0, theme.border);

    // The cell being edited.
    if let Some((row, column)) = table.open {
        let cell = table.cell_rect(row, column).offset(origin.x, origin.y);
        if cell.h > 0.0 {
            ui.painter.stroke_round_rect(cell.inset(1.0), 3.0, 2.0, theme.accent);
        }
    }

    let mut y = origin.y;
    for (index, row) in table.cells.iter().enumerate() {
        let height = table.rows[index];
        let mut x = origin.x;
        for (column, cell) in row.iter().enumerate() {
            let width = table.columns[column];
            if height > 0.0 {
                let inner = Rect::new(x + TableLayout::PADDING_X, y + TableLayout::PADDING_Y, width - TableLayout::PADDING_X * 2.0, height - TableLayout::PADDING_Y * 2.0);
                match &cell.picture {
                    Some((path, size)) => {
                        let fitted = TableLayout::fitted(*size, inner.w);
                        let place = Rect::new(inner.x + ((inner.w - fitted.w) / 2.0).round(), inner.y, fitted.w, fitted.h);
                        if let Some((source, _)) = pictures.picture(path, ui.backend) {
                            ui.painter.image(&source, place);
                        }
                    }
                    None => {
                        let cell_origin = Point::new(inner.x, inner.y);
                        draw_backgrounds(ui, &cell.flow, cell_origin, theme, bounds);
                        draw_text(ui, &cell.flow, text, cell.base, cell_origin, theme, bounds);
                    }
                }
            }
            x += width;
        }
        y += height;
    }
}

/// A rectangle with its top corners, its bottom corners, both or neither rounded.
fn fill_rounded(ui: &mut Ui, rect: Rect, top: f32, bottom: f32, color: Color) {
    if top <= 0.0 && bottom <= 0.0 {
        ui.fill(rect, color);
        return;
    }
    // A quarter circle as one curve.
    const K: f32 = 0.5523;
    let (w, h) = (rect.w, rect.h);
    let (t, b) = (top.min(h / 2.0).min(w / 2.0), bottom.min(h / 2.0).min(w / 2.0));
    let mut path = VectorPath::new();
    path.move_to(t, 0.0).line_to(w - t, 0.0);
    if t > 0.0 {
        path.cubic_to(Point::new(w - t + t * K, 0.0), Point::new(w, t - t * K), Point::new(w, t));
    }
    path.line_to(w, h - b);
    if b > 0.0 {
        path.cubic_to(Point::new(w, h - b + b * K), Point::new(w - b + b * K, h), Point::new(w - b, h));
    }
    path.line_to(b, h);
    if b > 0.0 {
        path.cubic_to(Point::new(b - b * K, h), Point::new(0.0, h - b + b * K), Point::new(0.0, h - b));
    }
    path.line_to(0.0, t);
    if t > 0.0 {
        path.cubic_to(Point::new(0.0, t - t * K), Point::new(t - t * K, 0.0), Point::new(t, 0.0));
    }
    path.close();
    ui.painter.fill_path(&path, Placement { offset: rect.origin(), scale: 1.0 }, color);
}

/// The size of a badge's text, for whoever lays one out outside the styler.
pub fn badge_size(label: &str, message: &str, measure: &mut dyn Measure) -> Size {
    Size::new(styler::badge_width(label, measure) + styler::badge_width(message, measure), styler::BADGE_HEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Mode;
    use crate::core::diff::{DiffDocument, EditInfo, Hunk, TextBuffer};
    use crate::core::editor_session::EditorSession;
    use crate::markdown::layout::tests::FakeBackend;
    use crate::paint::{ImageSource, Painter, TextLayout};
    use crate::ui::UiState;

    #[test]
    fn a_double_click_takes_a_word_or_one_character() {
        assert_eq!(word_range("one two_3 four", 5), 4..9);
        assert_eq!(word_range("one two", 3), 3..4);
        assert_eq!(word_range("a, b", 1), 1..2);
        assert_eq!(word_range("中文也行", 3), 3..6);
        assert_eq!(word_range("naïve café", 2), 0..6);
        assert_eq!(word_range("end", 3), 0..3);
        assert_eq!(word_range("", 0), 0..0);
    }

    struct NoPainter;

    impl Painter for NoPainter {
        fn scale(&self) -> f32 {
            1.0
        }
        fn fill_rect(&mut self, _: Rect, _: Color) {}
        fn fill_round_rect(&mut self, _: Rect, _: f32, _: Color) {}
        fn stroke_rect(&mut self, _: Rect, _: f32, _: Color) {}
        fn stroke_round_rect(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
        fn line(&mut self, _: Point, _: Point, _: f32, _: Color) {}
        fn dashed_line(&mut self, _: Point, _: Point, _: f32, _: f32, _: Color) {}
        fn fill_path(&mut self, _: &VectorPath, _: Placement, _: Color) {}
        fn stroke_path(&mut self, _: &VectorPath, _: Placement, _: f32, _: Color) {}
        fn fill_ellipse(&mut self, _: Point, _: f32, _: f32, _: Color) {}
        fn stroke_ellipse(&mut self, _: Point, _: f32, _: f32, _: f32, _: Color) {}
        fn text(&mut self, _: &dyn TextLayout, _: Point, _: Color) {}
        fn image(&mut self, _: &ImageSource, _: Rect) {}
        fn shadow(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
        fn push_clip(&mut self, _: Rect) {}
        fn pop_clip(&mut self) {}
    }

    /// The clipboard: text, and a picture or files as other programs put them.
    #[derive(Default)]
    struct Clip(Option<String>, Option<Vec<u8>>, Vec<PathBuf>);

    impl Clipboard for Clip {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
        fn image(&mut self) -> Option<Vec<u8>> {
            self.1.clone()
        }
        fn files(&mut self) -> Vec<PathBuf> {
            self.2.clone()
        }
    }

    /// The text and the selection that `marked` stands for: `|` is the caret, two of them the ends of what is
    /// selected.
    fn unmarked(marked: &str) -> (String, Range<usize>) {
        let bars: Vec<usize> = marked.match_indices('|').map(|(at, _)| at).collect();
        let selection = match bars[..] {
            [] => 0..0,
            [caret] => caret..caret,
            [start, end] => start..end - 1,
            _ => panic!("one `|` for the caret or two around the selection: {marked:?}"),
        };
        (marked.replace('|', ""), selection)
    }

    /// The rendered view of a file, in a window 640 by 400, with the keyboard.
    struct Harness {
        view: MarkdownView,
        canvas: CodeCanvas,
        st: UiState,
        theme: Theme,
        clip: Clip,
        told: Vec<MdAction>,
    }

    const SIZE: Size = Size { w: 640.0, h: 400.0 };

    impl Harness {
        fn id() -> Id {
            Id::new("markdown")
        }

        /// A file holding `marked` without its `|`s, with the caret or the selection where they are.
        fn editing(marked: &str) -> Harness {
            Harness::new(marked, true, Vec::new())
        }

        fn new(marked: &str, editable: bool, hunks: Vec<Hunk>) -> Harness {
            let (text, selection) = unmarked(marked);
            Harness::with(&text, selection, editable, hunks)
        }

        /// A file holding `text` as it is (`|`s included), the caret at its start.
        fn verbatim(text: &str) -> Harness {
            Harness::with(text, 0..0, false, Vec::new())
        }

        fn with(text: &str, selection: Range<usize>, editable: bool, hunks: Vec<Hunk>) -> Harness {
            let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
            let mut doc = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(lines), hunks, crate::core::syntax::detect("a.md"));
            doc.is_plain_file = true;
            doc.editing = Some(EditInfo { fingerprint: Some([0; 32]), ..Default::default() });
            let mut canvas = CodeCanvas::new();
            canvas.set_document(Some(doc), Mode::Single, false);
            if editable {
                canvas.editor = EditorSession::new(canvas.document().unwrap(), PathBuf::from("/nowhere"), "a.md".into(), false);
                assert!(canvas.editor.is_some());
                canvas.set_selection(TextPosition::new(0, 0), TextPosition::new(0, 0));
            }
            let theme = Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
            let view = MarkdownView::new(&theme);
            let mut harness = Harness { view, canvas, st: UiState::default(), theme, clip: Clip::default(), told: Vec::new() };
            harness.frame(None);
            harness.select(selection);
            harness
        }

        fn frame(&mut self, event: Option<Event>) {
            if let Some(event) = &event {
                self.st.observe(event);
            }
            let mut painter = NoPainter;
            let mut ui = Ui::begin(&mut self.st, &mut painter, &FakeBackend, &self.theme, event, SIZE);
            ui.focus(Harness::id());
            let told = self.view.show(&mut ui, Harness::id(), Rect::new(0.0, 0.0, SIZE.w, SIZE.h), &mut self.canvas, &mut self.clip);
            ui.finish();
            self.told.extend(told);
        }

        fn select(&mut self, selection: Range<usize>) {
            self.view.anchor = selection.start;
            self.view.head = selection.end;
            self.view.selection_moved(&mut self.canvas);
            self.frame(None);
        }

        fn key(&mut self, key: Key, mods: Modifiers) -> &mut Harness {
            self.frame(Some(Event::Key { key, mods, repeat: false }));
            self
        }

        fn press(&mut self, key: Key) -> &mut Harness {
            self.key(key, Modifiers::NONE)
        }

        fn typing(&mut self, text: &str) -> &mut Harness {
            for c in text.chars() {
                self.frame(Some(Event::Text(c.to_string())));
            }
            self
        }

        fn right_click(&mut self, at: Point) -> &mut Harness {
            self.frame(Some(Event::MouseMove(at)));
            self.frame(Some(Event::MouseDown { pos: at, button: crate::input::MouseButton::Right, clicks: 1, mods: Modifiers::NONE }));
            self.frame(Some(Event::MouseUp { pos: at, button: crate::input::MouseButton::Right, mods: Modifiers::NONE }));
            self
        }

        fn click(&mut self, at: Point, clicks: u8) -> &mut Harness {
            self.frame(Some(Event::MouseMove(at)));
            for count in 1..=clicks {
                self.frame(Some(Event::MouseDown { pos: at, button: crate::input::MouseButton::Left, clicks: count, mods: Modifiers::NONE }));
                self.frame(Some(Event::MouseUp { pos: at, button: crate::input::MouseButton::Left, mods: Modifiers::NONE }));
            }
            self
        }

        /// A file with a table, the caret where `^` is (a table has pipes of its own).
        fn hat(marked: &str) -> Harness {
            let at = marked.find('^').expect("a `^` for the caret");
            Harness::with(&marked.replacen('^', "", 1), at..at, true, Vec::new())
        }

        /// The file's text with `^` at the ends of the selection.
        fn hat_state(&self) -> String {
            let mut text = self.file();
            let selection = self.view.selection();
            text.insert(selection.end, '^');
            if !selection.is_empty() {
                text.insert(selection.start, '^');
            }
            text
        }

        /// The text the canvas holds: what would be written to the file.
        fn file(&self) -> String {
            self.canvas.document().map(|d| d.right.lines().join("\n")).unwrap_or_default()
        }

        /// The file's text with the view's selection marked in it.
        fn state(&self) -> String {
            let mut text = self.file();
            assert_eq!(text, self.view.text(), "the view shows what the canvas holds");
            let selection = self.view.selection();
            text.insert(selection.end, '|');
            if !selection.is_empty() {
                text.insert(selection.start, '|');
            }
            text
        }

        /// How many bytes of the first block take no room: its markers, while they are not shown.
        fn hidden(&self) -> usize {
            let block = &self.view.layout.blocks[0];
            let shown: usize = block.flow.frags.iter().map(|f| f.bytes.len()).sum();
            block.len() as usize - shown
        }

        /// The middle of the box of the task on `line`, in the window.
        fn tick(&self, line: usize) -> Point {
            let block = self.view.layout.block_of_line(line);
            let tick = self.view.tick_box(block, &FakeBackend).expect("a task has a box");
            let origin = self.view.origin();
            Point::new(origin.x + tick.center().x, origin.y + tick.center().y)
        }

        /// Where a place of the text is drawn, in the window.
        fn place(&self, offset: usize) -> Point {
            let caret = self.view.layout.caret(offset);
            let origin = self.view.origin();
            Point::new(origin.x + caret.x, origin.y + caret.top + caret.height / 2.0)
        }
    }

    /// The first lines of the blocks a formula or a diagram is drawn in.
    fn figure_lines(h: &Harness) -> Vec<usize> {
        let layout = &h.view.layout;
        (0..layout.blocks.len())
            .filter(|b| layout.blocks[*b].flow.pieces.iter().any(|piece| matches!(piece.kind, PieceKind::Figure(_))))
            .map(|b| layout.first_lines[b])
            .collect()
    }

    #[test]
    fn a_formula_or_a_diagram_is_drawn_until_the_caret_goes_into_its_source() {
        let text = "Top $x^2$\n\n$$\nx^2\n$$\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nEnd";
        let mut h = Harness::with(text, 0..0, true, Vec::new());
        assert_eq!(figure_lines(&h), [0, 2, 6], "a formula in a line, one on its own, a diagram");
        // Down from above: the start of the formula's source, which shows, the formula drawn under it as it is typed.
        h.press(Key::Down).press(Key::Down);
        assert!(h.state().starts_with("Top $x^2$\n\n$$\n|x^2\n$$"), "{}", h.state());
        assert_eq!(figure_lines(&h), [0, 6]);
        let close = h.view.layout.block_of_line(4);
        assert!(h.view.layout.blocks[close].preview.is_some(), "the formula under its source");
        h.typing("y+");
        assert!(h.state().starts_with("Top $x^2$\n\n$$\ny+|x^2\n$$"), "{}", h.state());
        // Out of it, it is drawn again.
        h.press(Key::Down).press(Key::Down);
        assert_eq!(figure_lines(&h), [0, 2, 6]);
        // Up from below: the end of the diagram's source.
        let end = h.file().len();
        h.select(end..end);
        h.press(Key::Up).press(Key::Up);
        assert!(h.state().contains("  A --> B|\n```"), "{}", h.state());
        assert_eq!(figure_lines(&h), [0, 2]);
        // A click on a formula on its own: the end of its source, never its fence (what is typed would break it).
        h.select(0..0);
        let formula = h.place(h.file().find("$$").unwrap());
        h.click(Point::new(formula.x + 40.0, formula.y), 1);
        assert!(h.state().starts_with("Top $x^2$\n\n$$\ny+x^2|\n$$"), "{}", h.state());
        // A formula in a line shows as written while the caret is in it.
        h.select(5..5);
        assert_eq!(figure_lines(&h), [2, 6]);
    }

    #[test]
    fn a_formula_that_cannot_be_read_and_a_diagram_that_cannot_be_drawn_say_why() {
        let h = Harness::verbatim("A $\\frac{a}{b$ b\n\n```mermaid\nmindmap\n  root\n```");
        let kinds: Vec<String> = h.view.layout.blocks.iter().flat_map(|b| b.flow.pieces.iter()).filter_map(|piece| match &piece.kind {
            PieceKind::Figure(figure) => match &figure.kind {
                figure::FigureKind::Error { message, source, block } => Some(format!("{block} {source:?} {}", !message.is_empty())),
                _ => Some("drawn".into()),
            },
            _ => None,
        }).collect();
        assert_eq!(kinds, ["false \"$\\\\frac{a}{b$\" true", "true \"mindmap\\n  root\" true"]);
    }

    #[test]
    fn what_is_typed_goes_into_the_file_the_canvas_holds() {
        let mut h = Harness::editing("# Title\n\nSome| text.");
        h.typing("thing");
        assert_eq!(h.state(), "# Title\n\nSomething| text.");
        assert!(h.told.contains(&MdAction::Edited));
        // The code view's caret is where this one's is: what works from the caret works from either.
        assert_eq!(h.canvas.edit_selection().map(|s| s.head), Some(TextPosition::new(2, 9)));
        h.press(Key::Backspace).press(Key::Backspace);
        assert_eq!(h.state(), "# Title\n\nSomethi| text.");
        h.press(Key::Delete);
        assert_eq!(h.state(), "# Title\n\nSomethi|text.");
        // A selection is typed over.
        h.select(0..7);
        h.typing("x");
        assert_eq!(h.state(), "x|\n\nSomethitext.");
    }

    #[test]
    fn return_and_tab_know_markdown() {
        let mut h = Harness::editing("- one|");
        h.press(Key::Enter).typing("two");
        assert_eq!(h.state(), "- one\n- two|");
        h.press(Key::Tab);
        assert_eq!(h.state(), "- one\n  - two|");
        h.key(Key::Tab, Modifiers::SHIFT);
        assert_eq!(h.state(), "- one\n- two|");
        // Return in an empty item steps out of the list, and what is typed then is a paragraph of its own.
        h.press(Key::Enter).press(Key::Enter);
        assert_eq!(h.state(), "- one\n- two\n\n|");
        // Backspace at the start of an item's text takes the marker away.
        let mut h = Harness::editing("- |one");
        h.press(Key::Backspace);
        assert_eq!(h.state(), "|one");
        // In plain text Return is a line break, and Tab a tab.
        let mut h = Harness::editing("Pla|in");
        h.press(Key::Enter).press(Key::Tab);
        assert_eq!(h.state(), "Pla\n\t|in");
    }

    #[test]
    fn the_key_for_bold_begins_and_ends_it() {
        let mut h = Harness::editing("A |");
        h.key(Key::Char('b'), Modifiers::CTRL).typing("bold").key(Key::Char('b'), Modifiers::CTRL).typing(" word");
        assert_eq!(h.state(), "A **bold** word|");
        h.select(11..15);
        h.key(Key::Char('i'), Modifiers::CTRL);
        assert_eq!(h.state(), "A **bold** *|word|*");
        // A marker typed over a selection goes around it.
        h.typing("`");
        assert_eq!(h.state(), "A **bold** *`|word|`*");
    }

    #[test]
    fn the_caret_stays_out_of_the_markers_before_a_lines_text() {
        let mut h = Harness::editing("Above\n- |item\n> quoted");
        // Left from the start of the item's text: the end of the line above, not into `- `.
        h.press(Key::Left);
        assert_eq!(h.state(), "Above|\n- item\n> quoted");
        h.press(Key::Right);
        assert_eq!(h.state(), "Above\n- |item\n> quoted");
        h.press(Key::End).press(Key::Right);
        assert_eq!(h.state(), "Above\n- item\n> |quoted");
        h.press(Key::Home);
        assert_eq!(h.state(), "Above\n- item\n> |quoted");
        h.key(Key::Home, Modifiers::CTRL);
        assert_eq!(h.state(), "|Above\n- item\n> quoted");
        h.key(Key::End, Modifiers::CTRL_SHIFT);
        assert_eq!(h.state(), "|Above\n- item\n> quoted|");
        // Everything, and a copy of it as it is written.
        h.key(Key::Char('a'), Modifiers::CTRL).key(Key::Char('c'), Modifiers::CTRL);
        assert_eq!(h.clip.0.as_deref(), Some("Above\n- item\n> quoted"));
    }

    #[test]
    fn up_and_down_keep_their_column() {
        let mut h = Harness::editing("A long first line\n\nShort\n\nA long third line|");
        // An empty line is a row like any other.
        h.press(Key::Up);
        assert_eq!(h.state(), "A long first line\n\nShort\n|\nA long third line");
        h.press(Key::Up);
        assert_eq!(h.state(), "A long first line\n\nShort|\n\nA long third line");
        h.press(Key::Up).press(Key::Up);
        assert_eq!(h.state(), "A long first line|\n\nShort\n\nA long third line");
        h.press(Key::Down).press(Key::Down).press(Key::Down).press(Key::Down);
        assert_eq!(h.state(), "A long first line\n\nShort\n\nA long third line|");
    }

    #[test]
    fn undo_takes_back_what_was_typed_here_and_brings_the_caret_back() {
        let mut h = Harness::editing("One.| Two.");
        h.typing(" And a half.");
        assert_eq!(h.state(), "One. And a half.| Two.");
        h.key(Key::Char('z'), Modifiers::CTRL);
        assert_eq!(h.state(), "One.| Two.");
        h.key(Key::Char('z'), Modifiers::CTRL_SHIFT);
        assert_eq!(h.state(), "One. And a half.| Two.");
        // Cut and paste are one step each.
        h.select(0..4);
        h.key(Key::Char('x'), Modifiers::CTRL);
        assert_eq!(h.state(), "| And a half. Two.");
        assert_eq!(h.clip.0.as_deref(), Some("One."));
        h.press(Key::End).key(Key::Char('v'), Modifiers::CTRL);
        assert_eq!(h.state(), " And a half. Two.One.|");
        h.key(Key::Char('z'), Modifiers::CTRL).key(Key::Char('z'), Modifiers::CTRL);
        assert_eq!(h.file(), "One. And a half. Two.");
    }

    #[test]
    fn an_address_pasted_over_words_makes_them_a_link() {
        let mut h = Harness::editing("See |the guide| for more.");
        h.clip.0 = Some("https://example.com/guide\r\n".into());
        h.key(Key::Char('v'), Modifiers::CTRL);
        assert_eq!(h.file(), "See [the guide](https://example.com/guide) for more.");
        // With nothing selected, it is pasted as it is, its line breaks as the text has them.
        let mut h = Harness::editing("A|");
        h.clip.0 = Some("b\r\nc\rd".into());
        h.key(Key::Char('v'), Modifiers::CTRL);
        assert_eq!(h.state(), "Ab\nc\nd|");
    }

    #[test]
    fn a_change_made_elsewhere_keeps_the_caret_with_its_text() {
        let mut h = Harness::editing("First\n\nSecond |paragraph\n\nThird");
        // Typed in the code view, or by a program that wrote the file: a line goes in above.
        h.canvas.apply_command_edit(TextPosition::new(0, 5), TextPosition::new(0, 5), "\n\nNew", None);
        h.frame(None);
        assert_eq!(h.state(), "First\n\nNew\n\nSecond |paragraph\n\nThird");
        // And one below changes: the caret does not move.
        let last = TextPosition::new(6, 5);
        h.canvas.apply_command_edit(TextPosition::new(6, 0), last, "The end", None);
        h.frame(None);
        assert_eq!(h.state(), "First\n\nNew\n\nSecond |paragraph\n\nThe end");
    }

    #[test]
    fn a_file_that_cannot_be_edited_is_read() {
        let mut h = Harness::new("# Title\n\n- [ ] task\n\nSome text.", false, Vec::new());
        assert!(!h.view.is_editable());
        h.typing("x").press(Key::Enter).press(Key::Backspace).key(Key::Char('b'), Modifiers::CTRL);
        assert_eq!(h.file(), "# Title\n\n- [ ] task\n\nSome text.");
        // Nothing shows as written: there is no caret to show it for.
        assert_eq!(h.view.reveal.selection, None);
        // The box of a task is not ticked.
        let tick = h.tick(2);
        h.click(tick, 1);
        assert_eq!(h.file(), "# Title\n\n- [ ] task\n\nSome text.");
        // Escape leaves.
        h.press(Key::Escape);
        assert!(h.told.contains(&MdAction::Exit));
    }

    #[test]
    fn the_mouse_places_the_caret_selects_and_ticks() {
        let mut h = Harness::editing("Some words here.\n\n- [ ] task");
        let at = h.place(7);
        h.click(at, 1);
        assert_eq!(h.state(), "Some wo|rds here.\n\n- [ ] task");
        h.click(at, 2);
        assert_eq!(h.state(), "Some |words| here.\n\n- [ ] task");
        h.click(at, 3);
        assert_eq!(h.state(), "|Some words here.|\n\n- [ ] task");
        let tick = h.tick(2);
        h.click(tick, 1);
        assert_eq!(h.file(), "Some words here.\n\n- [x] task");
    }

    /// The same as the Mac test `testAScreenshotPastedOnThePageIsSavedAndShown`, and a picture dropped on the page.
    #[test]
    fn a_pasted_screenshot_and_a_dropped_picture_are_saved_beside_the_file_and_shown() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let mut h = Harness::editing("Before |");
        h.view.reset(Some(docs.clone()), Some(root.path().to_path_buf()));
        h.select(7..7);

        // Text beside a picture is pasted as text.
        h.clip = Clip(Some("words".into()), Some(b"png".to_vec()), Vec::new());
        h.key(Key::Char('v'), Modifiers::CTRL);
        assert_eq!(h.view.text(), "Before words");

        h.clip = Clip(None, Some(b"png".to_vec()), Vec::new());
        h.key(Key::Char('v'), Modifiers::CTRL);
        let text = h.view.text().to_string();
        let reference = text.split("](").nth(1).unwrap().trim_end_matches(')').to_string();
        assert!(text.starts_with("Before words![image-") && reference.starts_with("assets/image-"), "{text}");
        assert_eq!(std::fs::read(docs.join(&reference)).unwrap(), b"png");

        // Files that are not all pictures are left to the text on the clipboard.
        h.clip = Clip(Some("notes".into()), None, vec![root.path().join("notes.txt")]);
        h.key(Key::Char('v'), Modifiers::CTRL);
        assert!(h.view.text().ends_with(")notes"), "{}", h.view.text());

        // A picture of the repository dropped on the page is linked where it is, at the place it was dropped.
        let logo = root.path().join("logo.png");
        std::fs::write(&logo, b"logo").unwrap();
        let mut h = Harness::editing("# Title\n\nEnd");
        h.view.reset(Some(docs.clone()), Some(root.path().to_path_buf()));
        h.frame(None);
        let (end, origin) = (h.view.layout.caret(h.view.text().len()), h.view.origin());
        let at = Point::new(origin.x + end.x + 2.0, origin.y + end.top + end.height / 2.0);
        assert!(h.view.drop_pictures(&mut h.canvas, std::slice::from_ref(&logo), at));
        assert_eq!(h.view.text(), "# Title\n\nEnd![logo](../logo.png)");
        assert!(!h.view.drop_pictures(&mut h.canvas, &[root.path().join("notes.txt")], at));
    }

    /// Export as PDF: sheets break between blocks, never right after a heading, and hold the whole file.
    #[test]
    fn pages_break_between_blocks_and_keep_a_heading_with_what_follows() {
        let mut text = String::new();
        for i in 0..40 {
            if i % 7 == 3 {
                text.push_str(&format!("## Heading {i}\n\n"));
            }
            text.push_str(&format!("Paragraph {i}\n\n"));
        }
        let h = Harness::verbatim(&text);
        let layout = &h.view.layout;
        let height = 150.0;
        let parts = h.view.page_parts(height);
        assert!(parts.len() > 3, "{parts:?}");
        assert!(parts.iter().all(|p| p.end - p.start <= height + 0.01 && p.end > p.start), "{parts:?}");
        assert!(parts.windows(2).all(|w| w[1].start >= w[0].end - 0.01), "{parts:?}");
        assert_eq!(parts.last().map(|p| p.end), Some(layout.height()));
        let (_, doc) = h.view.document();
        for part in &parts[..parts.len() - 1] {
            let ends_after = (0..layout.blocks.len()).rev().find(|&b| layout.tops[b] + layout.blocks[b].height <= part.end + 0.01).unwrap();
            let last_text = (0..=ends_after).rev().find(|&b| !matches!(doc.lines[layout.first_lines[b]].kind, LineKind::Blank)).unwrap();
            assert!(!matches!(doc.lines[layout.first_lines[last_text]].kind, LineKind::Heading { .. }), "a sheet ends with a heading: {part:?}");
        }
    }

    /// #42: a table stays a table while it is typed in, the caret in its cells.
    #[test]
    fn a_tables_cells_are_typed_in_where_they_are() {
        let table = |rows: &str| format!("Before\n\n| Name | Count |\n|------|------:|\n{rows}\nAfter");
        let mut h = Harness::hat(&table("| ap^ple | 3 |\n| pear | 12 |\n"));
        let head = h.view.head;
        let (_, frame, layout) = h.view.layout.table_at(head).expect("drawn as a table");
        assert_eq!(layout.open, Some((1, 0)), "the cell the caret is in is the one being edited");
        let caret = h.view.layout.caret(head);
        let cell = layout.cell_rect(1, 0).offset(frame.x, frame.y);
        assert!(cell.contains(Point::new(caret.x, caret.top + caret.height / 2.0)), "the caret {caret:?} is in its cell {cell:?}");
        // What is typed goes into the cell, a pipe escaped so that it stays there.
        h.typing("y|z");
        assert_eq!(h.hat_state(), table("| apy\\|z^ple | 3 |\n| pear | 12 |\n"));
        assert!(h.view.layout.table_at(h.view.head).is_some(), "still a table");
        // Past a cell's end, the next cell's start; before its start, back again.
        h.press(Key::End);
        assert_eq!(h.hat_state(), table("| apy\\|zple^ | 3 |\n| pear | 12 |\n"));
        h.press(Key::Right);
        assert_eq!(h.hat_state(), table("| apy\\|zple | ^3 |\n| pear | 12 |\n"));
        h.press(Key::Left);
        assert_eq!(h.hat_state(), table("| apy\\|zple^ | 3 |\n| pear | 12 |\n"));
        // A cell's pipes are never taken away.
        h.press(Key::Right).press(Key::Backspace);
        assert_eq!(h.hat_state(), table("| apy\\|zple | ^3 |\n| pear | 12 |\n"));
        h.press(Key::End).press(Key::Delete);
        assert_eq!(h.hat_state(), table("| apy\\|zple | 3^ |\n| pear | 12 |\n"));
        // Down to the cell below, and out of the table past its last row.
        h.press(Key::Down);
        assert!(h.hat_state().contains("| pear | 12^ |"), "{}", h.hat_state());
        h.press(Key::Down);
        assert!(h.view.layout.table_at(h.view.head).is_none() && h.view.head > h.file().find("12").unwrap(), "{}", h.hat_state());
        // Past the blank line after it, onto the text below: what is typed on that blank line would be a row.
        assert!(h.hat_state().ends_with("| pear | 12 |\n\nAfter^"), "{}", h.hat_state());
        // Up from below comes back into the table's last row, by the blank line.
        h.press(Key::Up).press(Key::Up);
        assert!(h.view.layout.table_at(h.view.head).is_some(), "{}", h.hat_state());
    }

    #[test]
    fn tab_and_return_go_from_cell_to_cell_and_make_rows_past_the_last() {
        let table = |rows: &str| format!("| Name | Count |\n|------|------:|\n{rows}");
        let mut h = Harness::hat(&table("| apple^ | 3 |\n| pear | 12 |"));
        h.press(Key::Tab);
        assert_eq!(h.hat_state(), table("| apple | 3^ |\n| pear | 12 |"));
        h.press(Key::Tab);
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear^ | 12 |"));
        h.key(Key::Tab, Modifiers::SHIFT);
        assert_eq!(h.hat_state(), table("| apple | 3^ |\n| pear | 12 |"));
        h.press(Key::Enter);
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear | 12^ |"));
        // Past the last row: a new one, its cells as wide as the header's; typed into, the text gets its spaces.
        h.press(Key::Enter);
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear | 12 |\n|      |       ^|"));
        h.typing("7");
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear | 12 |\n|      | 7^      |"));
        h.key(Key::Tab, Modifiers::SHIFT).typing("kiwi");
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear | 12 |\n| kiwi^     | 7      |"));
        assert_eq!(h.view.styler.doc().tables[0].rows.len(), 4, "a table of four rows");
        // Ctrl+Return: a row below the caret's.
        h.press(Key::Up).key(Key::Enter, Modifiers::CTRL);
        assert_eq!(h.hat_state(), table("| apple | 3 |\n| pear | 12 |\n|      ^|       |\n| kiwi     | 7      |"));
    }

    #[test]
    fn a_selection_over_cells_clears_them_and_keeps_the_table() {
        let text = "| Name | Count |\n|------|------:|\n| apple | 3 |\n| pear | 12 |";
        let mut h = Harness::with(text, 0..0, true, Vec::new());
        let (from, to) = (text.find("pple").unwrap(), text.find("ear").unwrap());
        h.select(from..to);
        h.press(Key::Backspace);
        assert_eq!(h.hat_state(), "| Name | Count |\n|------|------:|\n| a^ |  |\n| ear | 12 |");
        assert_eq!(h.view.styler.doc().tables[0].rows.len(), 3);
        // Typing over cells puts what is typed into the first.
        let (from, to) = (h.file().find("a |").unwrap(), h.file().find("12").unwrap() + 1);
        h.select(from..to);
        h.typing("z");
        assert_eq!(h.hat_state(), "| Name | Count |\n|------|------:|\n| z^ |  |\n|  | 2 |");
    }

    #[test]
    fn a_click_in_a_cell_puts_the_caret_in_it_and_three_take_its_text() {
        let text = "Before\n\n| Name | Count |\n|------|------:|\n| apple pie | 3 |\n| pear | 12 |";
        let mut h = Harness::with(text, 0..0, true, Vec::new());
        let pie = text.find("pie").unwrap();
        let at = h.place(pie + 1);
        h.click(at, 1);
        let (_, _, _, cell) = h.view.cell_at(h.view.head).expect("in a cell");
        assert_eq!(&text[cell.clone()], "apple pie");
        assert!((pie..pie + 3).contains(&h.view.head), "{}", h.hat_state());
        h.click(at, 3);
        assert_eq!(h.view.selection(), cell);
    }

    #[test]
    fn the_menu_puts_in_and_takes_out_rows_and_columns_of_the_table_the_caret_is_in() {
        let mut h = Harness::hat("| Name | Count |\n|------|------:|\n| ap^ple | 3 |");
        let spot = h.view.table_spot().expect("in a table");
        assert_eq!((spot.row, spot.column, spot.columns, spot.alignment), (1, 0, 2, Alignment::None));
        assert!(h.view.change_table(&mut h.canvas, TableChange::ColumnRight));
        h.frame(None);
        assert_eq!(h.hat_state(), "| Name |  | Count |\n|------| --- |------:|\n| apple |  ^| 3 |");
        assert!(h.view.change_table(&mut h.canvas, TableChange::Align(Alignment::Center)));
        h.frame(None);
        assert_eq!(h.hat_state(), "| Name |  | Count |\n|------| :-: |------:|\n| apple |  ^| 3 |");
        assert!(h.view.change_table(&mut h.canvas, TableChange::DeleteColumn));
        h.frame(None);
        assert_eq!(h.hat_state(), "| Name | Count |\n|------|------:|\n| apple^ | 3 |");
        assert!(h.view.change_table(&mut h.canvas, TableChange::RowAbove));
        h.frame(None);
        assert_eq!(h.hat_state(), "| Name | Count |\n|------|------:|\n|      ^|       |\n| apple | 3 |");
        assert!(h.view.change_table(&mut h.canvas, TableChange::DeleteRow));
        h.frame(None);
        assert_eq!(h.hat_state(), "| Name^ | Count |\n|------|------:|\n| apple | 3 |");
    }

    #[test]
    fn a_right_click_asks_for_a_menu_and_keeps_a_selection_it_lands_on() {
        let mut h = Harness::editing("Some words and a [link](https://example.com) here.");
        h.select(5..10);
        let inside = h.place(7);
        h.right_click(inside);
        assert_eq!(h.state(), "Some |words| and a [link](https://example.com) here.");
        assert!(matches!(h.told.last(), Some(MdAction::ContextMenu { link: None, .. })));
        // The menu's Bold acts on the selection.
        h.view.format(&mut h.canvas, SpanKind::Strong, "**");
        h.frame(None);
        assert_eq!(h.state(), "Some **|words|** and a [link](https://example.com) here.");
        // Elsewhere the caret goes where the click was; on a link the menu is told where it leads.
        let on_link = h.place(23);
        h.right_click(on_link);
        assert_eq!(h.state(), "Some **words** and a [l|ink](https://example.com) here.");
        assert!(matches!(h.told.last(), Some(MdAction::ContextMenu { link: Some(link), .. }) if link == "https://example.com"));
    }

    #[test]
    fn markers_show_only_around_the_caret() {
        let mut h = Harness::editing("Some **bold** text.\n\nMore|");
        // The caret is elsewhere: the four `*` take no room.
        assert_eq!(h.hidden(), 4);
        h.select(9..9);
        assert_eq!(h.hidden(), 0);
        h.select(0..0);
        assert_eq!(h.hidden(), 4);
    }

    #[test]
    fn code_a_row_starts_with_keeps_its_background_in_the_column() {
        // Code long enough to go on for several rows. Where it starts, the mark before it (not shown) leaves
        // the room its background takes; a row it carries on in starts as far in.
        let code = vec!["word"; 60].join(" ");
        let h = Harness::editing(&format!("`{code}` and the end.\n\nPlain|"));
        let flow = &h.view.layout.blocks[h.view.layout.block_of_line(0)].flow;
        assert!(flow.rows.len() > 2);
        let text_start = |row: usize| {
            let frags = &flow.frags[flow.rows[row].frags.start as usize..flow.rows[row].frags.end as usize];
            frags.iter().find(|f| flow.pieces[f.piece as usize].chip).map(|f| f.x)
        };
        let plain = h.view.layout.blocks[h.view.layout.block_of_line(2)].flow.frags[0].x;
        assert_eq!(text_start(0), Some(plain + CHIP_PADDING));
        assert_eq!(text_start(1), Some(plain + CHIP_PADDING));
    }

    #[test]
    fn a_file_just_opened_reads_as_a_page_until_the_caret_is_put_somewhere() {
        let mut h = Harness::editing("**Bold** start.\n\n- [ ] task");
        // Another file is shown: the caret is at its start, in the bold words, and nobody put it there.
        h.view.reset(None, None);
        h.frame(None);
        assert_eq!(h.view.selection(), 0..0);
        assert_eq!(h.hidden(), 4);
        // A box ticked is not the caret put anywhere.
        let tick = h.tick(2);
        h.click(tick, 1);
        assert_eq!(h.file(), "**Bold** start.\n\n- [x] task");
        assert_eq!(h.hidden(), 4);
        // A key that moves it is, and so is a click.
        h.press(Key::Right);
        assert_eq!(h.hidden(), 0);
        h.view.reset(None, None);
        h.frame(None);
        assert_eq!(h.hidden(), 4);
        let at = h.place(4);
        h.click(at, 1);
        assert_eq!(h.hidden(), 0);
    }

    #[test]
    fn a_heading_picked_in_the_outline_lands_near_the_top() {
        let mut text = String::new();
        for i in 0..40 {
            text.push_str(&format!("## Section {i}\n\nSome words in section {i}.\n\n"));
        }
        let mut h = Harness::verbatim(&text);
        let line = 4 * 30;
        h.view.show_line_near_top(line);
        h.frame(None);
        let start = h.view.styler.doc().lines[line].text_start();
        assert_eq!(h.view.selection(), start..start);
        let top = TOP + h.view.layout.line_rect(line).y - h.view.scroll.offset;
        assert!(top > 0.0 && top <= SIZE.h * 0.1, "{top}");
    }

    #[test]
    fn a_changed_table_row_is_marked_beside_its_row() {
        let text = "Above.\n\n| Platform | Language |\n|---|---|\n| macOS | Swift |\n| Linux | Rust |\n| Windows | Rust |\n\nBelow.";
        let mut h = Harness::verbatim(text);
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        let table = h.view.layout.line_rect(2);
        let header = h.view.mark_rect(2);
        assert_eq!(h.view.mark_rect(3), header, "the delimiter is the header's");
        assert!(header.h > 0.0 && header.y >= table.y);
        let rows: Vec<Rect> = (4..7).map(|line| h.view.mark_rect(line)).collect();
        assert!(near(rows[0].y, header.bottom()));
        assert!(near(rows[1].y, rows[0].bottom()));
        assert!(near(rows[2].y, rows[1].bottom()));
        assert!(rows[2].bottom() <= table.bottom() + 0.01, "inside the table");
        assert!(rows.iter().all(|row| row.h > 0.0), "a row, not a dot under the table");
        // Anywhere else, a line's own.
        assert_eq!(h.view.mark_rect(0), h.view.layout.line_rect(0));
        assert_eq!(h.view.mark_rect(8), h.view.layout.line_rect(8));
        // Only the header's block may show: the marks look at the whole table.
        assert_eq!(h.view.with_whole_tables(2..3), 2..7);
        assert_eq!(h.view.with_whole_tables(0..1), 0..1);
        // Find is at a word in it: the table shows as written, and each line is marked where it is.
        h.canvas.matches = vec![crate::canvas::SearchMatch { side: Side::Right, line: 5, range: 2..7 }];
        h.canvas.current_match = Some(0);
        h.frame(None);
        assert_eq!(h.view.mark_rect(5), h.view.layout.line_rect(5));
        assert!(h.view.mark_rect(5).h > 0.0);
    }

    #[test]
    fn down_from_a_table_at_the_end_makes_room_for_a_paragraph() {
        let mut h = Harness::hat("| A |\n|---|\n| 1^ |");
        h.press(Key::Down);
        assert_eq!(h.hat_state(), "| A |\n|---|\n| 1 |\n\n^");
        h.typing("Text");
        assert_eq!(h.view.styler.doc().lines[4].kind, LineKind::Paragraph, "a paragraph, not a row");
        // A blank line there already: one more.
        let mut h = Harness::hat("| A |\n|---|\n| 1^ |\n");
        h.press(Key::Down);
        assert_eq!(h.hat_state(), "| A |\n|---|\n| 1 |\n\n^");
        // Up from the header at the start.
        let mut h = Harness::hat("| A^ |\n|---|\n| 1 |\n\nBelow");
        h.press(Key::Up);
        assert_eq!(h.hat_state(), "^\n\n| A |\n|---|\n| 1 |\n\nBelow");
        // Text past the table: the move goes there, nothing is added.
        let mut h = Harness::hat("| A |\n|---|\n| 1^ |\n\nBelow");
        h.press(Key::Down);
        assert_eq!(h.file(), "| A |\n|---|\n| 1 |\n\nBelow");
        assert!(h.view.head >= h.file().find("Below").unwrap(), "{}", h.hat_state());
    }

    #[test]
    fn left_and_right_out_of_a_table_go_past_its_blank_lines_or_make_room() {
        for (text, key, after) in [
            ("| A |\n|---|\n| 1^ |\n\n- Below", Key::Right, "| A |\n|---|\n| 1 |\n\n- ^Below"),
            ("| A |\n|---|\n| 1^ |", Key::Right, "| A |\n|---|\n| 1 |\n\n^"),
            ("| A |\n|---|\n| 1^ |\n", Key::Right, "| A |\n|---|\n| 1 |\n\n^"),
            ("Above\n\n\n| ^A |\n|---|\n| 1 |", Key::Left, "Above^\n\n\n| A |\n|---|\n| 1 |"),
            ("| ^A |\n|---|\n| 1 |", Key::Left, "^\n\n| A |\n|---|\n| 1 |"),
            // Within the table, from cell to cell as before.
            ("| A |\n|---|\n| 1 |\n| ^2 |", Key::Left, "| A |\n|---|\n| 1^ |\n| 2 |"),
            // Into the next table's cell, and into the source of a formula drawn past the table.
            ("| A |\n|---|\n| 1^ |\n\n| B |\n|---|\n| 2 |", Key::Right, "| A |\n|---|\n| 1 |\n\n| ^B |\n|---|\n| 2 |"),
            ("| A |\n|---|\n| 1 |\n\n| ^B |\n|---|\n| 2 |", Key::Left, "| A |\n|---|\n| 1^ |\n\n| B |\n|---|\n| 2 |"),
            ("| A |\n|---|\n| 1^ |\n\n$$\nx^2\n$$", Key::Right, "| A |\n|---|\n| 1 |\n\n$$\n^x^2\n$$"),
        ] {
            let mut h = Harness::hat(text);
            h.press(key);
            assert_eq!(h.hat_state(), after, "{text:?} {key:?}");
        }
    }

    #[test]
    fn a_changed_line_of_a_formula_or_a_diagram_is_marked_beside_it() {
        let h = Harness::verbatim("Above.\n\n$$\nx^2\n$$\n\nBelow.");
        let figure = h.view.layout.line_rect(2);
        assert!(figure.h > 20.0, "the formula's line: {figure:?}");
        for line in 2..5 {
            assert_eq!(h.view.mark_rect(line), figure, "line {line}");
        }
        assert_eq!(h.view.mark_rect(6), h.view.layout.line_rect(6));
        assert_eq!(h.view.with_whole_tables(2..3), 2..5);
    }

    #[test]
    fn the_match_find_is_at_opens_what_hides_it() {
        let text = "See [the guide](https://example.com/DiffCode) and DiffCode.";
        let mut h = Harness::new(text, false, Vec::new());
        let page = h.hidden();
        assert!(page > 0);
        // Find is at a word in the link's address: the link shows as written, so the match can be seen.
        let start = text.find("DiffCode").unwrap();
        h.canvas.matches = vec![crate::canvas::SearchMatch { side: Side::Right, line: 0, range: start..start + 8 }];
        h.canvas.current_match = Some(0);
        h.frame(None);
        assert_eq!(h.hidden(), 0);
        // At a word in plain text: nothing to open.
        let plain = text.rfind("DiffCode").unwrap();
        h.canvas.matches.push(crate::canvas::SearchMatch { side: Side::Right, line: 0, range: plain..plain + 8 });
        h.canvas.current_match = Some(1);
        h.frame(None);
        assert_eq!(h.hidden(), page);
        // Find closed.
        h.canvas.matches.clear();
        h.canvas.current_match = None;
        h.frame(None);
        assert_eq!(h.hidden(), page);
    }

    #[test]
    fn the_line_at_the_top_can_be_asked_for_and_gone_back_to() {
        let text: Vec<String> = (0..80).map(|i| format!("Paragraph {i}")).collect();
        let mut h = Harness::editing(&text.join("\n\n"));
        assert_eq!(h.view.top_line_position(), (0, 0.0));
        h.view.scroll_to_line(40, 0.5);
        h.frame(None);
        let (line, fraction) = h.view.top_line_position();
        assert_eq!(line, 40);
        assert!((fraction - 0.5).abs() < 0.1, "{fraction}");
        // Following another view is not scrolling of its own; the wheel is.
        assert!(!h.told.contains(&MdAction::Scrolled) && !h.told.contains(&MdAction::UserScrolled));
        h.frame(Some(Event::Wheel { pos: Point::new(100.0, 100.0), delta: Point::new(0.0, 60.0), mods: Modifiers::NONE }));
        assert!(h.told.contains(&MdAction::Scrolled) && h.told.contains(&MdAction::UserScrolled));
        // A line asked to be seen comes into view with the caret on it.
        h.told.clear();
        h.view.go_to(PagePlace::Line(150));
        h.frame(None);
        assert!(h.told.contains(&MdAction::Scrolled) && !h.told.contains(&MdAction::UserScrolled));
        assert_eq!(h.view.selection(), h.view.styler.doc().lines[150].range.start..h.view.styler.doc().lines[150].range.start);
        let place = h.place(h.view.selection().start);
        assert!(place.y > 0.0 && place.y < SIZE.h, "{place:?}");
    }
}
