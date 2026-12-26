//! Folding unchanged code (#22): which runs of unchanged lines fold away, so that only the changes and a few lines
//! around them show, and how the lines unfolded by hand move with edits. Blocks of code folded by hand (#114) fold
//! the same way, joined with unchanged code they overlap.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::Range;

use super::Mode;
use crate::core::code_blocks::{self, BlockKey, CodeBlock};
use crate::core::diff::{Content, DiffDocument, HunkKind, RowKind, Segment, Side};
use crate::core::text_editing::LineEdit;

/// A run of unchanged lines folded away; or blocks of code folded by hand, alone or with unchanged code they overlap.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fold {
    /// The rows it takes in each pane (left, right): the lines of that side side by side, and the same rows of the
    /// unified view in both otherwise.
    pub rows: [Range<usize>; 2],
    /// The lines of the right side it holds.
    pub lines: Range<usize>,
    /// What it is made of once blocks of code are folded by hand: each block, and each run of unchanged code, with
    /// the rows and lines it takes. Empty for a run of unchanged code alone.
    pub parts: Vec<Part>,
    /// The kind of change among the lines it hides, if it hides any: its bar takes that change's colour.
    pub change: Option<HunkKind>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub rows: [Range<usize>; 2],
    pub lines: Range<usize>,
    /// The block of code it is; None for a run of unchanged code.
    pub block: Option<BlockKey>,
}

impl Fold {
    /// Whether it holds a block of code folded by hand, so that its bar says how many lines it holds, not that they
    /// are unchanged.
    pub fn holds_blocks(&self) -> bool {
        self.parts.iter().any(|p| p.block.is_some())
    }

    /// The parts no other part takes in: what its bar opens, leaving blocks folded inside them folded. Parts that
    /// hide the same rows (a block folded on both sides, say) are all outer, so that the bar always opens something.
    pub fn outer_parts(&self) -> Vec<Part> {
        let mut ordered: Vec<&Part> = self.parts.iter().collect();
        ordered.sort_by_key(|p| (p.rows[1].start, Reverse(p.rows[1].end), p.rows[0].start, Reverse(p.rows[0].end)));
        let mut outer: Vec<Part> = Vec::new();
        for part in ordered {
            let inside = outer.iter().any(|o| {
                o.rows != part.rows && (0..2).all(|i| o.rows[i].start <= part.rows[i].start && part.rows[i].end <= o.rows[i].end)
            });
            if !inside {
                outer.push(part.clone());
            }
        }
        outer
    }
}

/// Fewer lines than this are left unfolded: the bar would take nearly the room they do.
pub const LEAST: usize = 2;

/// The folds for a document: unchanged runs, less `context` lines next to each change, that hold no line of
/// `expanded` (lines of the right side unfolded by hand). A file without changes folds whole.
pub fn folds(doc: &DiffDocument, mode: Mode, context: usize, expanded: &[Range<usize>]) -> Vec<Fold> {
    // Where only some of the lines are here (#206), those far from a change are left out already.
    if !matches!(doc.content, Content::Text) || doc.is_plain_file || doc.right.numbers().is_some() {
        return Vec::new();
    }
    let mut folds = Vec::new();
    let mut add = |rows: [Range<usize>; 2], lines: Range<usize>| {
        if lines.len() >= LEAST && !expanded.iter().any(|e| e.start < lines.end && lines.start < e.end) {
            folds.push(Fold { rows, lines, ..Default::default() });
        }
    };
    match mode {
        Mode::Single => {}
        Mode::SideBySide => {
            let segments = doc.segments();
            for (index, s) in segments.iter().enumerate().filter(|(_, s)| s.hunk.is_none()) {
                let count = s.left_count.min(s.right_count);
                let lead = if index > 0 { context } else { 0 };
                let trail = if index + 1 < segments.len() { context } else { 0 };
                if count < lead + trail + LEAST {
                    continue;
                }
                let left = s.left_start + lead..s.left_start + count - trail;
                let right = s.right_start + lead..s.right_start + count - trail;
                add([left, right.clone()], right);
            }
        }
        Mode::Unified => {
            let rows = doc.unified_rows();
            let mut start = 0;
            while start < rows.len() {
                if rows[start].kind != RowKind::Context {
                    start += 1;
                    continue;
                }
                let mut end = start;
                while end < rows.len() && rows[end].kind == RowKind::Context {
                    end += 1;
                }
                let lead = if start > 0 { context } else { 0 };
                let trail = if end < rows.len() { context } else { 0 };
                if end - start >= lead + trail + LEAST {
                    let range = start + lead..end - trail;
                    let first = rows[range.start].right.unwrap_or(0) as usize;
                    let last = rows[range.end - 1].right.unwrap_or(0) as usize;
                    add([range.clone(), range], first..last + 1);
                }
                start = end;
            }
        }
    }
    folds
}

