//! The minimap (#126): the file in miniature between the code and the overview ruler, off unless asked for in
//! Settings. Side by side it shows the new version. Every row of the pane takes two points, every character one, so
//! the shape of the code, its colours and its changes can be told; a file longer than that scrolls along with the code.
//!
//! The rows in view are painted into pixels here and drawn as one picture, made again only when something in it
//! changed: a thousand little rectangles a frame would cost more than the code itself.

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{display_text, CodeCanvas, Drag, Mode, Scroll, RULER};
use crate::core::diff::{HunkKind, RowKind, Side};
use crate::core::syntax::TokenKind;
use crate::geom::{Color, Rect};
use crate::paint::Pixels;
use crate::theme::CanvasColors;
use crate::ui::Ui;

pub(super) const WIDTH: f32 = 80.0;
/// A canvas narrower than this keeps its room for the code.
const LEAST_CANVAS: f32 = 560.0;
/// How far the marks of changes reach into it from its left edge.
const MARK: f32 = 2.0;

/// The picture last drawn, and what it was made of.
pub(super) struct Minimap {
    pixels: Pixels,
    key: u64,
    /// Device pixels a DIP, from the last frame.
    scale: f32,
}

impl Default for Minimap {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Minimap {
            pixels: Pixels { id: NEXT.fetch_add(1, Ordering::Relaxed), version: 0, width: 0, height: 0, data: Vec::new() },
            key: 0,
            scale: 1.0,
        }
    }
}

/// Where things are in the minimap, for one scroll position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    /// Device pixels a row takes.
    pitch: u32,
    /// Device pixels of the miniature above what is shown.
    start: u32,
    /// The block over the rows in view: its top and height, in DIPs. None when the whole file is in view.
    pub slider: Option<(f32, f32)>,
    /// How far the block moves from the start of the file to its end.
    travel: f32,
}

/// What one row of the miniature shows.
struct Row<'a> {
    text: &'a str,
    /// The part of the text on this row, and the column it starts at (a wrapped line's rows after the first).
    span: std::ops::Range<usize>,
    indent: usize,
    side: Side,
    line: usize,
    change: Option<HunkKind>,
    /// The line before it was deleted: a thin line above the row.
    cut: bool,
    /// The bar of folded code.
    fold: bool,
}

impl CodeCanvas {
    pub fn set_shows_minimap(&mut self, on: bool) {
        if on != self.shows_minimap {
            self.shows_minimap = on;
            self.minimap = Minimap::default();
            self.clamp_scroll();
        }
    }

    /// What the minimap takes of a canvas `width` wide.
    pub(super) fn minimap_width_in(&self, width: f32) -> f32 {
        if self.shows_minimap && width >= LEAST_CANVAS && self.is_text() && self.merge().is_none() {
            WIDTH
        } else {
            0.0
        }
    }

    /// Where the minimap is, relative to the canvas.
    pub(super) fn minimap_rect(&self) -> Option<Rect> {
        let width = self.minimap_width_in(self.bounds.w);
        (width > 0.0).then(|| Rect::new(self.bounds.w - RULER - width, 0.0, width, self.bounds.h))
    }

    pub(super) fn minimap_place(&self, scroll: &Scroll) -> Place {
        let (lh, h, scale) = (self.lh(), self.bounds.h, self.minimap.scale);
        let pitch = ((scale * 2.0).floor() as u32).max(2);
        let row = pitch as f32 / scale;
        let units = self.pane_units(Side::Right) as f32 + self.bottom_padding() / lh;
        let furthest = units * lh - h;
        if furthest <= 0.5 {
            return Place { pitch, start: 0, slider: None, travel: 0.0 };
        }
        let height = (h / lh * row).min(h);
        let travel = ((units * row).min(h) - height).max(0.0);
        let top = scroll.right / lh * row;
        // Longer than the canvas: the block goes from top to bottom once over the file, and the miniature slides under
        // it so that it always covers the rows in view.
        let shown = if units * row > h { (scroll.right / furthest).clamp(0.0, 1.0) * travel } else { top };
        Place { pitch, start: ((top - shown).max(0.0) * scale).round() as u32, slider: Some((shown, height)), travel }
    }

