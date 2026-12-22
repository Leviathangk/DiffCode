//! Soft wrapping and folding for the code canvas: where long lines break into visual rows, which unchanged rows are
//! folded away, and where every row of each pane starts once rows can be other than one line tall.
//!
//! Positions are counted in visual rows ("units"); a unit is one line height. Without wrapping or folding a row is
//! one unit, and the canvas does not use this at all.
//!
//! A fold's first row is one unit tall, for the bar that stands in for it; its other rows take none.
//!
//! Side by side, a pair of lines in an unchanged run is as tall as the taller of the two, so unchanged code stays
//! level across the divider. A change keeps each side's own heights and spans the taller side, the way it spans
//! the side with more lines when nothing wraps.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use super::fold::Fold;
use super::Mode;
use crate::core::diff::{DiffDocument, RowKind, Side};
use crate::core::text_editing::LineEdit;

/// Where each visual row of a line after the first starts (byte offsets); None when the line fits on one row.
pub(super) type Breaks = Option<Box<[u32]>>;

/// Where each character of a measured line starts (byte offset and x), then the end of the line.
pub(super) type Measure = Rc<[(u32, f32)]>;

/// Lines laid out to find their breaks, by text, so a pane that changes width only breaks them again.
#[derive(Default)]
pub(super) struct Measured {
    lines: HashMap<Box<str>, Measure>,
    count: usize,
}

impl Measured {
    /// Characters kept in all; past that, lines are measured each time they are needed.
    const LIMIT: usize = 2_000_000;

    pub fn get(&self, text: &str) -> Option<Measure> {
        self.lines.get(text).cloned()
    }

    pub fn insert(&mut self, text: &str, measure: Measure) {
        if self.count + measure.len() <= Self::LIMIT {
            self.count += measure.len();
            self.lines.insert(text.into(), measure);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Keeps only the lines `keep` says are still shown.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.lines.retain(|text, _| keep(text));
        self.count = self.lines.values().map(|m| m.len()).sum();
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.count = 0;
    }
}

pub(super) struct WrapLayout {
    /// The width each side's breaks were found for; negative when they have to be found again.
    pub widths: [f32; 2],
    /// Per side, per line.
    pub breaks: [Vec<Breaks>; 2],
    /// Per side, lines whose text changed since their breaks were found.
    pub dirty: [Option<Range<usize>>; 2],
    /// The rows below are out of date (the breaks, the hunks or the mode changed).
    pub needs_layout: bool,
    /// The rows were laid out at least once, so they can stand in until they are brought up to date.
    pub built: bool,
    pub measured: Measured,
    side_by_side: bool,
    /// Per pane, the unit at which each row starts, plus the total at the end.
    tops: [Vec<usize>; 2],
    /// Side by side: the unit at which each segment starts, plus the total at the end.
    segment_starts: Vec<usize>,
    /// Side by side: the segment each hunk is.
    hunk_segments: Vec<usize>,
    /// Units in the whole scroll space.
    pub total: usize,
    /// The runs of unchanged rows folded away, in order.
    folds: Vec<Fold>,
}

impl Default for WrapLayout {
    fn default() -> Self {
        WrapLayout {
            widths: [-1.0; 2],
            breaks: [Vec::new(), Vec::new()],
            dirty: [None, None],
            needs_layout: true,
            built: false,
            measured: Measured::default(),
            side_by_side: false,
            tops: [vec![0], vec![0]],
            segment_starts: vec![0],
            hunk_segments: Vec::new(),
            total: 0,
            folds: Vec::new(),
        }
    }
}

impl WrapLayout {
    /// Every line's breaks are to be found again (another document); the measured lines stay.
    pub fn invalidate(&mut self) {
        self.widths = [-1.0; 2];
        self.breaks = [Vec::new(), Vec::new()];
        self.dirty = [None, None];
        self.needs_layout = true;
    }

    /// Forgets everything, measured lines too (another font, or wrapping turned off).
    pub fn reset(&mut self) {
        self.invalidate();
        self.measured.clear();
        self.built = false;
    }