/// The blocks of code folded by hand (#114) as parts of folds: the lines each hides, and side by side the other side's
/// lines alongside them, so that the two sides stay level. A block that is not there any more is left out.
pub fn block_parts<'a>(doc: &DiffDocument, mode: Mode, folded: &HashSet<BlockKey>, blocks: impl Fn(Side) -> &'a [CodeBlock]) -> Vec<Part> {
    if !matches!(doc.content, Content::Text) || folded.is_empty() {
        return Vec::new();
    }
    let mut keys: Vec<BlockKey> = folded.iter().copied().filter(|k| mode != Mode::Single || k.side == Side::Right).collect();
    keys.sort_by_key(|k| (k.side as usize, k.header));
    let mut parts = Vec::new();
    for key in keys {
        let Some(block) = code_blocks::starting_at(blocks(key.side), key.header) else { continue };
        let hidden = block.hidden.clone();
        match mode {
            Mode::Single => parts.push(Part { rows: [hidden.clone(), hidden.clone()], lines: hidden, block: Some(key) }),
            Mode::SideBySide => {
                // The other side's lines from the one after the header's to the one alongside the line after the block.
                let start = other_line(block.header, 1, key.side, doc);
                let end = other_line(hidden.end, 0, key.side, doc).max(start);
                let mut rows = [hidden.clone(), hidden];
                rows[1 - key.side as usize] = start..end;
                parts.push(Part { lines: rows[1].clone(), rows, block: Some(key) });
            }
            Mode::Unified => {
                // The rows after the header's, up to the row of the line after the block, the other side's among them.
                let first = doc.unified_row_of_line(block.header, key.side) + 1;
                let end = if hidden.end < doc.buffer(key.side).len() { doc.unified_row_of_line(hidden.end, key.side) } else { doc.unified_rows().len() };
                let rows = first..end.max(first);
                let lines = right_line_at_row(rows.start, doc)..right_line_at_row(rows.end, doc);
                parts.push(Part { rows: [rows.clone(), rows], lines, block: Some(key) });
            }
        }
    }
    parts
}

/// Runs of unchanged code (#22) and blocks of code folded by hand (#114) as the folds rows are laid out with: in
/// order, with those that overlap joined into one.
pub fn merged(unchanged: Vec<Fold>, blocks: Vec<Part>, doc: &DiffDocument, mode: Mode) -> Vec<Fold> {
    if blocks.is_empty() {
        return unchanged;
    }
    let mut parts: Vec<Part> = unchanged.into_iter().map(|f| Part { rows: f.rows, lines: f.lines, block: None }).chain(blocks).collect();
    parts.sort_by_key(|p| (p.rows[1].start, p.rows[0].start));
    let overlap = |a: &Fold, rows: &[Range<usize>; 2]| (0..2).any(|i| rows[i].start < a.rows[i].end);
    fn join(a: &mut Fold, rows: &[Range<usize>; 2], lines: &Range<usize>, parts: Vec<Part>) {
        for (mine, theirs) in a.rows.iter_mut().zip(rows) {
            *mine = mine.start.min(theirs.start)..mine.end.max(theirs.end);
        }
        a.lines = a.lines.start.min(lines.start)..a.lines.end.max(lines.end);
        a.parts.extend(parts);
    }
    let mut folds: Vec<Fold> = Vec::new();
    for part in parts {
        if let Some(mut last) = folds.pop() {
            if overlap(&last, &part.rows) {
                let (rows, lines) = (part.rows.clone(), part.lines.clone());
                join(&mut last, &rows, &lines, vec![part]);
                // Grown back over the fold before it on one side, it takes that one in too.
                while folds.last().is_some_and(|before| overlap(before, &last.rows)) {
                    let mut joined = folds.pop().unwrap_or_default();
                    join(&mut joined, &last.rows, &last.lines, last.parts);
                    last = joined;
                }
                folds.push(last);
                continue;
            }
            folds.push(last);
        }
        folds.push(Fold { rows: part.rows.clone(), lines: part.lines.clone(), parts: vec![part], change: None });
    }
    for fold in folds.iter_mut().filter(|f| f.holds_blocks()) {
        fold.change = change_in(&fold.rows, doc, mode);
    }
    folds
}