    /// The mouse went down in the minimap: on the block, it is taken as it is; elsewhere the code there comes to the
    /// middle first.
    pub(super) fn press_minimap(&mut self, y: f32) {
        let place = self.minimap_place(&self.resolve());
        if !place.slider.is_some_and(|(top, height)| (top..top + height).contains(&y)) {
            let unit = (y * self.minimap.scale + place.start as f32) / place.pitch as f32;
            let row = self.row_at(Side::Right, unit * self.lh()).clamp(0, self.pane_row_count(Side::Right) as isize - 1);
            if let Some((side, line)) = self.source(Side::Right, row.max(0) as usize) {
                let row = self.row_for_line(line, side);
                self.scroll_to_row(row, 0.5, false);
                self.clamp_scroll();
            }
        }
        self.drag = Drag::Minimap { y, origin: self.origin.y };
        self.actions.push(super::CanvasAction::UserScrolled);
    }

    /// The block follows the mouse, over the whole file from one end of the minimap to the other.
    pub(super) fn drag_minimap(&mut self, y: f32) {
        let Drag::Minimap { y: from, origin } = self.drag else { return };
        let travel = self.minimap_place(&self.resolve()).travel;
        if travel > 0.0 {
            self.scroll_to_y(origin + (y - from) / travel * self.max_y(), false);
            self.actions.push(super::CanvasAction::UserScrolled);
        }
    }

    pub(super) fn draw_minimap(&mut self, ui: &mut Ui, scroll: &Scroll, c: &CanvasColors) {
        self.minimap.scale = ui.painter.scale();
        let Some(rect) = self.minimap_rect() else { return };
        let place = self.minimap_place(scroll);
        let scale = self.minimap.scale;
        let (width, height) = ((rect.w * scale).floor() as u32, (rect.h * scale).ceil() as u32);
        let mut picture = std::mem::take(&mut self.minimap);
        picture.scale = scale;
        let rows = self.minimap_rows(&place, height, width);
        let key = self.minimap_key(&rows, &place, (width, height), c);
        if key != picture.key || picture.pixels.data.is_empty() {
            picture.key = key;
            self.paint_minimap(&rows, &place, (width, height), scale, c, &mut picture.pixels);
            picture.pixels.version += 1;
        }
        drop(rows);
        self.minimap = picture;
        // On whole pixels, one for one.
        let o = self.bounds.origin();
        let snap = |v: f32| (v * scale).round() / scale;
        let at = Rect::new(snap(o.x + rect.x), snap(o.y), width as f32 / scale, height as f32 / scale);
        ui.painter.pixels(&self.minimap.pixels, at);
        if let Some((top, h)) = place.slider {
            let hot = matches!(self.drag, Drag::Minimap { .. }) || rect.offset(o.x, o.y).contains(ui.mouse());
            let block = Rect::new(at.x, o.y + top, rect.w, h);
            ui.fill(block, c.ruler_thumb.with_alpha((c.ruler_thumb.a * if hot { 1.6 } else { 1.0 }).min(1.0)));
        }
    }