    /// Edits of a side: the lines they rewrote are broken again, the rest keep their breaks.
    pub fn note_edits(&mut self, side: Side, edits: &[LineEdit]) {
        self.needs_layout = true;
        let breaks = &mut self.breaks[side as usize];
        let dirty = &mut self.dirty[side as usize];
        // Several edits at once each count lines as they were before the next: those are found again in full.
        match edits {
            [e] if dirty.is_none() && e.start + e.removed <= breaks.len() => {
                breaks.splice(e.start..e.start + e.removed, std::iter::repeat_n(None, e.inserted));
                *dirty = Some(e.start..e.start + e.inserted);
            }
            _ => {
                breaks.clear();
                *dirty = None;
            }
        }
    }

    /// Visual rows a line of a side takes.
    pub fn rows(&self, side: Side, line: usize) -> usize {
        match self.breaks[side as usize].get(line) {
            Some(Some(b)) => b.len() + 1,
            _ => 1,
        }
    }

    /// Where visual row `sub` of a line starts and ends (byte offsets; the last row ends at `usize::MAX`).
    pub fn span(&self, side: Side, line: usize, sub: usize) -> Range<usize> {
        let Some(Some(b)) = self.breaks[side as usize].get(line) else { return 0..usize::MAX };
        let start = if sub == 0 { 0 } else { b[sub.min(b.len()) - 1] as usize };
        let end = if sub < b.len() { b[sub] as usize } else { usize::MAX };
        start..end
    }

    /// The visual row of a line that `column` is on: a column at a break starts the next row.
    pub fn sub(&self, side: Side, line: usize, column: usize) -> usize {
        match self.breaks[side as usize].get(line) {
            Some(Some(b)) => b.partition_point(|&at| at as usize <= column),
            _ => 0,
        }
    }

    // MARK: Rows

    fn pane_index(&self, pane: Side) -> usize {
        if self.side_by_side {
            pane as usize
        } else {
            1
        }
    }

    /// The unit at which a row of a pane starts.
    pub fn top(&self, pane: Side, row: usize) -> usize {
        let t = &self.tops[self.pane_index(pane)];
        t[row.min(t.len() - 1)]
    }

    pub fn pane_total(&self, pane: Side) -> usize {
        self.tops[self.pane_index(pane)].last().copied().unwrap_or(0)
    }

    /// The row a unit falls in. Past either end it counts on in single units, as rows would without wrapping.
    pub fn row_at_unit(&self, pane: Side, unit: isize) -> isize {
        let t = &self.tops[self.pane_index(pane)];
        let count = t.len() - 1;
        if unit < 0 {
            return unit;
        }
        let unit = unit as usize;
        if unit >= t[count] {
            return (count + (unit - t[count])) as isize;
        }
        t[..count].partition_point(|&top| top <= unit) as isize - 1
    }

    // MARK: Building