/// The kind of change among rows, if they hold any: one kind, or a mixture, which counts as modified.
fn change_in(rows: &[Range<usize>; 2], doc: &DiffDocument, mode: Mode) -> Option<HunkKind> {
    let mut kinds: Vec<HunkKind> = Vec::new();
    let mut add = |kind: HunkKind| {
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    };
    // Ranges with no lines share none.
    let overlap = |a: Range<usize>, b: &Range<usize>| !a.is_empty() && !b.is_empty() && a.start < b.end && b.start < a.end;
    match mode {
        Mode::Single => return None,
        Mode::SideBySide => {
            for hunk in doc.hunks() {
                if overlap(hunk.left_start..hunk.left_end(), &rows[0]) || overlap(hunk.right_start..hunk.right_end(), &rows[1]) {
                    add(hunk.kind());
                }
            }
        }
        Mode::Unified => {
            let data = doc.unified_rows();
            for r in &data[rows[1].start.min(data.len())..rows[1].end.min(data.len())] {
                if let Some(hunk) = r.hunk.filter(|_| r.kind != RowKind::Context).and_then(|h| doc.hunks().get(h as usize)) {
                    add(hunk.kind());
                }
            }
        }
    }
    match kinds.as_slice() {
        [] => None,
        [one] => Some(*one),
        _ => Some(HunkKind::Modified),
    }
}

/// The line of the other side `plus` lines on from the one alongside `line` of `side`: the same line where both sides
/// agree, and in a change as far into the other side's lines as it has; past the end, the other side's line count.
fn other_line(line: usize, plus: usize, side: Side, doc: &DiffDocument) -> usize {
    let left = side == Side::Left;
    let other = doc.buffer(if left { Side::Right } else { Side::Left }).len();
    let segments = doc.segments();
    if line >= doc.buffer(side).len() || segments.is_empty() {
        return other;
    }
    let start = |s: &Segment, left: bool| if left { s.left_start } else { s.right_start };
    // The last segment that starts at or before the line, which holds it.
    let s = &segments[segments.partition_point(|s| start(s, left) <= line).saturating_sub(1)];
    let count = if left { s.right_count } else { s.left_count };
    other.min(start(s, !left) + (line + plus).saturating_sub(start(s, left)).min(count))
}

/// The first line of the right side at or after a row of the unified view; past the last, the line count.
fn right_line_at_row(row: usize, doc: &DiffDocument) -> usize {
    doc.unified_rows().get(row..).and_then(|rest| rest.iter().find_map(|r| r.right)).map_or(doc.right.len(), |line| line as usize)
}