    /// The rows the miniature shows from `place.start` on, in `height` device pixels.
    fn minimap_rows(&self, place: &Place, height: u32, width: u32) -> Vec<Row<'_>> {
        let Some(doc) = &self.doc else { return Vec::new() };
        let mode = self.mode();
        let wrap = self.wrapping();
        let first = (place.start / place.pitch) as usize;
        let last = (first + (height / place.pitch) as usize + 2).min(self.pane_units(Side::Right));
        // The changes by line of the new version; the unified rows know their own.
        let hunks = if mode == Mode::Unified { &[][..] } else { doc.hunks() };
        let mut next = None;
        let columns = width as usize;
        let mut rows = Vec::with_capacity(last.saturating_sub(first));
        for unit in first..last {
            let row = self.row_at(Side::Right, unit as f32 * self.lh() + 0.5).max(0) as usize;
            let sub = wrap.map_or(0, |w| unit - w.top(Side::Right, row).min(unit));
            let fold = wrap.is_some_and(|w| w.fold_bar(Side::Right, row).is_some());
            let Some((side, line)) = self.source(Side::Right, row) else { break };
            let (change, cut) = if mode == Mode::Unified {
                let change = match doc.unified_rows().get(row).map(|r| r.kind) {
                    Some(RowKind::Added) => Some(HunkKind::Added),
                    Some(RowKind::Removed) => Some(HunkKind::Deleted),
                    _ => None,
                };
                (change, false)
            } else {
                let at = next.get_or_insert_with(|| hunks.partition_point(|h| h.right_start + h.right_count.max(1) <= line));
                while hunks.get(*at).is_some_and(|h| h.right_start + h.right_count.max(1) <= line) {
                    *at += 1;
                }
                match hunks.get(*at) {
                    Some(h) if h.right_count == 0 && h.right_start == line => (None, sub == 0),
                    Some(h) if h.right_count > 0 && h.right_start <= line => (Some(h.kind()), false),
                    _ => (None, false),
                }
            };
            let wrapped = self.wrapped_line(side, line);
            let span = wrapped.map_or(0..usize::MAX, |w| w.span(side, line, sub));
            let indent = if sub == 0 { 0 } else { (self.row_indent(side, line, sub) / self.font().char_width).round() as usize };
            let text = self.line_text(side, line);
            // No more of a long line than fits.
            let text = if wrapped.is_none() && text.len() > columns * 4 {
                &text[..crate::core::text_editing::floor_boundary(text, columns * 4)]
            } else {
                text
            };
            rows.push(Row { text, span, indent, side, line, change, cut, fold });
        }
        rows
    }

    fn minimap_key(&self, rows: &[Row], place: &Place, size: (u32, u32), c: &CanvasColors) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (size, place.pitch, place.start % place.pitch).hash(&mut h);
        c.background.to_rgba8().hash(&mut h);
        c.text.to_rgba8().hash(&mut h);
        c.syntax.iter().for_each(|color| color.to_rgba8().hash(&mut h));
        for kind in [HunkKind::Modified, HunkKind::Added, HunkKind::Deleted] {
            c.mark(kind).to_rgba8().hash(&mut h);
        }
        for row in rows {
            (row.text, &row.span, row.indent, row.change.map(|k| k as u8), row.cut, row.fold).hash(&mut h);
            if let Some(doc) = &self.doc {
                for span in doc.buffer(row.side).spans_at(row.line).iter().take(200) {
                    (span.start, span.length, span.kind as u8).hash(&mut h);
                }
            }
        }
        h.finish()
    }

    fn paint_minimap(&self, rows: &[Row], place: &Place, (width, height): (u32, u32), scale: f32, c: &CanvasColors, out: &mut Pixels) {
        let (w, h, pitch) = (width as usize, height as usize, place.pitch as usize);
        let background = c.background;
        (out.width, out.height) = (width, height);
        out.data.clear();
        out.data.resize(w * h, argb(background));
        let Some(doc) = &self.doc else { return };
        let cell = (scale.floor() as usize).max(1);
        let mark = ((MARK * scale).round() as usize).max(1);
        let left = mark + cell * 2;
        let ink = Ink::new(pitch, cell);
        let skipped = (place.start % place.pitch) as isize;
        for (index, row) in rows.iter().enumerate() {
            let top = (index * pitch) as isize - skipped;
            let mut fill = |x: std::ops::Range<usize>, y: std::ops::Range<isize>, color: u32| {
                for y in y.start.max(0)..y.end.min(h as isize) {
                    out.data[y as usize * w..][x.start.min(w)..x.end.min(w)].fill(color);
                }
            };
            let mut under = background;
            if let Some(kind) = row.change {
                under = c.mark(kind).alpha(0.2).over(background);
                fill(0..w, top..top + pitch as isize, argb(under));
                fill(0..mark, top..top + pitch as isize, argb(c.mark(kind).over(background)));
            } else if row.cut {
                fill(0..w, top..top + (pitch as isize / 2).max(1), argb(c.mark(HunkKind::Deleted).over(background)));
            }
            if row.fold {
                fill(left..w, top..top + 1, argb(c.gutter_text.alpha(0.5).over(background)));
                continue;
            }
            let shown = display_text(row.text);
            let spans = doc.buffer(row.side).spans_at(row.line);
            let mut token = 0;
            let mut column = row.indent;
            for (at, ch) in shown.char_indices() {
                if at < row.span.start {
                    continue;
                }
                let x = left + column * cell;
                if at >= row.span.end || x >= w {
                    break;
                }
                let wide = match ch {
                    '\t' => {
                        column = (column / 4 + 1) * 4;
                        continue;
                    }
                    ' ' => {
                        column += 1;
                        continue;
                    }
                    ch if ch >= '\u{2E80}' => 2,
                    _ => 1,
                };
                while spans.get(token).is_some_and(|s| (s.start + s.length) as usize <= at) {
                    token += 1;
                }
                let color = match spans.get(token) {
                    Some(s) if s.start as usize <= at && s.kind != TokenKind::Plain => c.token(s.kind),
                    _ => c.text,
                };
                let weights = ink.of(ch);
                for (dy, rows) in weights.chunks(cell).enumerate() {
                    let y = top + dy as isize;
                    if y < 0 || y >= h as isize {
                        continue;
                    }
                    for dx in 0..cell * wide {
                        let weight = rows[dx % cell];
                        if weight > 0.0 && x + dx < w {
                            out.data[y as usize * w + x + dx] = argb(color.alpha(weight).over(under));
                        }
                    }
                }
                column += wide;
            }
        }
    }
}

