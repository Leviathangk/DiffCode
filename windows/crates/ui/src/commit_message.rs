//! A commit's message as it reads (#129), in its card and in the Log's 信息 tab: some Markdown in it is drawn, read
//! by the parser the Markdown editor uses. Line breaks and indentation stay as written. Lists show their markers and
//! nest by indentation; ATX headings, **bold**, *italic*, `code` and links (as their text) show as such. Everything
//! else (quotes, code blocks, tables, pictures, HTML) shows exactly as written, and so do `snake_case_names` and lone
//! asterisks, as the parser follows CommonMark. Emoji shortcodes show as their emoji, but in code.
//!
//! Every place in what shows knows where it is in the message, so selected text is copied as written.
//!
//! This follows `Sources/Dif/UI/CommitMessage.swift` (the Mac version counts UTF-16 units, this counts bytes).

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::ops::Range;

use crate::core::markdown::{LineKind, MarkdownDocument, Prefix, SpanKind};
use crate::geom::{Color, Point, Rect};
use crate::input::{EditCommand, Event, Key};
use crate::markdown::layout::{flow_line, frag_request, Flow, MeasureCache, CHIP_PADDING};
use crate::markdown::model::{Attrs, Runs};
use crate::paint::{CursorIcon, Font, TextStyle, Weight};
use crate::ui::{Id, Ui};
use crate::widgets::{scroll_area, Scroll};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub link: bool,
}

/// A stretch of a line as it shows, and where it is in the message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Bytes of the line's text.
    pub shown: Range<usize>,
    /// What it shows, in the message.
    pub source: Range<usize>,
    /// With the markers that open and close what it is in (`**`, `` ` ``, `[`, `](url)`): copied with it when it is
    /// selected from its start or to its end.
    pub outer: Range<usize>,
    /// Shown as written, byte for byte; not an emoji standing for its shortcode.
    pub exact: bool,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageLine {
    /// The line in the message, without its line break.
    pub source: Range<usize>,
    /// How deep in lists it is: its text starts that many steps in.
    pub level: usize,
    /// What stands in the step before its text: a bullet, or the item's number as written.
    pub marker: Option<String>,
    /// The level of the ATX heading it is, or 0.
    pub heading: usize,
    pub text: String,
    pub pieces: Vec<Piece>,
}

impl MessageLine {
    /// Where a place in the line's text is in the message: as the start of what is selected (`end` false) or as its
    /// end. Selected to its end, what closes the line comes along (a heading's closing `#`s).
    pub fn source_at(&self, offset: usize, end: bool) -> usize {
        if offset == 0 {
            return if end { self.source.start } else { self.pieces.first().map_or(self.source.start, |p| p.outer.start) };
        }
        if offset >= self.text.len() {
            return self.source.end;
        }
        let found = if end {
            self.pieces.iter().find(|p| p.shown.start < offset && offset <= p.shown.end)
        } else {
            self.pieces.iter().find(|p| p.shown.start <= offset && offset < p.shown.end)
        };
        let Some(p) = found else { return if end { self.source.end } else { self.source.start } };
        if !end && offset == p.shown.start {
            p.outer.start
        } else if end && offset == p.shown.end {
            p.outer.end
        } else if p.exact {
            p.source.start + (offset - p.shown.start)
        } else if end {
            p.source.end
        } else {
            p.source.start
        }
    }
}

/// The text of `message` between two places in its lines (line, offset in its text), as written.
pub fn source_text(message: &str, lines: &[MessageLine], from: (usize, usize), to: (usize, usize)) -> String {
    let (from, to) = if from <= to { (from, to) } else { (to, from) };
    let (Some(first), Some(last)) = (lines.get(from.0), lines.get(to.0)) else { return String::new() };
    // A line selected from its start to its end or past it comes with what stands before its text: its list marker,
    // its indentation, a heading's `#`s.
    let whole = from.1 == 0 && (to.0 > from.0 || to.1 >= first.text.len());
    let start = if whole { first.source.start } else { first.source_at(from.1, false) };
    let end = last.source_at(to.1, true).min(message.len());
    if start >= end {
        return String::new();
    }
    message.get(start..end).unwrap_or_default().to_string()
}