/// A range of lines of the right side, after an edit of them.
pub fn shift(range: &Range<usize>, edit: &LineEdit) -> Range<usize> {
    let end = edit.start + edit.removed;
    let map = |line: usize, upper: bool| {
        if line <= edit.start {
            line
        } else if line >= end {
            line + edit.inserted - edit.removed
        } else if upper {
            edit.start + edit.inserted
        } else {
            edit.start
        }
    };
    let lower = map(range.start, false);
    lower..map(range.end, true).max(lower)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{Hunk, TextBuffer};

    fn doc(left: usize, right: usize, hunks: Vec<Hunk>) -> DiffDocument {
        let lines = |n: usize, side: &str| TextBuffer::new((0..n).map(|i| format!("{side} {i}")).collect());
        DiffDocument::new(lines(left, "old"), lines(right, "new"), hunks, &crate::core::syntax::PLAIN)
    }

    /// 100 lines on the left, 101 on the right: line 40 became two lines.
    fn one_change() -> DiffDocument {
        doc(100, 101, vec![Hunk::lines(40, 1, 40, 2)])
    }

    fn lines(folds: &[Fold]) -> Vec<Range<usize>> {
        folds.iter().map(|f| f.lines.clone()).collect()
    }

    #[test]
    fn unchanged_runs_fold_leaving_context_around_the_changes() {
        let folds = folds(&one_change(), Mode::SideBySide, 3, &[]);
        assert_eq!(
            folds,
            vec![
                Fold { rows: [0..37, 0..37], lines: 0..37, ..Default::default() },
                Fold { rows: [44..100, 45..101], lines: 45..101, ..Default::default() }
            ]
        );
        assert_eq!(lines(&super::folds(&one_change(), Mode::SideBySide, 0, &[])), vec![0..40, 42..101]);
    }

    /// Only the lines near its changes are there (#206).
    #[test]
    fn what_a_turn_of_codexs_changed_does_not_fold() {
        let mut file = crate::core::patched_file::PatchedFile::default();
        assert!(file.apply("@@ -10,5 +10,6 @@\n a\n b\n c\n d\n+e\n f\n"));
        let none = String::new;
        let turn = crate::core::codex_records::Turn { id: none(), prompt: none(), date: 0, comparison: file.comparison(), is_new: false, is_gone: false, folder: None };
        let request = crate::core::diff::DiffRequest {
            root: std::path::PathBuf::new(),
            path: "a.txt".into(),
            old_path: None,
            kind: None,
            source: crate::core::diff::Source::Turn(std::sync::Arc::new(turn)),
            ignore_whitespace: false,
            index_version: None,
        };
        let doc = crate::core::diff::load(&request);
        assert_eq!(doc.hunks().len(), 1);
        assert!(folds(&doc, Mode::SideBySide, 0, &[]).is_empty() && folds(&doc, Mode::Unified, 0, &[]).is_empty());
    }

    #[test]
    fn short_runs_stay_unfolded() {
        let seven = doc(30, 30, vec![Hunk::lines(10, 1, 10, 1), Hunk::lines(18, 1, 18, 1)]);
        assert_eq!(lines(&folds(&seven, Mode::SideBySide, 3, &[])), vec![0..7, 22..30]);
        let eight = doc(30, 30, vec![Hunk::lines(10, 1, 10, 1), Hunk::lines(19, 1, 19, 1)]);
        assert_eq!(lines(&folds(&eight, Mode::SideBySide, 3, &[])), vec![0..7, 14..16, 23..30]);
    }

    #[test]
    fn unfolded_lines_stay_unfolded() {
        assert_eq!(lines(&folds(&one_change(), Mode::SideBySide, 3, std::slice::from_ref(&(50..51)))), vec![0..37]);
    }

    #[test]
    fn unified_rows_fold() {
        let folds = folds(&one_change(), Mode::Unified, 3, &[]);
        assert_eq!(
            folds,
            vec![
                Fold { rows: [0..37, 0..37], lines: 0..37, ..Default::default() },
                Fold { rows: [46..102, 46..102], lines: 45..101, ..Default::default() }
            ]
        );
        assert!(super::folds(&one_change(), Mode::Single, 3, &[]).is_empty());
    }

    #[test]
    fn a_file_without_changes_folds_whole() {
        assert_eq!(lines(&folds(&doc(10, 10, vec![]), Mode::SideBySide, 3, &[])), vec![0..10]);
        let plain = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new((0..10).map(|i| i.to_string()).collect()), vec![], &crate::core::syntax::PLAIN).plain_file();
        assert!(folds(&plain, Mode::SideBySide, 3, &[]).is_empty());
    }

    #[test]
    fn unfolded_ranges_move_with_edits() {
        let insert = LineEdit { start: 10, removed: 0, inserted: 2 };
        assert_eq!(shift(&(20..30), &insert), 22..32);
        assert_eq!(shift(&(0..5), &insert), 0..5);
        let remove = LineEdit { start: 12, removed: 4, inserted: 0 };
        assert_eq!(shift(&(10..20), &remove), 10..16);
        assert_eq!(shift(&(13..14), &remove), 12..12);
    }

    // Blocks of code folded by hand (#114), with the same texts as the Mac's CodeBlockTests.

    /// The old and new `total`: one line of the loop became two.
    const OLD: [&str; 8] = ["fun total(): Int {", "    var sum = 0", "    for (item in items) {", "        sum += item.price", "    }", "    return sum", "}", "fun count() = items.size"];
    const NEW: [&str; 9] = [
        "fun total(): Int {",
        "    var sum = 0",
        "    for (item in items) {",
        "        sum += item.price * item.quantity",
        "        log(sum)",
        "    }",
        "    return sum",
        "}",
        "fun count() = items.size",
    ];

    fn comparison(tail: &[String]) -> DiffDocument {
        let side = |lines: &[&str]| TextBuffer::new(lines.iter().map(|l| l.to_string()).chain(tail.iter().cloned()).collect());
        DiffDocument::new(side(&OLD), side(&NEW), vec![Hunk::lines(3, 1, 3, 2)], crate::core::syntax::detect("Cart.kt"))
    }

    fn key(side: Side, header: usize) -> BlockKey {
        BlockKey { side, header }
    }

    fn parts(doc: &DiffDocument, mode: Mode, keys: &[BlockKey]) -> Vec<Part> {
        let blocks = [code_blocks::find(doc.left.lines()), code_blocks::find(doc.right.lines())];
        block_parts(doc, mode, &keys.iter().copied().collect(), |side| &blocks[side as usize])
    }

    fn rows(folds: &[Fold]) -> Vec<[Range<usize>; 2]> {
        folds.iter().map(|f| f.rows.clone()).collect()
    }

    #[test]
    fn a_folded_block_keeps_both_sides_level() {
        let doc = comparison(&[]);
        let right = key(Side::Right, 0);
        // The new side's body, and alongside it the old side's: from the line after the first to the `}`.
        let block_parts = parts(&doc, Mode::SideBySide, &[right]);
        assert_eq!(block_parts, vec![Part { rows: [1..6, 1..7], lines: 1..7, block: Some(right) }]);
        let folds = merged(Vec::new(), block_parts, &doc, Mode::SideBySide);
        assert_eq!(rows(&folds), vec![[1..6, 1..7]]);
        assert_eq!(folds[0].change, Some(HunkKind::Modified), "the change inside colours the bar");
        let mut layout = super::super::wrap::WrapLayout::default();
        layout.build(&doc, Mode::SideBySide, folds);
        // Each side: its first line, the bar, its `}` and the next function.
        assert_eq!((layout.pane_total(Side::Left), layout.pane_total(Side::Right), layout.total), (4, 4, 4));
        assert_eq!((layout.fold_bar(Side::Left, 1), layout.fold_bar(Side::Right, 1)), (Some(0), Some(0)));
        assert_eq!((layout.top(Side::Left, 6), layout.top(Side::Right, 7)), (2, 2));
        let (left, right_position) = layout.pane_positions(&doc, 3.0);
        assert_eq!(left, right_position);
        // Folded on the old side too, the same rows: one fold of two parts, both of which its bar opens.
        let both = merged(Vec::new(), parts(&doc, Mode::SideBySide, &[right, key(Side::Left, 0)]), &doc, Mode::SideBySide);
        assert_eq!(rows(&both), vec![[1..6, 1..7]]);
        assert_eq!(both[0].outer_parts().len(), 2);
    }

    #[test]
    fn a_folded_block_in_the_other_views() {
        let doc = comparison(&[]);
        let right = key(Side::Right, 0);
        // Unified: the rows after the first line's, the removed line among them, up to the `}`'s.
        let unified = merged(Vec::new(), parts(&doc, Mode::Unified, &[right]), &doc, Mode::Unified);
        assert_eq!(rows(&unified), vec![[1..8, 1..8]]);
        assert_eq!(unified[0].lines, 1..7);
        assert_eq!(unified[0].change, Some(HunkKind::Modified));
        // A file on its own folds on its only side; the left side's blocks are not there.
        let plain = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(NEW.iter().map(|l| l.to_string()).collect()), vec![], crate::core::syntax::detect("Cart.kt")).plain_file();
        assert_eq!(parts(&plain, Mode::Single, &[right, key(Side::Left, 0)]), vec![Part { rows: [1..7, 1..7], lines: 1..7, block: Some(right) }]);
        // A block that is not there any more folds nothing.
        assert_eq!(parts(&plain, Mode::Single, &[key(Side::Right, 1)]), Vec::new());
    }

    #[test]
    fn a_block_joins_unchanged_code_around_it() {
        // Thirty unchanged lines after the change, with a function among them, fold away with three kept.
        let tail: Vec<String> = ["fun later() {", "    one()", "    two()", "}"].iter().map(|l| l.to_string()).chain((0..26).map(|i| format!("val v{i} = {i}"))).collect();
        let doc = comparison(&tail);
        let unchanged = folds(&doc, Mode::SideBySide, 3, &[]);
        assert_eq!(lines(&unchanged), vec![8..39]);
        let folds = merged(unchanged.clone(), parts(&doc, Mode::SideBySide, &[key(Side::Right, 9)]), &doc, Mode::SideBySide);
        assert_eq!(rows(&folds), vec![[7..38, 8..39]]);
        assert_eq!(folds[0].change, None);
        assert!(folds[0].holds_blocks());
        // Its bar opens the unchanged code and leaves the function folded inside it.
        assert_eq!(folds[0].outer_parts().iter().map(|p| p.block).collect::<Vec<_>>(), vec![None]);
        // Apart, they stay two folds.
        let total = merged(unchanged, parts(&doc, Mode::SideBySide, &[key(Side::Right, 0)]), &doc, Mode::SideBySide);
        assert_eq!(rows(&total), vec![[1..6, 1..7], [7..38, 8..39]]);
    }
}