fn argb(c: Color) -> u32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    0xFF00_0000 | byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b)
}

/// How much ink each kind of character leaves in its little cell, so that a row of them looks like a row of text
/// rather than a bar: a cell is a few pixels, filled by where the character has its strokes.
struct Ink {
    cells: [Vec<f32>; 8],
}

impl Ink {
    /// Top, middle, bottom: how dark the character is there. A quarter of the row below them stays clear.
    const KINDS: [[f32; 3]; 8] = [
        // a, c, e …; capitals, digits, b, d …; g, p, q, y; full stops and commas.
        [0.3, 0.8, 0.8],
        [0.8, 0.8, 0.8],
        [0.3, 0.85, 0.9],
        [0.0, 0.0, 0.6],
        // Quotes; dashes and signs; brackets; CJK.
        [0.6, 0.1, 0.0],
        [0.1, 0.7, 0.1],
        [0.55, 0.55, 0.55],
        [0.85, 0.85, 0.85],
    ];

    fn new(pitch: usize, cell: usize) -> Ink {
        let cells = Self::KINDS.map(|[top, middle, bottom]| {
            let bands = [top, middle, bottom, 0.0];
            let mut out = Vec::with_capacity(pitch * cell);
            for y in 0..pitch {
                // The mean of the bands this pixel covers.
                let (from, to) = (y as f32 * 4.0 / pitch as f32, (y + 1) as f32 * 4.0 / pitch as f32);
                let covered = |band: usize| ((band + 1) as f32).min(to) - (band as f32).max(from);
                let sum: f32 = (0..4).map(|band| bands[band] * covered(band).max(0.0)).sum();
                let weight = sum / (to - from);
                // The last column of a character is lighter: the gap before the next.
                out.extend((0..cell).map(|x| if cell > 1 && x + 1 == cell { weight * 0.6 } else { weight }));
            }
            out
        });
        Ink { cells }
    }