    pub fn build(&mut self, doc: &DiffDocument, mode: Mode, folds: Vec<Fold>) {
        self.needs_layout = false;
        self.built = true;
        self.side_by_side = mode == Mode::SideBySide;
        self.folds = folds;
        fn prefix(heights: impl Iterator<Item = usize>) -> Vec<usize> {
            let mut result = vec![0];
            let mut sum = 0;
            for h in heights {
                sum += h;
                result.push(sum);
            }
            result
        }
        let folds = &self.folds;
        let folded = |mut heights: Vec<usize>, pane: usize| {
            for fold in folds {
                let rows = fold.rows[pane].start.min(heights.len())..fold.rows[pane].end.min(heights.len());
                for row in rows.clone() {
                    heights[row] = usize::from(row == rows.start);
                }
            }
            heights
        };
        match mode {
            Mode::Single => {
                let right = prefix(folded((0..doc.right.len()).map(|l| self.rows(Side::Right, l)).collect(), 1).into_iter());
                self.total = right.last().copied().unwrap_or(0);
                self.tops = [vec![0], right];
                self.segment_starts = vec![0];
                self.hunk_segments.clear();
            }
            Mode::Unified => {
                let heights = doc.unified_rows().iter().map(|r| match r.kind {
                    RowKind::Removed => self.rows(Side::Left, r.left.unwrap_or(0) as usize),
                    _ => self.rows(Side::Right, r.right.unwrap_or(0) as usize),
                });
                let rows = prefix(folded(heights.collect(), 1).into_iter());
                self.total = rows.last().copied().unwrap_or(0);
                self.tops = [vec![0], rows];
                self.segment_starts = vec![0];
                self.hunk_segments.clear();
            }
            Mode::SideBySide => {
                let mut left: Vec<usize> = (0..doc.left.len()).map(|l| self.rows(Side::Left, l)).collect();
                let mut right: Vec<usize> = (0..doc.right.len()).map(|l| self.rows(Side::Right, l)).collect();
                for s in doc.segments().iter().filter(|s| s.hunk.is_none()) {
                    for k in 0..s.left_count.min(s.right_count) {
                        let (l, r) = (s.left_start + k, s.right_start + k);
                        if l >= left.len() || r >= right.len() {
                            break;
                        }
                        let height = left[l].max(right[r]);
                        left[l] = height;
                        right[r] = height;
                    }
                }
                self.tops = [prefix(folded(left, 0).into_iter()), prefix(folded(right, 1).into_iter())];
                let mut hunk_segments = vec![0; doc.hunks().len()];
                let mut starts = Vec::with_capacity(doc.segments().len() + 1);
                let mut v = 0;
                for (index, s) in doc.segments().iter().enumerate() {
                    starts.push(v);
                    if let Some(slot) = s.hunk.and_then(|h| hunk_segments.get_mut(h)) {
                        *slot = index;
                    }
                    let left = self.top(Side::Left, s.left_start + s.left_count) - self.top(Side::Left, s.left_start);
                    let right = self.top(Side::Right, s.right_start + s.right_count) - self.top(Side::Right, s.right_start);
                    v += left.max(right);
                }
                starts.push(v);
                self.segment_starts = starts;
                self.hunk_segments = hunk_segments;
                self.total = v;
            }
        }
    }

    // MARK: Folds

    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    /// The fold a row of a pane is in, if it is in one.
    pub fn fold(&self, pane: Side, row: usize) -> Option<usize> {
        let p = self.pane_index(pane);
        let i = self.folds.partition_point(|f| f.rows[p].end <= row);
        self.folds.get(i).filter(|f| f.rows[p].contains(&row)).map(|_| i)
    }

    /// Whether a row of a pane is folded away: its text is not drawn (its fold's bar is, on the fold's first row).
    pub fn is_folded(&self, pane: Side, row: usize) -> bool {
        self.fold(pane, row).is_some()
    }

    /// The fold whose bar is on a row of a pane, if one is.
    pub fn fold_bar(&self, pane: Side, row: usize) -> Option<usize> {
        self.fold(pane, row).filter(|&i| self.folds[i].rows[self.pane_index(pane)].start == row)
    }

    /// The rows of a pane a fold takes.
    pub fn fold_rows(&self, index: usize, pane: Side) -> Range<usize> {
        self.folds[index].rows[self.pane_index(pane)].clone()
    }

    /// The fold that holds a line of the right side, if one does.
    pub fn fold_of_right_line(&self, line: usize) -> Option<usize> {
        let i = self.folds.partition_point(|f| f.lines.end <= line);
        self.folds.get(i).filter(|f| f.lines.contains(&line)).map(|_| i)
    }

    // MARK: Side-by-side scroll mapping

    /// The segment a unit of the scroll space falls in.
    fn segment_at_unit(&self, v: f64) -> usize {
        let count = self.segment_starts.len().saturating_sub(1);
        self.segment_starts[..count].partition_point(|&s| s as f64 <= v).saturating_sub(1)
    }

    fn matches(&self, doc: &DiffDocument) -> bool {
        !doc.segments().is_empty() && self.segment_starts.len() == doc.segments().len() + 1
    }