/// The lines of `message` as they show.
pub fn render(message: &str) -> Vec<MessageLine> {
    let doc = MarkdownDocument::parse(message);
    let spans = &doc.spans;
    let mut out: Vec<MessageLine> = Vec::with_capacity(doc.lines.len());
    // Spans that started on an earlier line or this one and may reach into it: spans are in the order they start.
    let mut next = 0;
    let mut reaching: Vec<usize> = Vec::new();
    for line in &doc.lines {
        let range = line.range.clone();
        while next < spans.len() && spans[next].range.start < range.end.max(range.start + 1) {
            reaching.push(next);
            next += 1;
        }
        reaching.retain(|&i| spans[i].range.end > range.start);
        let code = matches!(line.kind, LineKind::Code(_) | LineKind::FenceOpen(_) | LineKind::FenceClose(_));
        let rendered = line.quote_depth == 0 && matches!(line.kind, LineKind::Paragraph | LineKind::Heading { .. });
        if !rendered {
            let whole = (!range.is_empty()).then(|| Stretch { source: range.clone(), outer: range.clone(), style: Style::default(), emoji: !code });
            out.push(line_of(range, 0, None, 0, message, whole.into_iter().collect()));
            continue;
        }
        let list_prefixes = line.prefixes.iter().filter(|p| !matches!(p, Prefix::Quote(_))).count();
        // A line that carries on the item above without its indentation is as deep as the line above.
        let level = if list_prefixes == 0 && line.list_depth > 0 { out.last().map_or(0, |l| l.level) } else { list_prefixes };
        let mut marker = None;
        let mut start = line.prefixes.last().map_or(range.start, |p| p.range().end);
        if let Some(Prefix::Item { marker: m, ordered, task, .. }) = line.prefixes.iter().rev().find(|p| matches!(p, Prefix::Item { .. })) {
            marker = Some(if *ordered { message[m.clone()].to_string() } else { bullet(level).to_string() });
            // A task's box shows as written.
            if let Some(task) = task {
                if matches!(line.prefixes.last(), Some(Prefix::Item { .. })) {
                    start = task.r#box.start;
                }
            }
        }
        let (mut end, mut heading) = (range.end, 0);
        if let LineKind::Heading { level: h, marker: m, closing } = &line.kind {
            // A heading underlined with `===` or `---` is not one of these: its line shows as running text.
            if !m.is_empty() {
                heading = *h;
                start = m.end.min(range.end);
                if !closing.is_empty() {
                    end = closing.start.max(start);
                }
            }
        }
        let content = start.min(end)..end;
        let pieces = styled_pieces(content, reaching.iter().map(|&i| &spans[i]));
        out.push(line_of(range, level, marker, heading, message, pieces));
    }
    out
}

fn bullet(level: usize) -> &'static str {
    match level {
        0 | 1 => "•",
        2 => "◦",
        _ => "▪",
    }
}

/// A stretch of the message to show, before its text is put together.
struct Stretch {
    source: Range<usize>,
    outer: Range<usize>,
    style: Style,
    /// Whether shortcodes in it show as emoji: not in code.
    emoji: bool,
}

fn line_of(source: Range<usize>, level: usize, marker: Option<String>, heading: usize, message: &str, stretches: Vec<Stretch>) -> MessageLine {
    let mut text = String::new();
    let mut pieces = Vec::new();
    for s in stretches {
        let codes = if s.emoji { crate::commit_emoji::shortcodes(&message[s.source.clone()]) } else { Vec::new() };
        // Plain text between the emoji, the emoji themselves.
        let mut parts: Vec<(Range<usize>, Option<&str>)> = Vec::new();
        let mut at = s.source.start;
        for (r, emoji) in codes {
            let r = s.source.start + r.start..s.source.start + r.end;
            if r.start > at {
                parts.push((at..r.start, None));
            }
            parts.push((r.clone(), Some(emoji)));
            at = r.end;
        }
        if at < s.source.end || parts.is_empty() {
            parts.push((at..s.source.end, None));
        }
        let count = parts.len();
        for (k, (r, emoji)) in parts.into_iter().enumerate() {
            let begin = text.len();
            text.push_str(emoji.unwrap_or(&message[r.clone()]));
            let outer = if k == 0 { s.outer.start } else { r.start }..if k + 1 == count { s.outer.end } else { r.end };
            pieces.push(Piece { shown: begin..text.len(), source: r, outer, exact: emoji.is_none(), style: s.style });
        }
    }
    MessageLine { source, level, marker, heading, text, pieces }
}