    fn of(&self, ch: char) -> &[f32] {
        let kind = match ch {
            'a' | 'c' | 'e' | 'm' | 'n' | 'o' | 'r' | 's' | 'u' | 'v' | 'w' | 'x' | 'z' => 0,
            'g' | 'p' | 'q' | 'y' => 2,
            'A'..='Z' | '0'..='9' | 'a'..='z' | '#' | '@' | '%' | '&' | '$' => 1,
            '.' | ',' | '_' | '…' => 3,
            '\'' | '"' | '`' | '^' | '*' => 4,
            '-' | '=' | '~' | '+' | '<' | '>' | ':' | ';' => 5,
            '(' | ')' | '[' | ']' | '{' | '}' | '|' | '/' | '\\' | '!' | '?' => 6,
            ch if ch >= '\u{2E80}' => 7,
            _ => 1,
        };
        &self.cells[kind]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{DiffDocument, Hunk, TextBuffer};

    /// A canvas 1000 wide and 400 high showing `lines` lines, the minimap on.
    fn canvas(lines: usize, mode: Mode) -> CodeCanvas {
        let left = TextBuffer::new((0..lines).map(|i| format!("old {i}")).collect());
        let right = TextBuffer::new((0..lines).map(|i| format!("\tnew.{i}")).collect());
        let doc = DiffDocument::new(left, right, vec![Hunk::lines(4, 1, 4, 1)], crate::core::syntax::detect("a.txt"));
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc), mode, false);
        canvas.bounds = Rect::new(0.0, 0.0, 1000.0, 400.0);
        canvas.set_shows_minimap(true);
        canvas
    }

    /// It takes its room from the code, beside the ruler; a narrow canvas keeps it for the code.
    #[test]
    fn it_takes_room_only_where_there_is_some() {
        let mut canvas = canvas(1000, Mode::SideBySide);
        assert_eq!(canvas.minimap_rect(), Some(Rect::new(908.0, 0.0, 80.0, 400.0)));
        assert_eq!(canvas.text_rect(Side::Right).right(), 908.0);
        canvas.bounds.w = 500.0;
        assert_eq!(canvas.minimap_rect(), None);
        assert_eq!(canvas.text_rect(Side::Right).right(), 488.0);
        canvas.bounds.w = 1000.0;
        canvas.set_shows_minimap(false);
        assert_eq!(canvas.text_rect(Side::Right).right(), 988.0);
    }

    /// The block covers the rows in view, from the top of the minimap to its bottom over a long file.
    #[test]
    fn the_block_covers_the_rows_in_view() {
        for mode in [Mode::SideBySide, Mode::Unified] {
            let mut canvas = canvas(1000, mode);
            let lh = canvas.lh();
            for y in [0.0, 3000.0, 9000.0, f32::MAX] {
                canvas.origin.y = y;
                canvas.clamp_scroll();
                let scroll = canvas.resolve();
                let place = canvas.minimap_place(&scroll);
                let (top, height) = place.slider.unwrap();
                assert!(top >= 0.0 && top + height <= 400.5, "{mode:?} {y}: {top} {height}");
                let first = (place.start as f32 + top) / place.pitch as f32;
                assert!((first - scroll.right / lh).abs() < 1.0, "{mode:?} {y}: {first} {}", scroll.right / lh);
            }
            assert!((canvas.minimap_place(&canvas.resolve()).slider.unwrap().0 + 400.0 / lh * 2.0 - 400.0).abs() < 1.0);
        }
        // A file that fits whole scrolls nowhere, and has no block.
        let short = canvas(5, Mode::SideBySide);
        assert_eq!(short.minimap_place(&short.resolve()).slider, None);
    }

    /// A click brings the code there to the middle; the block is taken as it is, and goes from end to end.
    #[test]
    fn a_click_goes_there_and_the_block_is_dragged() {
        let mut canvas = canvas(1000, Mode::SideBySide);
        canvas.press_minimap(300.0);
        let middle = canvas.row_at(Side::Right, canvas.resolve().right + 200.0);
        assert!((middle - 150).abs() <= 1, "{middle}");
        let before = canvas.origin.y;
        let (top, _) = canvas.minimap_place(&canvas.resolve()).slider.unwrap();
        canvas.press_minimap(top + 4.0);
        assert_eq!(canvas.origin.y, before, "taking the block moves nothing");
        canvas.drag_minimap(4000.0);
        assert_eq!(canvas.origin.y, canvas.max_y());
        canvas.drag_minimap(-4000.0);
        assert_eq!(canvas.origin.y, 0.0);
    }

    #[test]
    fn changes_text_and_tabs_are_painted() {
        let canvas = canvas(30, Mode::SideBySide);
        let place = canvas.minimap_place(&canvas.resolve());
        let rows = canvas.minimap_rows(&place, 400, 80);
        assert_eq!(rows.len(), 30);
        assert_eq!(rows.iter().position(|r| r.change == Some(HunkKind::Modified)), Some(4));
        let colors = crate::theme::Theme::new(crate::theme_file::standard(), false, 13.0, 13.0).canvas;
        let mut out = Pixels::default();
        canvas.paint_minimap(&rows, &place, (80, 400), 1.0, &colors, &mut out);
        let at = |x: usize, y: usize| out.data[y * 80 + x];
        let background = argb(colors.background);
        assert_eq!(out.data.len(), 80 * 400);
        // The text starts a tab in; the changed row is marked at the edge, the others are not.
        assert!((0..8).all(|x| at(x, 0) == background));
        assert_ne!(at(8, 0), background);
        assert_eq!(at(0, 8), argb(colors.mark(HunkKind::Modified).over(colors.background)));
        assert!((60..80).all(|x| at(x, 70) == background), "nothing below the last line");
    }
}