    /// Fractional unit positions in each pane for a unit of the scroll space (as `DiffDocument::pane_positions`).
    pub fn pane_positions(&self, doc: &DiffDocument, v: f64) -> (f64, f64) {
        if !self.matches(doc) {
            return (0.0, 0.0);
        }
        let i = self.segment_at_unit(v);
        let s = &doc.segments()[i];
        let start = self.segment_starts[i];
        let span = self.segment_starts[i + 1] - start;
        let t = if span > 0 { ((v - start as f64) / span as f64).clamp(0.0, 1.0) } else { 0.0 };
        let (l0, l1) = (self.top(Side::Left, s.left_start), self.top(Side::Left, s.left_start + s.left_count));
        let (r0, r1) = (self.top(Side::Right, s.right_start), self.top(Side::Right, s.right_start + s.right_count));
        (l0 as f64 + t * (l1 - l0) as f64, r0 as f64 + t * (r1 - r0) as f64)
    }

    /// The unit of the scroll space that a row of the scroll space without wrapping (a virtual line side by side,
    /// a row otherwise) has moved to.
    pub fn unit_for_row(&self, doc: &DiffDocument, row: f64) -> f64 {
        let row = row.max(0.0);
        if !self.side_by_side {
            let r = row.floor() as usize;
            let (a, b) = (self.top(Side::Right, r), self.top(Side::Right, r + 1));
            return a as f64 + (row - r as f64) * (b - a) as f64;
        }
        if !self.matches(doc) {
            return 0.0;
        }
        let segments = doc.segments();
        let i = segments.partition_point(|s| s.virtual_start as f64 <= row).saturating_sub(1);
        let s = &segments[i];
        let t = if s.span() > 0 { ((row - s.virtual_start as f64) / s.span() as f64).clamp(0.0, 1.0) } else { 0.0 };
        self.segment_starts[i] as f64 + t * (self.segment_starts[i + 1] - self.segment_starts[i]) as f64
    }

    /// The other way: the row of the scroll space without wrapping at a unit.
    pub fn row_for_unit(&self, doc: &DiffDocument, v: f64) -> f64 {
        let v = v.max(0.0);
        if !self.side_by_side {
            let row = self.row_at_unit(Side::Right, v.floor() as isize).max(0) as usize;
            let (a, b) = (self.top(Side::Right, row), self.top(Side::Right, row + 1));
            return row as f64 + if b > a { ((v - a as f64) / (b - a) as f64).clamp(0.0, 1.0) } else { 0.0 };
        }
        if !self.matches(doc) {
            return 0.0;
        }
        let i = self.segment_at_unit(v);
        let s = &doc.segments()[i];
        let start = self.segment_starts[i];
        let span = self.segment_starts[i + 1] - start;
        let t = if span > 0 { ((v - start as f64) / span as f64).clamp(0.0, 1.0) } else { 0.0 };
        s.virtual_start as f64 + t * s.span() as f64
    }