/// `content` with the markers of its bold, italic, code and links left out, each stretch in its style.
fn styled_pieces<'a>(content: Range<usize>, spans: impl Iterator<Item = &'a crate::core::markdown::Span>) -> Vec<Stretch> {
    if content.is_empty() {
        return Vec::new();
    }
    let spans: Vec<_> = spans.filter(|s| s.range.start < content.end && s.range.end > content.start).collect();
    // What shows as written whatever is inside it.
    let literal: Vec<Range<usize>> = spans
        .iter()
        .filter(|s| matches!(s.kind, SpanKind::Image | SpanKind::Html | SpanKind::Math | SpanKind::Autolink | SpanKind::Footnote))
        .map(|s| s.range.clone())
        .collect();
    let inside_literal = |r: &Range<usize>| literal.iter().any(|l| l.start <= r.start && r.end <= l.end);
    let clip = |r: &Range<usize>| r.start.max(content.start)..r.end.min(content.end);
    // Markers left out: (range, whether it opens what follows).
    let mut hidden: Vec<(Range<usize>, bool)> = Vec::new();
    let mut styled: Vec<(Range<usize>, Style)> = Vec::new();
    for span in &spans {
        let style = match span.kind {
            SpanKind::Strong => Style { bold: true, ..Style::default() },
            SpanKind::Emphasis => Style { italic: true, ..Style::default() },
            SpanKind::Code => Style { code: true, ..Style::default() },
            SpanKind::Link => Style { link: true, ..Style::default() },
            _ => continue,
        };
        if inside_literal(&span.range) {
            continue;
        }
        for (r, opens) in [(&span.open, true), (&span.close, false)] {
            let r = clip(r);
            if !r.is_empty() {
                hidden.push((r, opens));
            }
        }
        let r = clip(&span.content());
        if !r.is_empty() {
            styled.push((r, style));
        }
    }
    let mut cuts: Vec<usize> = vec![content.start, content.end];
    for (r, _) in &hidden {
        cuts.extend([r.start, r.end]);
    }
    for (r, _) in &styled {
        cuts.extend([r.start, r.end]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    let mut stretches: Vec<Stretch> = Vec::new();
    for pair in cuts.windows(2) {
        let r = pair[0]..pair[1];
        if r.is_empty() || hidden.iter().any(|(h, _)| h.start <= r.start && r.end <= h.end) {
            continue;
        }
        let mut style = Style::default();
        for (s, add) in &styled {
            if s.start <= r.start && r.end <= s.end {
                style.bold |= add.bold;
                style.italic |= add.italic;
                style.code |= add.code;
                style.link |= add.link;
            }
        }
        match stretches.last_mut() {
            Some(last) if last.source.end == r.start && last.style == style => {
                last.source.end = r.end;
                last.outer.end = r.end;
            }
            _ => stretches.push(Stretch { source: r.clone(), outer: r, style, emoji: !style.code }),
        }
    }
    // Each marker is copied with the text it opens or closes.
    for (h, opens) in &hidden {
        let after = stretches.iter().position(|s| s.source.start >= h.end);
        let before = stretches.iter().rposition(|s| s.source.end <= h.start);
        // An opening marker goes with what follows it, a closing one with what it closes; failing that, the other.
        match (*opens, after, before) {
            (true, Some(i), _) | (false, Some(i), None) => stretches[i].outer.start = stretches[i].outer.start.min(h.start),
            (_, _, Some(i)) => stretches[i].outer.end = stretches[i].outer.end.max(h.end),
            _ => {}
        }
    }
    stretches
}

// MARK: - Laying out and drawing

/// How a message is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The face of running text: a title's is heavier.
    pub font: Font,
    pub color: Color,
    pub link: Color,
    pub chip: Color,
}

impl Look {
    pub fn new(ui: &Ui, font: Font, color: Color) -> Look {
        let t = ui.theme;
        Look { font, color, link: t.accent, chip: t.text.with_alpha(if t.dark { 0.11 } else { 0.075 }) }
    }

    fn key(&self) -> u64 {
        let hasher = &mut std::collections::hash_map::DefaultHasher::new();
        self.font.hash(hasher);
        for c in [self.color, self.link, self.chip] {
            c.to_rgba8().hash(hasher);
        }
        hasher.finish()
    }
}

/// One line laid out: where it is, its marker, and its text in rows.
pub struct LaidLine {
    pub top: f32,
    pub height: f32,
    /// Where its text starts.
    pub x: f32,
    pub marker_x: f32,
    pub flow: Flow,
    pub font: Font,
}

/// A message laid out at a width.
pub struct Laid {
    pub lines: Vec<LaidLine>,
    pub height: f32,
}

/// A message read and laid out once, for as long as it and the width stay the same.
#[derive(Default)]
pub struct MessageCache {
    key: Option<u64>,
    pub message: String,
    pub lines: Vec<MessageLine>,
    laid: Option<(u64, Laid)>,
}

thread_local! {
    static MEASURES: RefCell<MeasureCache> = RefCell::new(MeasureCache::default());
}

impl MessageCache {
    /// Reads `message` unless it is the one read last.
    pub fn set(&mut self, message: &str) -> bool {
        let hasher = &mut std::collections::hash_map::DefaultHasher::new();
        message.hash(hasher);
        let key = hasher.finish();
        if self.key == Some(key) && self.message == message {
            return false;
        }
        self.key = Some(key);
        self.message = message.to_string();
        self.lines = render(message);
        self.laid = None;
        true
    }

    /// The first `most` lines, laid out `width` wide.
    pub fn laid(&mut self, ui: &Ui, width: f32, look: &Look, most: usize) -> (&Laid, &[MessageLine]) {
        let hasher = &mut std::collections::hash_map::DefaultHasher::new();
        (width.to_bits(), look.key(), most, ui.painter.scale().to_bits()).hash(hasher);
        let key = hasher.finish();
        let lines = &self.lines[..self.lines.len().min(most)];
        if self.laid.as_ref().is_none_or(|(k, _)| *k != key) {
            self.laid = Some((key, MEASURES.with(|m| lay_out(ui, lines, width, look, &mut m.borrow_mut()))));
        }
        (&self.laid.as_ref().expect("laid out above").1, lines)
    }
}

fn heading_font(base: Font, level: usize) -> Font {
    const FACTORS: [f32; 6] = [1.3, 1.17, 1.08, 1.0, 1.0, 1.0];
    let weight = if level <= 2 { Weight::Bold } else { Weight::Semibold };
    base.size((base.size * FACTORS[level.clamp(1, 6) - 1]).round()).weight(weight.max(base.weight))
}

fn line_height(ui: &Ui, font: Font) -> f32 {
    ui.backend.layout(&crate::paint::TextRequest { text: "Ag".into(), style: TextStyle::new(font), runs: Vec::new(), bold_ranges: Vec::new() }).size().h.ceil()
}

/// How far each level of a list stands in, and how far from its text a marker ends.
pub fn step(font: Font) -> f32 {
    (font.size * 1.75).round()
}

fn marker_gap(font: Font) -> f32 {
    (font.size * 0.4).round()
}

fn lay_out(ui: &Ui, lines: &[MessageLine], width: f32, look: &Look, measures: &mut MeasureCache) -> Laid {
    let step = step(look.font);
    let base_height = line_height(ui, look.font);
    let mut laid = Vec::with_capacity(lines.len());
    let mut top = 0.0;
    for line in lines {
        let font = if line.heading > 0 { heading_font(look.font, line.heading) } else { look.font };
        let height = if line.heading > 0 { line_height(ui, font) } else { base_height };
        let x = step * line.level as f32;
        let mut runs = Runs::new(0..line.text.len(), Attrs::plain(font, look.color));
        for piece in &line.pieces {
            let s = piece.style;
            if s == Style::default() {
                continue;
            }
            runs.apply(piece.shown.clone(), |a| {
                if s.bold {
                    a.font = a.font.weight(Weight::Bold.max(a.font.weight));
                }
                if s.italic {
                    a.font = a.font.italic();
                }
                if s.code {
                    let mono = Font::mono((font.size * 0.9).round());
                    a.font = if a.font.weight > Weight::Regular { mono.weight(a.font.weight) } else { mono };
                    a.chip = true;
                }
                if s.link {
                    a.color = look.link;
                }
            });
        }
        let flow = flow_line(&runs, &line.text, (width - x).max(step), height, font, ui.backend, measures);
        let h = flow.height.max(height);
        laid.push(LaidLine { top, height: h, x, marker_x: x - step, flow, font });
        top += h;
    }
    Laid { lines: laid, height: top }
}

impl Laid {
    /// The place (line, offset in its text) nearest a point given from the message's top left.
    pub fn place_at(&self, lines: &[MessageLine], p: Point) -> (usize, usize) {
        let Some(index) = self.lines.iter().rposition(|l| p.y >= l.top).or((!self.lines.is_empty()).then_some(0)) else { return (0, 0) };
        let line = &self.lines[index];
        let len = lines.get(index).map_or(0, |l| l.text.len());
        if p.y >= line.top + line.height && index + 1 == self.lines.len() {
            return (index, len);
        }
        if p.x < line.x {
            return (index, 0);
        }
        (index, (line.flow.byte_at(Point::new(p.x - line.x, p.y - line.top)) as usize).min(len))
    }

    /// Draws the lines with their top left at `origin`, those inside `bounds` only; `selection` from one place to
    /// another, in either order.
    pub fn draw(&self, ui: &mut Ui, lines: &[MessageLine], origin: Point, look: &Look, selection: Option<((usize, usize), (usize, usize))>, bounds: Rect) {
        let selection = selection.map(|(a, b)| if a <= b { (a, b) } else { (b, a) }).filter(|(a, b)| a != b);
        for (index, (laid, line)) in self.lines.iter().zip(lines).enumerate() {
            let y = origin.y + laid.top;
            if y + laid.height < bounds.y || y > bounds.bottom() {
                continue;
            }
            let at = Point::new(origin.x + laid.x, y);
            if let Some((from, to)) = selection.filter(|(a, b)| a.0 <= index && index <= b.0) {
                let start = if from.0 == index { from.1 } else { 0 };
                let end = if to.0 == index { to.1 } else { line.text.len() + 1 };
                let mut rects = Vec::new();
                laid.flow.range_rects(start as u32..end as u32, line.text.len() as u32, &mut rects);
                if rects.is_empty() && start == 0 && end > line.text.len() {
                    // An empty line in the selection.
                    rects.push(Rect::new(0.0, 0.0, 6.0, laid.height));
                }
                for r in rects {
                    ui.fill(r.offset(at.x, at.y), ui.theme.canvas.selection);
                }
            }
            if let Some(marker) = &line.marker {
                // Its right edge a little before the text, as far left as its step goes.
                let layout = ui.text_layout(marker, TextStyle::new(laid.font));
                let baseline = laid.flow.rows.first().map_or(layout.baseline(), |r| r.top + r.baseline);
                let left = (laid.x - marker_gap(look.font) - layout.size().w).max(laid.marker_x);
                ui.painter.text(layout.as_ref(), Point::new(origin.x + left, y + baseline - layout.baseline()), look.color);
            }
            draw_flow(ui, &laid.flow, &line.text, at, look, bounds);
        }
    }
}

fn draw_flow(ui: &mut Ui, flow: &Flow, text: &str, origin: Point, look: &Look, bounds: Rect) {
    for row in &flow.rows {
        let y = origin.y + row.top;
        if y + row.height < bounds.y || y > bounds.bottom() {
            continue;
        }
        let frags = &flow.frags[row.frags.start as usize..row.frags.end as usize];
        // One rounded background for a run of code on a row.
        let mut index = 0;
        while index < frags.len() {
            let piece = &flow.pieces[frags[index].piece as usize];
            if !piece.chip {
                index += 1;
                continue;
            }
            let mut end = index;
            while end + 1 < frags.len() && flow.pieces[frags[end + 1].piece as usize].chip {
                end += 1;
            }
            let (left, right) = (frags[index].x, frags[end].x + frags[end].w);
            if right - left > 0.5 {
                let m = ui.backend.metrics(piece.font);
                let top = y + row.baseline - m.ascent.ceil() - 1.0;
                let height = m.ascent.ceil() + m.descent.ceil() + 2.0;
                ui.round(Rect::new(origin.x + left - CHIP_PADDING / 2.0, top, right - left + CHIP_PADDING, height), 3.0, look.chip);
            }
            index = end + 1;
        }
        for frag in frags {
            let piece = &flow.pieces[frag.piece as usize];
            if !piece.is_text() || frag.bytes.is_empty() {
                continue;
            }
            let layout = ui.layout(frag_request(piece, frag, text, 0));
            let baseline = y + row.baseline;
            ui.painter.text(layout.as_ref(), Point::new(origin.x + frag.x, baseline - layout.baseline()), look.color);
        }
    }
}

// MARK: - The 信息 tab's view

/// The message in the Log's 信息 tab (#65): read and laid out once, selected with the mouse and the keys, and copied
/// as written.
#[derive(Default)]
pub struct MessageView {
    pub cache: MessageCache,
    /// Where the selection started and where it ends: a line, and an offset in its text.
    pub anchor: (usize, usize),
    pub head: (usize, usize),
    dragging: bool,
}

/// What was done with a message on screen that is for the panel it is in to act on.
pub enum MessageAct {
    Copy(String),
    /// Esc: the keyboard goes back to where it came from.
    Leave,
    /// A right click, with what is selected.
    Menu(String),
}

/// What is left free on both sides of a message, unscaled.
pub const MARGIN: f32 = 14.0;

impl MessageView {
    /// Shows `message`; another one starts with nothing selected.
    pub fn set(&mut self, message: &str) {
        if self.cache.set(message) {
            (self.anchor, self.head, self.dragging) = ((0, 0), (0, 0), false);
        }
    }

    pub fn height(&mut self, ui: &Ui, width: f32, look: &Look) -> f32 {
        self.cache.laid(ui, width, look, usize::MAX).0.height
    }

    /// What is selected, as written.
    pub fn selected_text(&self) -> String {
        source_text(&self.cache.message, &self.cache.lines, self.anchor, self.head)
    }

    fn end(&self) -> (usize, usize) {
        self.cache.lines.last().map_or((0, 0), |l| (self.cache.lines.len() - 1, l.text.len()))
    }

    fn text(&self, line: usize) -> &str {
        self.cache.lines.get(line).map_or("", |l| l.text.as_str())
    }

    /// A key's command while the message has the keyboard; what to copy, for Copy.
    pub fn command(&mut self, command: EditCommand) -> Option<String> {
        use EditCommand::*;
        let (line, offset) = self.head;
        let select = match command {
            Left { select, .. } | Right { select, .. } | Up { select } | Down { select } | Home { select } | End { select } => select,
            DocStart { select } | DocEnd { select } | PageUp { select } | PageDown { select } => select,
            SelectAll => {
                (self.anchor, self.head) = ((0, 0), self.end());
                return None;
            }
            Copy => return Some(self.selected_text()).filter(|t| !t.is_empty()),
            _ => return None,
        };
        let (from, to) = if self.anchor <= self.head { (self.anchor, self.head) } else { (self.head, self.anchor) };
        let last = self.cache.lines.len().saturating_sub(1);
        let column = |view: &Self, line: usize| {
            let text = view.text(line);
            let mut at = offset.min(text.len());
            while !text.is_char_boundary(at) {
                at -= 1;
            }
            (line, at)
        };
        let to_place = match command {
            Left { .. } if !select && from != to => from,
            Right { .. } if !select && from != to => to,
            Left { .. } if offset == 0 => {
                if line == 0 {
                    (0, 0)
                } else {
                    (line - 1, self.text(line - 1).len())
                }
            }
            Left { .. } => (line, self.text(line)[..offset].char_indices().next_back().map_or(0, |(i, _)| i)),
            Right { .. } if offset >= self.text(line).len() => {
                if line >= last {
                    self.head
                } else {
                    (line + 1, 0)
                }
            }
            Right { .. } => (line, offset + self.text(line)[offset..].chars().next().map_or(0, char::len_utf8)),
            Up { .. } => column(self, line.saturating_sub(1)),
            Down { .. } => column(self, (line + 1).min(last)),
            PageUp { .. } => column(self, line.saturating_sub(10)),
            PageDown { .. } => column(self, (line + 10).min(last)),
            Home { .. } => (line, 0),
            End { .. } => (line, self.text(line).len()),
            DocStart { .. } => (0, 0),
            _ => self.end(),
        };
        self.head = to_place;
        if !select {
            self.anchor = to_place;
        }
        None
    }

    /// The mouse on the message, whose top left is at `origin`: a click puts the caret, a drag selects, a double
    /// click takes a word and a triple click all of it.
    pub fn mouse(&mut self, ui: &Ui, r: &crate::ui::Response, origin: Point, width: f32, look: &Look) {
        let m = ui.mouse();
        let (laid, lines) = self.cache.laid(ui, width, look, usize::MAX);
        let place = laid.place_at(lines, Point::new(m.x - origin.x, m.y - origin.y));
        if r.pressed {
            if r.triple_clicked {
                (self.anchor, self.head) = ((0, 0), self.end());
            } else if r.double_clicked {
                let text = self.text(place.0);
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let start = text[..place.1].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(place.1, |(i, _)| i);
                let end = place.1 + text[place.1..].char_indices().find(|(_, c)| !word(*c)).map_or(text.len() - place.1, |(i, _)| i);
                (self.anchor, self.head) = ((place.0, start), (place.0, end));
            } else {
                self.head = place;
                if !r.mods.shift {
                    self.anchor = place;
                }
                self.dragging = true;
            }
        } else if r.dragging && self.dragging {
            self.head = place;
        } else if !r.dragging {
            self.dragging = false;
        }
    }

    /// Draws the message in `rect`, the scrolled part of it when it is longer, as text to select and copy from (#65). `id`
    /// takes the keyboard.
    pub fn show(&mut self, ui: &mut Ui, id: Id, scroll_id: Id, scroll: &mut Scroll, rect: Rect, look: &Look) -> Option<MessageAct> {
        let t = ui.theme;
        let width = (rect.w - t.s(MARGIN) * 2.0).max(10.0);
        let height = self.height(ui, width, look);
        // A longer one fades at the foot, so that it shows there is more. Scrolled to the end, the last line comes clear of that.
        let scrolls = height > rect.h + 0.5;
        let fade = if scrolls { t.s(14.0) } else { 0.0 };
        scroll_area(ui, scroll_id, rect, height + fade, scroll);
        let mut act = None;
        let focused = ui.has_focus(id);
        if focused {
            ui.mark_text_input(id);
        }
        // The keys it knows while it has the keyboard: moving, selecting, Ctrl+A and Ctrl+C.
        if focused && !ui.is_consumed() {
            match ui.event.clone() {
                Some(Event::Key { key: Key::Escape, .. }) => {
                    ui.consume();
                    act = Some(MessageAct::Leave);
                }
                Some(Event::Key { key, mods, .. }) => {
                    if let Some(command) = EditCommand::from_key(key, mods) {
                        ui.consume();
                        ui.request_repaint();
                        act = self.command(command).map(MessageAct::Copy);
                    }
                }
                Some(Event::Text(_) | Event::Preedit { .. }) => ui.consume(),
                _ => {}
            }
        }
        let hit = ui.interact(id, rect);
        if hit.hovered || hit.dragging {
            ui.set_cursor(CursorIcon::Text);
        }
        if hit.pressed && !focused {
            ui.focus(id);
        }
        let origin = Point::new(rect.x + t.s(MARGIN), rect.y - scroll.offset);
        self.mouse(ui, &hit, origin, width, look);
        if hit.secondary {
            act = Some(MessageAct::Menu(self.selected_text()));
        }
        ui.clipped(rect, |ui| {
            self.draw(ui, origin, width, look, ui.has_focus(id), rect);
            if scrolls {
                // Bands of the panel's colour, ever less clear, short of the scrollbar.
                const BANDS: usize = 7;
                let band = fade / BANDS as f32;
                for k in 0..BANDS {
                    let y = rect.bottom() - fade + band * k as f32;
                    ui.fill(Rect::new(rect.x, y, rect.w - t.s(10.0), band + 0.5), t.panel.alpha((k + 1) as f32 / BANDS as f32));
                }
            }
        });
        act
    }

    /// Draws it with its top left at `origin`, what is selected marked when it has the keyboard.
    pub fn draw(&mut self, ui: &mut Ui, origin: Point, width: f32, look: &Look, focused: bool, bounds: Rect) {
        let selection = (focused && self.anchor != self.head).then_some((self.anchor, self.head));
        let (laid, lines) = self.cache.laid(ui, width, look, usize::MAX);
        laid.draw(ui, lines, origin, look, selection, bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reporter's message (#129), its title line left out as the card's body is.
    const BODY: &str = "1. Driver layer\n   - reuse the TCP check\n   - split UDP and TCP\n2. IP layer\n\nResults:\n- 12 packets";

    /// Each line as `level marker|text`, with the styled stretches in brackets: `*b*` bold, `/i/` italic, `` `c` ``
    /// code, `<l>` link.
    fn shown(message: &str) -> Vec<String> {
        render(message)
            .iter()
            .map(|line| {
                let mut text = String::new();
                for p in &line.pieces {
                    let s = &line.text[p.shown.clone()];
                    let s = match p.style {
                        Style { bold: true, .. } => format!("*{s}*"),
                        Style { italic: true, .. } => format!("/{s}/"),
                        Style { code: true, .. } => format!("`{s}`"),
                        Style { link: true, .. } => format!("<{s}>"),
                        _ => s.to_string(),
                    };
                    text.push_str(&s);
                }
                let heading = if line.heading > 0 { format!("h{} ", line.heading) } else { String::new() };
                format!("{} {}|{heading}{text}", line.level, line.marker.as_deref().unwrap_or(""))
            })
            .collect()
    }

    #[test]
    fn lists_nest_by_their_indentation() {
        assert_eq!(
            shown(BODY),
            ["1 1.|Driver layer", "2 ◦|reuse the TCP check", "2 ◦|split UDP and TCP", "1 2.|IP layer", "0 |", "0 |Results:", "1 •|12 packets"]
        );
        assert_eq!(shown("- one\n  carried on\n    - two\n      - three"), ["1 •|one", "1 |carried on", "2 ◦|two", "3 ▪|three"]);
        assert_eq!(shown("* star\n+ plus\n3) third"), ["1 •|star", "1 •|plus", "1 3)|third"]);
        // A task's box shows as written.
        assert_eq!(shown("- [x] done"), ["1 •|[x] done"]);
    }

    #[test]
    fn bold_italic_code_links_and_headings_show_as_such() {
        assert_eq!(shown("**bold** and *italic* or _this_"), ["0 |*bold* and /italic/ or /this/"]);
        assert_eq!(shown("run `cargo test` now"), ["0 |run `cargo test` now"]);
        assert_eq!(shown("see [the guide](https://example.com/guide) first"), ["0 |see <the guide> first"]);
        assert_eq!(shown("# Title\n### Smaller ###"), ["0 |h1 Title", "0 |h3 Smaller"]);
        assert_eq!(shown("- **bold** in a list"), ["1 •|*bold* in a list"]);
    }

    #[test]
    fn what_is_not_markdown_stays_as_written() {
        // Underscores inside a word and lone asterisks are text, as CommonMark has them.
        assert_eq!(shown("rename snake_case_name and a * b * c"), ["0 |rename snake_case_name and a * b * c"]);
        assert_eq!(shown("2 * 3 = 6, file_name_here.rs"), ["0 |2 * 3 = 6, file_name_here.rs"]);
        // Indentation, quotes, code, tables, pictures and HTML.
        assert_eq!(shown("  two spaces in"), ["0 |  two spaces in"]);
        assert_eq!(shown("> quoted **text**"), ["0 |> quoted **text**"]);
        assert_eq!(shown("Text\n\n    indented code :bug:"), ["0 |Text", "0 |", "0 |    indented code :bug:"]);
        assert_eq!(shown("```\n**not bold**\n```"), ["0 |```", "0 |**not bold**", "0 |```"]);
        assert_eq!(shown("| a | b |\n|---|---|\n| 1 | 2 |"), ["0 || a | b |", "0 ||---|---|", "0 || 1 | 2 |"]);
        assert_eq!(shown("![a picture](p.png) and <b>html</b>"), ["0 |![a picture](p.png) and <b>html</b>"]);
        // Underlined headings and rules are lines as written.
        assert_eq!(shown("Title\n=====\n\n---"), ["0 |Title", "0 |=====", "0 |", "0 |---"]);
    }

    #[test]
    fn emoji_shortcodes_show_as_emoji_but_in_code() {
        assert_eq!(shown(":sparkles: **new** :bug: `:bug:`"), ["0 |✨ *new* 🐛 `:bug:`"]);
        assert_eq!(shown("- :white_check_mark: done"), ["1 •|✅ done"]);
    }

    #[test]
    fn what_is_selected_is_copied_as_written() {
        let message = "Fix **the** `parser` :bug:\n- [a link](https://example.com) here\n\n## Notes";
        let lines = render(message);
        let copy = |from: (usize, usize), to: (usize, usize)| source_text(message, &lines, from, to);
        // All of it.
        let last = lines.len() - 1;
        assert_eq!(copy((0, 0), (last, lines[last].text.len())), message);
        // A bold word whole comes with its markers; part of it without.
        let bold = lines[0].text.find("the").unwrap();
        assert_eq!(copy((0, bold), (0, bold + 3)), "**the**");
        assert_eq!(copy((0, bold + 1), (0, bold + 3)), "he**");
        assert_eq!(copy((0, bold + 1), (0, bold + 2)), "h");
        // The emoji is its shortcode.
        let emoji = lines[0].text.find('🐛').unwrap();
        assert_eq!(copy((0, emoji), (0, lines[0].text.len())), ":bug:");
        // A whole line comes with its list marker; the link's address comes with the link's text.
        assert_eq!(copy((1, 0), (1, lines[1].text.len())), "- [a link](https://example.com) here");
        assert_eq!(copy((1, 0), (1, 6)), "[a link](https://example.com)");
        assert_eq!(copy((1, 0), (2, 0)), "- [a link](https://example.com) here\n");
        assert_eq!(copy((0, emoji), (1, 1)), ":bug:\n- [a");
        // Backwards is the same.
        assert_eq!(copy((1, 1), (0, emoji)), ":bug:\n- [a");
        assert_eq!(copy((3, 0), (3, 5)), "## Notes");
    }

    #[test]
    fn a_long_message_is_read_in_one_pass() {
        let message = "- **point** with `code`\n".repeat(20_000);
        let start = std::time::Instant::now();
        let lines = render(&message);
        assert_eq!(lines.len(), 20_001);
        assert_eq!(shown("- **point** with `code`")[0], "1 •|*point* with `code`");
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }
}
