//! Folding unchanged code (#22): which runs of unchanged lines fold away, so that only the changes and a few lines
//! around them show, and how the lines unfolded by hand move with edits.

use std::ops::Range;

use super::Mode;
use crate::core::diff::{Content, DiffDocument, RowKind};
use crate::core::text_editing::LineEdit;

/// A run of unchanged lines folded away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fold {
    /// The rows it takes in each pane (left, right): the lines of that side side by side, and the same rows of the
    /// unified view in both otherwise.
    pub rows: [Range<usize>; 2],
    /// The lines of the right side it holds.
    pub lines: Range<usize>,
}

/// Fewer lines than this are left unfolded: the bar would take nearly the room they do.
pub const LEAST: usize = 2;

/// The folds for a document: unchanged runs, less `context` lines next to each change, that hold no line of
/// `expanded` (lines of the right side unfolded by hand). A file without changes folds whole.
pub fn folds(doc: &DiffDocument, mode: Mode, context: usize, expanded: &[Range<usize>]) -> Vec<Fold> {
    if !matches!(doc.content, Content::Text) || doc.is_plain_file {
        return Vec::new();
    }
    let mut folds = Vec::new();
    let mut add = |rows: [Range<usize>; 2], lines: Range<usize>| {
        if lines.len() >= LEAST && !expanded.iter().any(|e| e.start < lines.end && lines.start < e.end) {
            folds.push(Fold { rows, lines });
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
        assert_eq!(folds, vec![Fold { rows: [0..37, 0..37], lines: 0..37 }, Fold { rows: [44..100, 45..101], lines: 45..101 }]);
        assert_eq!(lines(&super::folds(&one_change(), Mode::SideBySide, 0, &[])), vec![0..40, 42..101]);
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
        assert_eq!(folds, vec![Fold { rows: [0..37, 0..37], lines: 0..37 }, Fold { rows: [46..102, 46..102], lines: 45..101 }]);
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
}