    /// Where a hunk starts in the scroll space and how many units it spans there; `row` is where it starts without
    /// wrapping.
    pub fn hunk_units(&self, doc: &DiffDocument, index: usize, row: usize) -> (usize, usize) {
        if self.side_by_side {
            let Some(&s) = self.hunk_segments.get(index) else { return (0, 0) };
            if s + 1 >= self.segment_starts.len() {
                return (0, 0);
            }
            return (self.segment_starts[s], self.segment_starts[s + 1] - self.segment_starts[s]);
        }
        let Some(hunk) = doc.hunks().get(index) else { return (0, 0) };
        let start = self.top(Side::Right, row);
        (start, self.top(Side::Right, row + hunk.left_count + hunk.right_count) - start)
    }
}

// MARK: Breaking lines

fn is_space(c: u32) -> bool {
    c == 32 || c == 9
}

/// CJK characters and their punctuation, between which a line may break.
fn is_ideographic(c: u32) -> bool {
    (0x2E80..=0x9FFF).contains(&c)
        || (0xAC00..=0xD7AF).contains(&c)
        || (0xF900..=0xFAFF).contains(&c)
        || (0xFF00..=0xFFEF).contains(&c)
        || (0x20000..=0x3FFFF).contains(&c)
}

/// CJK marks that do not start a row (closing ones, small kana) and that do not end one (opening ones).
const NO_START: &str = "，。、；：？！）」』】》〉〕｝］’”…‥・ーゝゞ々〻ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ％";
const NO_END: &str = "（「『【《〈〔｛［‘“";

fn is_in(set: &str, c: u32) -> bool {
    c >= 0x2000 && set.chars().any(|s| s as u32 == c)
}

/// How far the rows after a line's first are indented: as far as the line itself is, so wrapped code keeps its
/// shape, unless that would leave them less than half the width.
pub(super) fn indent_of(text: &str, width: f32, char_width: f32) -> f32 {
    let mut columns = 0;
    for b in text.bytes() {
        match b {
            b' ' => columns += 1,
            b'\t' => columns += 4 - columns % 4,
            _ => break,
        }
    }
    let indent = columns as f32 * char_width;
    if indent <= width / 2.0 {
        indent
    } else {
        0.0
    }
}

/// How far a tab `x` from the start of its row goes: to the next stop, with stops every `interval`.
pub(super) fn tab_advance(x: f32, interval: f32) -> f32 {
    ((x / interval + 0.001).floor() + 1.0) * interval - x
}

/// Where a line breaks to fit `width`: after the spaces that end a row, else at the last place on the row where a
/// line may break (after a space, or beside a CJK character), else between two characters. A CJK mark that may not
/// start a row takes the character before it along, and one that may not end a row moves down. Rows after the
/// first are `indent` narrower. Empty when the line fits. Assumes left-to-right text, as code nearly always is.
///
/// The line is `count` characters (as the user sees them); `ch` gives the first code point of each, and `advance`
/// how far one goes when it starts `x` from the start of its row (only a tab's depends on that, each row being laid
/// out on its own). The breaks are character indices.
pub(super) fn breaks(count: usize, width: f32, indent: f32, ch: impl Fn(usize) -> u32, advance: impl Fn(usize, f32) -> f32) -> Vec<usize> {
    let mut result = Vec::new();
    if count < 2 || width <= 0.0 {
        return result;
    }
    let may_break = |i: usize| is_space(ch(i - 1)) || is_ideographic(ch(i - 1)) || is_ideographic(ch(i));
    let mut start = 0;
    // The last place on the row where it may break; none while not past `start`.
    let mut last = 0;
    let mut i = 0;
    let mut x = 0.0f32;
    while i < count {
        let w = advance(i, x);
        if i > start {
            let limit = if start == 0 { width } else { width - indent };
            if x + w > limit {
                // This character runs past the edge: the row ends before it, or where it last may end.
                let mut b = i;
                if is_space(ch(i)) {
                    // Spaces at the break hang off the end of the row rather than start the next.
                    while b < count && is_space(ch(b)) {
                        b += 1;
                    }
                    if b >= count {
                        break;
                    }
                } else if !may_break(i) && last > start {
                    b = last;
                }
                for _ in 0..3 {
                    if !(is_in(NO_START, ch(b)) || is_in(NO_END, ch(b - 1))) {
                        break;
                    }
                    let p = b - 1;
                    if p <= start || is_space(ch(p)) {
                        break;
                    }
                    b = p;
                }
                result.push(b);
                if result.len() >= 20_000 {
                    break;
                }
                start = b;
                last = 0;
                i = b;
                x = 0.0;
                continue;
            }
            if may_break(i) {
                last = i;
            }
        }
        x += w;
        i += 1;
    }
    result
}

fn boxed(breaks: Vec<u32>) -> Breaks {
    (!breaks.is_empty()).then(|| breaks.into_boxed_slice())
}

/// Breaks of a line of printable ASCII and tabs, whose characters are all `cell` wide.
pub(super) fn ascii_breaks(text: &[u8], width: f32, indent: f32, cell: f32, tab_interval: f32) -> Breaks {
    let found = breaks(text.len(), width, indent, |i| text[i] as u32, |i, x| if text[i] == b'\t' { tab_advance(x, tab_interval) } else { cell });
    boxed(found.into_iter().map(|b| b as u32).collect())
}

/// Breaks of any other line, from where its characters start when laid out (see `Measure`).
pub(super) fn measured_breaks(text: &str, measure: &[(u32, f32)], width: f32, indent: f32, tab_interval: f32) -> Breaks {
    let count = measure.len().saturating_sub(1);
    let ch = |i: usize| text[measure[i].0 as usize..].chars().next().map_or(32, |c| c as u32);
    let advance = |i: usize, x: f32| {
        if text.as_bytes()[measure[i].0 as usize] == b'\t' {
            tab_advance(x, tab_interval)
        } else {
            (measure[i + 1].1 - measure[i].1).max(0.0)
        }
    };
    let found = breaks(count, width, indent, ch, advance);
    boxed(found.into_iter().map(|b| measure[b].0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{Hunk, TextBuffer};

    /// Breaks with every character one unit wide, CJK ones two, and tab stops every four.
    fn wrap(text: &str, width: f32, indent: f32) -> Vec<usize> {
        let chars: Vec<char> = text.chars().collect();
        breaks(
            chars.len(),
            width,
            indent,
            |i| chars[i] as u32,
            |i, x| {
                if chars[i] == '\t' {
                    tab_advance(x, 4.0)
                } else if chars[i] as u32 >= 0x2E80 {
                    2.0
                } else {
                    1.0
                }
            },
        )
    }

    #[test]
    fn fits() {
        assert!(wrap("short line", 20.0, 0.0).is_empty());
        assert!(wrap("exactly ten", 11.0, 0.0).is_empty());
    }

    #[test]
    fn spaces_hang_at_the_end_of_a_row() {
        assert_eq!(wrap("hello world again", 11.0, 0.0), vec![12]);
        assert_eq!(wrap("hello world   again", 11.0, 0.0), vec![14]);
        assert_eq!(wrap("hello worl again", 10.0, 0.0), vec![11]);
    }

    #[test]
    fn a_word_moves_down_whole() {
        assert_eq!(wrap("ab cdefgh", 6.0, 0.0), vec![3]);
    }

    #[test]
    fn a_long_word_breaks_anywhere() {
        assert_eq!(wrap("abcdefghij", 4.0, 0.0), vec![4, 8]);
    }

    #[test]
    fn cjk_breaks_between_characters() {
        assert_eq!(wrap("中文中文中文", 4.0, 0.0), vec![2, 4]);
        assert_eq!(wrap("ab中文", 5.0, 0.0), vec![3]);
    }

    #[test]
    fn closing_marks_do_not_start_a_row() {
        assert_eq!(wrap("中文中，文", 6.0, 0.0), vec![2]);
        assert_eq!(wrap("中文。」文", 6.0, 0.0), vec![1, 4]);
    }

    #[test]
    fn opening_marks_do_not_end_a_row() {
        assert_eq!(wrap("中文（中文", 6.0, 0.0), vec![2]);
    }

    #[test]
    fn later_rows_are_indented() {
        let text = "    aaaa bbbb cccc dddd eeee";
        assert_eq!(wrap(text, 14.0, 0.0), vec![14]);
        assert_eq!(wrap(text, 14.0, 4.0), vec![14, 24]);
    }

    #[test]
    fn tabs_go_to_the_next_stop_of_their_row() {
        assert_eq!(tab_advance(0.0, 4.0), 4.0);
        assert_eq!(tab_advance(1.0, 4.0), 3.0);
        assert_eq!(tab_advance(4.0, 4.0), 4.0);
        // "\tab\tcd": 4 + 2 + 2 + 2 = 10 wide.
        assert!(wrap("\tab\tcd", 10.0, 0.0).is_empty());
        assert_eq!(wrap("\tab\tcd", 9.0, 0.0), vec![4]);
    }

    #[test]
    fn indent_rule() {
        assert_eq!(indent_of("    x", 100.0, 1.0), 4.0);
        assert_eq!(indent_of("\t  x", 100.0, 1.0), 6.0);
        assert_eq!(indent_of("          x", 16.0, 1.0), 0.0);
        assert_eq!(indent_of("x", 100.0, 1.0), 0.0);
    }

    #[test]
    fn ascii_and_measured_lines_agree() {
        let text = "fn main() { let answer = compute(1, 2, 3) + compute(4, 5, 6); }";
        let measure: Vec<(u32, f32)> = (0..=text.len()).map(|i| (i as u32, i as f32 * 2.0)).collect();
        let a = ascii_breaks(text.as_bytes(), 40.0, 4.0, 2.0, 8.0);
        let m = measured_breaks(text, &measure, 40.0, 4.0, 8.0);
        assert!(a.is_some());
        assert_eq!(a, m);
    }

    #[test]
    fn measured_breaks_are_byte_offsets() {
        let text = "中文中文";
        let measure: Vec<(u32, f32)> = (0..=4).map(|i| ((i * 3) as u32, i as f32 * 2.0)).collect();
        assert_eq!(measured_breaks(text, &measure, 4.0, 0.0, 8.0).as_deref(), Some(&[6u32][..]));
    }

    fn doc(left: usize, right: usize, hunks: Vec<Hunk>) -> DiffDocument {
        let lines = |n: usize| TextBuffer::new((0..n).map(|i| format!("line {i}")).collect());
        DiffDocument::new(lines(left), lines(right), hunks, &crate::core::syntax::PLAIN)
    }

    fn layout(doc: &DiffDocument, mode: Mode, left: &[usize], right: &[usize]) -> WrapLayout {
        let mut w = WrapLayout::default();
        let breaks = |rows: &[usize], count: usize| -> Vec<Breaks> {
            (0..count)
                .map(|l| {
                    let n = rows.get(l).copied().unwrap_or(1);
                    boxed((1..n as u32).collect())
                })
                .collect()
        };
        w.breaks = [breaks(left, doc.left.len()), breaks(right, doc.right.len())];
        w.build(doc, mode, Vec::new());
        w
    }

    #[test]
    fn side_by_side_pairs_unchanged_lines() {
        // Lines 0–1 unchanged, line 2 changed (left 2 → right 2..4), line 3 unchanged.
        let d = doc(4, 5, vec![Hunk::lines(2, 1, 2, 2)]);
        let w = layout(&d, Mode::SideBySide, &[1, 3, 1, 1], &[2, 1, 1, 4, 1]);
        // Unchanged pairs take the taller line: 2, 3; the change spans the taller side (left 1, right 1 + 4).
        assert_eq!((0..=4).map(|r| w.top(Side::Left, r)).collect::<Vec<_>>(), vec![0, 2, 5, 6, 7]);
        assert_eq!((0..=5).map(|r| w.top(Side::Right, r)).collect::<Vec<_>>(), vec![0, 2, 5, 6, 10, 11]);
        assert_eq!(w.total, 11);
        assert_eq!(w.hunk_units(&d, 0, 2), (5, 5));
        // Halfway through the change, the left pane is halfway through its one line.
        let (l, r) = w.pane_positions(&d, 7.5);
        assert!((l - 5.5).abs() < 1e-9 && (r - 7.5).abs() < 1e-9);
        // A quarter into the change's two virtual lines is a quarter into its five units.
        assert!((w.unit_for_row(&d, 2.5) - 6.25).abs() < 1e-9);
        assert!((w.row_for_unit(&d, 6.25) - 2.5).abs() < 1e-9);
    }

    #[test]
    fn rows_at_units() {
        let d = doc(0, 3, Vec::new()).plain_file();
        let w = layout(&d, Mode::Single, &[], &[2, 1, 2]);
        let rows: Vec<isize> = (-1..8).map(|u| w.row_at_unit(Side::Right, u)).collect();
        assert_eq!(rows, vec![-1, 0, 0, 1, 2, 2, 3, 4, 5]);
        assert_eq!(w.pane_total(Side::Right), 5);
        assert!((w.row_for_unit(&d, 1.0) - 0.5).abs() < 1e-9);
        assert!((w.unit_for_row(&d, 1.0) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn unified_rows_take_their_side() {
        let d = doc(3, 3, vec![Hunk::lines(1, 1, 1, 1)]);
        // Rows: context 0, removed left 1, added right 1, context 2.
        let w = layout(&d, Mode::Unified, &[1, 3, 1], &[1, 2, 1]);
        assert_eq!((0..=4).map(|r| w.top(Side::Right, r)).collect::<Vec<_>>(), vec![0, 1, 4, 6, 7]);
        assert_eq!(w.hunk_units(&d, 0, 1), (1, 5));
    }

    #[test]
    fn edits_break_again_only_what_they_rewrote() {
        let d = doc(3, 3, Vec::new());
        let mut w = layout(&d, Mode::SideBySide, &[], &[1, 2, 1]);
        w.note_edits(Side::Right, &[LineEdit { start: 1, removed: 1, inserted: 2 }]);
        assert_eq!(w.breaks[1].len(), 4);
        assert_eq!(w.dirty, [None, Some(1..3)]);
        assert!(w.needs_layout);
        // A second edit before the first was taken in: everything again.
        w.note_edits(Side::Right, &[LineEdit { start: 0, removed: 1, inserted: 1 }]);
        assert!(w.breaks[1].is_empty());
        assert_eq!(w.dirty, [None, None]);
    }

    #[test]
    fn spans_and_subs() {
        let d = doc(0, 1, Vec::new()).plain_file();
        let mut w = WrapLayout::default();
        w.breaks[1] = vec![Some(vec![4, 9].into_boxed_slice())];
        w.build(&d, Mode::Single, Vec::new());
        assert_eq!(w.rows(Side::Right, 0), 3);
        assert_eq!(w.span(Side::Right, 0, 0), 0..4);
        assert_eq!(w.span(Side::Right, 0, 1), 4..9);
        assert_eq!(w.span(Side::Right, 0, 2), 9..usize::MAX);
        assert_eq!(w.sub(Side::Right, 0, 3), 0);
        assert_eq!(w.sub(Side::Right, 0, 4), 1);
        assert_eq!(w.sub(Side::Right, 0, 12), 2);
        assert_eq!(w.span(Side::Right, 5, 0), 0..usize::MAX);
    }

    #[test]
    fn a_fold_takes_one_row() {
        let doc = doc(100, 101, vec![Hunk::lines(40, 1, 40, 2)]);
        let mut w = WrapLayout::default();
        let folds = super::super::fold::folds(&doc, Mode::SideBySide, 3, &[]);
        w.build(&doc, Mode::SideBySide, folds);
        // Left: a bar, 3 + 1 + 3 lines, a bar. Right: a bar, 3 + 2 + 3 lines, a bar.
        assert_eq!((w.pane_total(Side::Left), w.pane_total(Side::Right), w.total), (9, 10, 10));
        assert_eq!((w.top(Side::Right, 0), w.top(Side::Right, 36), w.top(Side::Right, 37), w.top(Side::Right, 45)), (0, 1, 1, 9));
        assert_eq!((w.row_at_unit(Side::Right, 0), w.row_at_unit(Side::Right, 1), w.row_at_unit(Side::Right, 9)), (0, 37, 45));
        assert_eq!((w.fold_bar(Side::Right, 0), w.fold_bar(Side::Right, 5), w.fold(Side::Right, 5), w.fold(Side::Right, 37)), (Some(0), None, Some(0), None));
        assert_eq!(w.fold_bar(Side::Left, 44), Some(1));
        assert_eq!((w.fold_of_right_line(100), w.fold_of_right_line(44)), (Some(1), None));
        // Unchanged code stays level across the divider: both sides' second bars are at the same height.
        assert_eq!(w.pane_positions(&doc, 9.0), (8.0, 9.0));
    }
}
