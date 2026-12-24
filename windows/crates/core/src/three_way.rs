//! A file git left conflicts in, as three panes show it (#178): HEAD's version, the result, and the incoming one.
//!
//! In the result a conflict that is still open stands as the common ancestor has it, without git's marker lines. The
//! file itself keeps the markers until the conflict is resolved: whatever reads it meanwhile (git, another editor, this
//! app started anew) finds the rest still to do, and nothing is lost by leaving in the middle of it.

use std::ops::Range;
use std::sync::Arc;

use crate::diff::{Hunk, Segment};
use crate::remote::{ConflictBlock, ConflictSide};
use crate::text_editing::LineEdit;

/// Compares two texts line by line, as `diff::compute_hunks` does; None when that could not be done. Several at once.
pub type Compare<'a> = &'a (dyn Fn(&[String], &[String]) -> Option<Vec<Hunk>> + Sync);

/// The versions a file in conflict was merged from, in lines. A file both sides added has no common ancestor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    pub base: Option<Vec<String>>,
    pub ours: Vec<String>,
    pub theirs: Vec<String>,
}

impl Versions {
    pub fn side(&self, side: ConflictSide) -> &[String] {
        if side == ConflictSide::Ours { &self.ours } else { &self.theirs }
    }
}

/// What was decided about one side of a conflict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Answer {
    #[default]
    Open,
    /// Its lines went into the result.
    Taken,
    /// They stay out of it.
    Dropped,
}

/// The lines git wrote into the file for a conflict, marker lines and all, and which of them end in CRLF in a file whose
/// lines end differently.
#[derive(Debug, PartialEq, Eq)]
struct Written {
    lines: Vec<String>,
    crlf: Option<Vec<bool>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// The rows of the result it takes up; none where the common ancestor has nothing.
    pub rows: Range<usize>,
    /// Its lines in the whole text of HEAD's version, and of the incoming one.
    pub ours: Range<usize>,
    pub theirs: Range<usize>,
    pub ours_answer: Answer,
    pub theirs_answer: Answer,
    /// Typed into: what stands there now is the resolution.
    pub is_edited: bool,
    written: Arc<Written>,
}

impl Conflict {
    /// Nothing says yet what becomes of it. One side taken is enough: the other can still be added below.
    pub fn is_open(&self) -> bool {
        let taken = self.ours_answer == Answer::Taken || self.theirs_answer == Answer::Taken;
        let neither = self.ours_answer == Answer::Dropped && self.theirs_answer == Answer::Dropped;
        !(self.is_edited || taken || neither)
    }

    pub fn answer(&self, side: ConflictSide) -> Answer {
        if side == ConflictSide::Ours { self.ours_answer } else { self.theirs_answer }
    }

    fn set_answer(&mut self, side: ConflictSide, answer: Answer) {
        if side == ConflictSide::Ours {
            self.ours_answer = answer;
        } else {
            self.theirs_answer = answer;
        }
    }

    /// Its lines in the whole text of a side.
    pub fn lines(&self, side: ConflictSide) -> Range<usize> {
        if side == ConflictSide::Ours { self.ours.clone() } else { self.theirs.clone() }
    }

    /// Whether the lines of a side go below what is there, rather than in its place: the other side is in it already.
    pub fn adds_below(&self, side: ConflictSide) -> bool {
        self.answer(side) != Answer::Taken && self.answer(side.other()) == Answer::Taken
    }
}

/// The conflicts of the result on screen, open and resolved, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Merge {
    pub conflicts: Vec<Conflict>,
    /// The result has nothing in it. The empty line a text has all the same is none of its lines then.
    pub is_empty: bool,
}

/// The lines of the result, how they end where that differs from line to line, and the conflicts in them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opened {
    pub lines: Vec<String>,
    pub crlf: Option<Vec<bool>>,
    pub merge: Merge,
}

impl Merge {
    /// The result of a file as git left it, or as it was left half resolved. None when the versions could not be compared.
    pub fn open(file: &[String], crlf: Option<&[bool]>, versions: &Versions, compare: Compare) -> Option<Opened> {
        let blocks = ConflictBlock::find(file);
        // With `merge.conflictStyle` diff3 or zdiff3 git wrote the common ancestor's lines into the file.
        let base = versions.base.as_deref().filter(|_| blocks.iter().any(|b| b.base.is_none()));
        let (ours, theirs, from_ours, from_theirs) = std::thread::scope(|s| {
            let ours = s.spawn(|| Placed::find(file, &blocks, &versions.ours, ConflictSide::Ours, compare));
            let theirs = s.spawn(|| Placed::find(file, &blocks, &versions.theirs, ConflictSide::Theirs, compare));
            let from_ours = base.map(|base| s.spawn(|| compare(base, &versions.ours)));
            let from_theirs = base.map(|base| compare(base, &versions.theirs));
            let from_ours = from_ours.map(|found| found.join().ok().flatten());
            (ours.join().ok().flatten(), theirs.join().ok().flatten(), from_ours, from_theirs)
        });
        let (mut ours, mut theirs) = (ours?, theirs?);
        let changes = match (base, from_ours, from_theirs) {
            (Some(base), Some(ours), Some(theirs)) => Some((base, ours?, theirs?)),
            _ => None,
        };
        if let Some((_, from_ours, from_theirs)) = &changes {
            let found = ours.rows.clone();
            ours.settle(from_ours, from_theirs, &theirs.rows, versions.ours.len());
            theirs.settle(from_theirs, from_ours, &found, versions.theirs.len());
        }
        let (ours, theirs) = (ours.rows, theirs.rows);
        let base = Ancestor::find(file, &blocks, changes, &ours, &theirs);

        let mut lines = Vec::with_capacity(file.len());
        let mut ends = crlf.map(|c| Vec::with_capacity(c.len()));
        let mut conflicts = Vec::with_capacity(blocks.len());
        let mut next = 0;
        for (index, block) in blocks.iter().enumerate() {
            lines.extend_from_slice(&file[next..block.start]);
            let start = lines.len();
            lines.extend_from_slice(&base[index]);
            let whole = block.start..block.end + 1;
            if let (Some(ends), Some(crlf)) = (&mut ends, crlf) {
                ends.extend_from_slice(&crlf[next..block.start]);
                ends.resize(lines.len(), crlf[block.start]);
            }
            conflicts.push(Conflict {
                rows: start..lines.len(),
                ours: ours[index].clone(),
                theirs: theirs[index].clone(),
                ours_answer: Answer::Open,
                theirs_answer: Answer::Open,
                is_edited: false,
                written: Arc::new(Written { lines: file[whole.clone()].to_vec(), crlf: crlf.map(|c| c[whole].to_vec()) }),
            });
            next = block.end + 1;
        }
        lines.extend_from_slice(&file[next..]);
        if let (Some(ends), Some(crlf)) = (&mut ends, crlf) {
            ends.extend_from_slice(&crlf[next..]);
        }
        let is_empty = lines.is_empty();
        if is_empty {
            // Nothing but conflicts, over nothing: a text has a line all the same, and it is part of the last of them.
            lines.push(String::new());
            if let Some(ends) = &mut ends {
                ends.push(false);
            }
            if let Some(last) = conflicts.last_mut() {
                last.rows = 0..1;
            }
        }
        Some(Opened { lines, crlf: ends, merge: Merge { conflicts, is_empty } })
    }

    /// What the file holds for a result that reads `lines`: every conflict still open as git wrote it.
    pub fn file(&self, lines: &[String], crlf: Option<&[bool]>) -> (Vec<String>, Option<Vec<bool>>) {
        let mut out = Vec::with_capacity(lines.len());
        let mut ends = crlf.map(|c| Vec::with_capacity(c.len()));
        let mut next = 0;
        for conflict in self.conflicts.iter().filter(|c| c.is_open()) {
            let rows = conflict.rows.start.min(lines.len())..conflict.rows.end.min(lines.len());
            out.extend_from_slice(&lines[next..rows.start]);
            out.extend_from_slice(&conflict.written.lines);
            if let (Some(ends), Some(crlf)) = (&mut ends, crlf) {
                ends.extend_from_slice(&crlf[next..rows.start]);
                match &conflict.written.crlf {
                    Some(written) => ends.extend_from_slice(written),
                    None => ends.resize(out.len(), false),
                }
            }
            next = rows.end;
        }
        out.extend_from_slice(&lines[next..]);
        if let (Some(ends), Some(crlf)) = (&mut ends, crlf) {
            ends.extend_from_slice(&crlf[next..]);
        }
        (out, ends)
    }

    pub fn open_count(&self) -> usize {
        self.conflicts.iter().filter(|c| c.is_open()).count()
    }

    /// Which line of the file row `row` of the result is: git's markers and both sides' lines are in it for every conflict
    /// still open. One in such a conflict is its first marker line.
    pub fn file_line(&self, row: usize) -> usize {
        // What the conflicts above take up in the file, and in the result.
        let (mut written, mut shown) = (0, 0);
        for conflict in self.conflicts.iter().filter(|c| c.is_open()) {
            if row < conflict.rows.start {
                break;
            }
            if row < conflict.rows.end {
                return conflict.rows.start + written - shown;
            }
            written += conflict.written.lines.len();
            shown += conflict.rows.len();
        }
        row + written - shown
    }

    /// The other way: the row of the result that shows line `line` of the file; the start of a conflict still open for
    /// every line git wrote for it.
    pub fn row_of_file_line(&self, line: usize) -> usize {
        let (mut written, mut shown) = (0, 0);
        for conflict in self.conflicts.iter().filter(|c| c.is_open()) {
            let start = conflict.rows.start + written - shown;
            if line < start {
                break;
            }
            if line < start + conflict.written.lines.len() {
                return conflict.rows.start;
            }
            written += conflict.written.lines.len();
            shown += conflict.rows.len();
        }
        line + shown - written
    }

    /// Moves the conflicts along with an edit of the result. One that was typed into is resolved by that.
    pub fn follow(&mut self, edit: LineEdit) {
        let removed = edit.start..edit.start + edit.removed;
        if edit.removed == 0 && edit.inserted == 0 {
            return;
        }
        let moved = |row: usize| (row + edit.inserted).saturating_sub(edit.removed);
        for conflict in &mut self.conflicts {
            let rows = conflict.rows.clone();
            if removed.end <= rows.start {
                conflict.rows = moved(rows.start)..moved(rows.end);
            } else if removed.start < rows.end {
                conflict.rows = rows.start.min(removed.start)..moved(rows.end.max(removed.end));
                conflict.is_edited = true;
            }
        }
        // Lines joined across the space between two conflicts are part of the first.
        for index in 1..self.conflicts.len() {
            let above = self.conflicts[index - 1].rows.end;
            let rows = &mut self.conflicts[index].rows;
            if rows.start < above {
                *rows = above..rows.end.max(above);
            }
        }
    }

    /// The rows of the result that a side's lines replace when they are taken: those of the conflict, or none, right below
    /// them, when the other side is in it already. None when they have been taken.
    pub fn place(&self, index: usize, side: ConflictSide) -> Option<Range<usize>> {
        let conflict = self.conflicts.get(index)?;
        if conflict.answer(side) == Answer::Taken {
            return None;
        }
        let rows = conflict.rows.clone();
        Some(if conflict.adds_below(side) { rows.end..rows.end } else { rows })
    }

    /// The result was changed so that `count` lines of a side stand in the rows `place` gave for them.
    pub fn take(&mut self, index: usize, side: ConflictSide, count: usize) {
        let Some(place) = self.place(index, side) else { return };
        let moved = |row: usize| (row + count).saturating_sub(place.len());
        for conflict in &mut self.conflicts[index + 1..] {
            conflict.rows = moved(conflict.rows.start)..moved(conflict.rows.end);
        }
        let conflict = &mut self.conflicts[index];
        if !conflict.adds_below(side) {
            conflict.is_edited = false;
        }
        conflict.rows = conflict.rows.start..place.start + count;
        conflict.set_answer(side, Answer::Taken);
    }

    /// No conflict has a row of a result with nothing in it, and all of them are where it starts.
    pub fn leave_no_rows(&mut self) {
        for conflict in &mut self.conflicts {
            conflict.rows = 0..0;
        }
    }

    /// A side stays out of the result. With both of them out it is resolved, as the common ancestor has it.
    pub fn drop_side(&mut self, index: usize, side: ConflictSide) {
        if let Some(conflict) = self.conflicts.get_mut(index) {
            if conflict.answer(side) == Answer::Open {
                conflict.set_answer(side, Answer::Dropped);
            }
        }
    }

    /// Whether a side's lines are held against the conflict whole: while it is open, and as long as the result reads
    /// otherwise there than the side does.
    pub fn is_pinned(&self, index: usize, side: ConflictSide, versions: &Versions, result: &[String]) -> bool {
        let conflict = &self.conflicts[index];
        if conflict.is_open() {
            return true;
        }
        match (versions.side(side).get(conflict.lines(side)), result.get(conflict.rows.clone())) {
            (Some(lines), Some(rows)) => lines != rows,
            _ => true,
        }
    }

    /// The conflicts as `pinned_hunks` takes them: their lines in the text on the left, and in the one on the right.
    pub fn pins(&self, side: ConflictSide) -> Vec<(Range<usize>, Range<usize>)> {
        self.conflicts
            .iter()
            .map(|c| if side == ConflictSide::Ours { (c.ours.clone(), c.rows.clone()) } else { (c.rows.clone(), c.theirs.clone()) })
            .collect()
    }

    /// Those of them a side is compared with the result by, which reads `result`.
    pub fn pins_for(&self, side: ConflictSide, versions: &Versions, result: &[String]) -> Vec<(Range<usize>, Range<usize>)> {
        let all = self.pins(side).into_iter().enumerate();
        all.filter(|(index, _)| self.is_pinned(*index, side, versions, result)).map(|(_, pin)| pin).collect()
    }
}

/// The lines of every conflict in the whole text of one side.
#[derive(Default)]
struct Placed {
    rows: Vec<Range<usize>>,
    /// Those the side has no lines in, beside lines that were changed since: they may belong a few lines from there.
    unsure: Vec<usize>,
}

impl Placed {
    fn find(file: &[String], blocks: &[ConflictBlock], text: &[String], side: ConflictSide, compare: Compare) -> Option<Placed> {
        if blocks.is_empty() {
            return Some(Placed::default());
        }
        // The file had every conflict been resolved this side's way: the lines of the conflicts are the text's own there.
        let mut one_sided = Vec::with_capacity(file.len());
        let mut rows = Vec::with_capacity(blocks.len());
        let mut next = 0;
        for block in blocks {
            one_sided.extend_from_slice(&file[next..block.start]);
            let start = one_sided.len();
            one_sided.extend_from_slice(&file[if side == ConflictSide::Ours { block.ours() } else { block.theirs() }]);
            rows.push(start..one_sided.len());
            next = block.end + 1;
        }
        one_sided.extend_from_slice(&file[next..]);
        let hunks = compare(text, &one_sided)?;
        let mut above = 0;
        let mut found = Placed::default();
        for (index, rows) in rows.into_iter().enumerate() {
            let wanted = &one_sided[rows.clone()];
            let guess = inside(&hunks, &rows);
            let guess = guess.start.max(above).min(text.len())..guess.end.max(above).min(text.len());
            let place = if wanted.is_empty() {
                if hunks.iter().any(|h| h.left_count > 0 && (h.right_start..=h.right_end()).contains(&rows.start)) {
                    found.unsure.push(index);
                }
                guess.start..guess.start
            } else if text[guess.clone()] == *wanted {
                guess
            } else {
                nearest(text, wanted, guess.start, above).unwrap_or(guess)
            };
            above = place.end;
            found.rows.push(place);
        }
        Some(found)
    }

    /// Those it is not sure of go where the common ancestor has what the other side made of them: `own` and `others` are the
    /// changes of both since then, `there` the lines of the other one, and `count` is how many this one has.
    fn settle(&mut self, own: &[Hunk], others: &[Hunk], there: &[Range<usize>], count: usize) {
        if self.unsure.is_empty() {
            return;
        }
        let own: Vec<Hunk> = own.iter().map(Hunk::mirrored).collect();
        for &index in &self.unsure {
            let fitting = across(&own, across(others, there[index].clone()));
            let above = if index > 0 { self.rows[index - 1].end } else { 0 };
            let below = self.rows.get(index + 1).map_or(count, |r| r.start);
            let row = self.rows[index].start.clamp(fitting.start, fitting.end).min(below).max(above);
            self.rows[index] = row..row;
        }
    }
}

/// Where `wanted` stands in `text` from row `above` on, as near to row `near` as can be.
fn nearest(text: &[String], wanted: &[String], near: usize, above: usize) -> Option<Range<usize>> {
    if wanted.is_empty() || above + wanted.len() > text.len() {
        return None;
    }
    (above..=text.len() - wanted.len())
        .filter(|&at| text[at..at + wanted.len()] == *wanted)
        .min_by_key(|at| at.abs_diff(near))
        .map(|at| at..at + wanted.len())
}

/// Finds what the common ancestor has where each conflict is.
struct Ancestor;

impl Ancestor {
    /// `changes`: its text, with what either side changed in it. None when there is none, or git wrote its lines into the file.
    fn find(
        file: &[String],
        blocks: &[ConflictBlock],
        changes: Option<(&[String], Vec<Hunk>, Vec<Hunk>)>,
        ours: &[Range<usize>],
        theirs: &[Range<usize>],
    ) -> Vec<Vec<String>> {
        let mut above = 0;
        let mut found = Vec::with_capacity(blocks.len());
        for (index, block) in blocks.iter().enumerate() {
            if let Some(written) = block.base {
                found.push(file[written + 1..block.middle].to_vec());
                continue;
            }
            let Some((base, from_ours, from_theirs)) = &changes else {
                found.push(Vec::new());
                continue;
            };
            // What either side changed here is part of it, also lines a side took out.
            let (a, b) = (across(from_ours, ours[index].clone()), across(from_theirs, theirs[index].clone()));
            let start = a.start.min(b.start).max(above).min(base.len());
            let end = a.end.max(b.end).min(base.len()).max(start);
            above = end;
            found.push(base[start..end].to_vec());
        }
        found
    }
}

/// The rows of the left text that `rows` of the right one stand for, with all the lines on the left of every change that
/// reaches into them or up to them.
fn across(hunks: &[Hunk], rows: Range<usize>) -> Range<usize> {
    let start = row_across(hunks, rows.start, |hunk| hunk.left_start);
    start..row_across(hunks, rows.end, Hunk::left_end).max(start)
}

/// The same without the lines that belong to what is above and below `rows` on the right: of a change that reaches beyond
/// them, those are as many on the left.
fn inside(hunks: &[Hunk], rows: &Range<usize>) -> Range<usize> {
    let start = row_across(hunks, rows.start, |hunk| {
        if rows.start == hunk.right_end() { hunk.left_end() } else { hunk.left_start + (rows.start - hunk.right_start).min(hunk.left_count) }
    });
    let end = row_across(hunks, rows.end, |hunk| {
        if rows.end == hunk.right_start { hunk.left_start } else { hunk.left_end() - (hunk.right_end() - rows.end).min(hunk.left_count) }
    });
    start..end.max(start)
}

/// The row of the left text that `row` of the right one stands for; `changed` says it for one in a change, or at its border.
fn row_across(hunks: &[Hunk], row: usize, changed: impl Fn(&Hunk) -> usize) -> usize {
    let (mut left, mut right) = (0, 0);
    for hunk in hunks {
        if row < hunk.right_start {
            break;
        }
        if row <= hunk.right_end() {
            return changed(hunk);
        }
        (left, right) = (hunk.left_end(), hunk.right_end());
    }
    left + (row - right)
}

/// Changes between two texts, and which of them are the conflicts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pinned {
    pub hunks: Vec<Hunk>,
    /// The change each conflict is, in the conflicts' order. It is there even when its two sides read the same, or both
    /// are empty.
    pub conflicts: Vec<usize>,
}

/// Compares two texts with the conflicts held against each other whole, whichever lines in them happen to match: `pins`
/// are their rows on the left and on the right, in order.
pub fn pinned_hunks(left: &[String], right: &[String], pins: &[(Range<usize>, Range<usize>)], compare: Compare) -> Option<Pinned> {
    // A line of its own stands for each conflict, the same on both sides: the lines around it are matched around it.
    fn with_stand_ins<'a>(text: &[String], pins: impl Iterator<Item = &'a Range<usize>>) -> (Vec<String>, Vec<usize>) {
        let mut out = Vec::with_capacity(text.len());
        let mut at = Vec::new();
        let mut next = 0;
        for (index, pin) in pins.enumerate() {
            out.extend_from_slice(&text[next..pin.start]);
            at.push(out.len());
            out.push(format!("\u{1}conflict {index}\u{1}"));
            next = pin.end;
        }
        out.extend_from_slice(&text[next..]);
        (out, at)
    }
    // Clamped as `DiffDocument` does it with changes.
    let mut end = (0, 0);
    let fitting = |pin: &Range<usize>, end: &mut usize, count: usize| {
        let start = pin.start.clamp(*end, count);
        *end = pin.end.clamp(start, count);
        start..*end
    };
    let pins: Vec<_> = pins.iter().map(|p| (fitting(&p.0, &mut end.0, left.len()), fitting(&p.1, &mut end.1, right.len()))).collect();
    let (left_text, left_at) = with_stand_ins(left, pins.iter().map(|p| &p.0));
    let (right_text, right_at) = with_stand_ins(right, pins.iter().map(|p| &p.1));
    let hunks = compare(&left_text, &right_text)?;

    // What is the same on both sides, as rows of the texts themselves, between which conflicts.
    struct Run {
        left: usize,
        right: usize,
        count: usize,
        after: usize,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut same = |mut l: usize, mut r: usize, end: usize| {
        while l < end {
            let (above_left, above_right) = (left_at.partition_point(|&a| a < l), right_at.partition_point(|&a| a < r));
            if left_at.get(above_left) == Some(&l) {
                // The stand-in itself.
                l += 1;
                r += 1;
                continue;
            }
            let to_left = left_at.get(above_left).map_or(end, |&a| a.min(end)) - l;
            let to_right = right_at.get(above_right).map_or(usize::MAX, |&a| a - r);
            let count = to_left.min(to_right);
            // Lines on different sides of a conflict are no counterparts, whatever they read.
            if above_left == above_right && count > 0 {
                let row = |at: usize, above: usize, pins: &mut dyn Iterator<Item = usize>| at - above + pins.take(above).sum::<usize>();
                runs.push(Run {
                    left: row(l, above_left, &mut pins.iter().map(|p| p.0.len())),
                    right: row(r, above_right, &mut pins.iter().map(|p| p.1.len())),
                    count,
                    after: above_left,
                });
            }
            l += count.max(1);
            r += count.max(1);
        }
    };
    let (mut l, mut r) = (0, 0);
    for hunk in &hunks {
        same(l, r, hunk.left_start);
        (l, r) = (hunk.left_end(), hunk.right_end());
    }
    same(l, r, left_text.len());

    let mut found = Pinned::default();
    let (mut l, mut r) = (0, 0);
    let mut runs = runs.into_iter().peekable();
    for index in 0..=pins.len() {
        while let Some(run) = runs.next_if(|run| run.after == index) {
            // Two conflicts' lines may have been matched crosswise: what is out of order is no counterpart either.
            if run.left < l || run.right < r {
                continue;
            }
            if run.left > l || run.right > r {
                found.hunks.push(Hunk::lines(l, run.left - l, r, run.right - r));
            }
            (l, r) = (run.left + run.count, run.right + run.count);
        }
        let (to_left, to_right) = pins.get(index).map_or((left.len(), right.len()), |p| (p.0.start, p.1.start));
        if to_left > l || to_right > r {
            found.hunks.push(Hunk::lines(l, to_left.saturating_sub(l), r, to_right.saturating_sub(r)));
        }
        if let Some((a, b)) = pins.get(index) {
            found.conflicts.push(found.hunks.len());
            found.hunks.push(Hunk::lines(a.start, a.len(), b.start, b.len()));
            (l, r) = (a.end, b.end);
        }
    }
    Some(found)
}

/// How three texts scroll together: the left one with the result, and the result with the right one, in steps that have
/// the same places and heights in both, so that the result stands still between its two neighbours. `left` are the changes
/// from the left text to the result, `right` those from the result to the right one, `rows` how many lines each has.
pub fn shared_segments(left: &[Hunk], right: &[Hunk], rows: [usize; 3]) -> (Vec<Segment>, Vec<Segment>) {
    let mut steps = Steps::default();
    let in_left = |h: &Hunk| (h.right_start, h.right_end());
    let in_right = |h: &Hunk| (h.left_start, h.left_end());
    let (mut i, mut j) = (0, 0);
    loop {
        // The next change on either side, and every one that shares rows of the result with it.
        let (start, mut end) = match (left.get(i).map(in_left), right.get(j).map(in_right)) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let same = start.saturating_sub(steps.next[1]);
        if same > 0 {
            steps.add([same; 3], [None, None]);
        }
        let (first_left, first_right) = (i, j);
        let joins = |(from, to): (usize, usize), end: usize| from < end || (from == start && to == end);
        loop {
            if left.get(i).is_some_and(|h| joins(in_left(h), end)) {
                end = end.max(left[i].right_end());
                i += 1;
            } else if right.get(j).is_some_and(|h| joins(in_right(h), end)) {
                end = end.max(right[j].left_end());
                j += 1;
            } else {
                break;
            }
        }
        let (left, right) = (&left[first_left..i], &right[first_right..j]);
        let height = end - start;
        let more = |from: usize, to: usize| (height + from).saturating_sub(to);
        let count = [
            more(left.iter().map(|h| h.left_count).sum(), left.iter().map(|h| h.right_count).sum()),
            height,
            more(right.iter().map(|h| h.right_count).sum(), right.iter().map(|h| h.left_count).sum()),
        ];
        steps.add(count, [(left.len() == 1).then_some(first_left), (right.len() == 1).then_some(first_right)]);
    }
    // The rest reads the same in all three.
    let rest = [0, 1, 2].map(|k| rows[k].saturating_sub(steps.next[k]));
    if rest.iter().any(|&n| n > 0) {
        steps.add(rest, [None, None]);
    }
    (steps.left, steps.right)
}

#[derive(Default)]
struct Steps {
    left: Vec<Segment>,
    right: Vec<Segment>,
    height: usize,
    /// The first line of each text that no step has yet.
    next: [usize; 3],
}

impl Steps {
    /// `hunks`: the change the step is on either side, when it is exactly one there.
    fn add(&mut self, count: [usize; 3], hunks: [Option<usize>; 2]) {
        let span = count[0].max(count[1]).max(count[2]);
        let step = |k: usize, hunk: Option<usize>| Segment {
            virtual_start: self.height,
            span,
            left_start: self.next[k],
            left_count: count[k],
            right_start: self.next[k + 1],
            right_count: count[k + 1],
            hunk,
        };
        self.left.push(step(0, hunks[0]));
        self.right.push(step(1, hunks[1]));
        self.height += span;
        for (next, count) in self.next.iter_mut().zip(count) {
            *next += count;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::diff::myers_matches;

    fn lines(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    /// Compares in this process: which lines match is all the tests need.
    pub(crate) fn compare(a: &[String], b: &[String]) -> Option<Vec<Hunk>> {
        let (in_a, in_b) = myers_matches(a, b, a.len() + b.len())?;
        let (mut i, mut j) = (0, 0);
        let mut hunks = Vec::new();
        while i < a.len() || j < b.len() {
            let (l, r) = (i, j);
            while i < a.len() && !in_a[i] {
                i += 1;
            }
            while j < b.len() && !in_b[j] {
                j += 1;
            }
            if i > l || j > r {
                hunks.push(Hunk::lines(l, i - l, r, j - r));
            }
            while i < a.len() && j < b.len() && in_a[i] && in_b[j] {
                i += 1;
                j += 1;
            }
        }
        Some(hunks)
    }

    /// `git merge-file` of the three, with `options`.
    pub(crate) fn merge(versions: &Versions, options: &[&str]) -> Vec<String> {
        let dir = std::env::temp_dir().join(crate::diff::unique_name());
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, lines: &[String]| {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(dir.join(name), text).unwrap();
        };
        write("HEAD", &versions.ours);
        write("base", versions.base.as_deref().unwrap_or_default());
        write("incoming", &versions.theirs);
        let out = std::process::Command::new("git").arg("merge-file").arg("-p").args(options).args(["HEAD", "base", "incoming"]).current_dir(&dir).output().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        String::from_utf8(out.stdout).unwrap().lines().map(str::to_string).collect()
    }

    fn versions(base: &str, ours: &str, theirs: &str) -> Versions {
        Versions { base: Some(lines(base)), ours: lines(ours), theirs: lines(theirs) }
    }

    /// Takes a side's lines as the app does: the text first, then what the conflict is told.
    fn take(opened: &mut Opened, versions: &Versions, index: usize, side: ConflictSide) {
        let text = if side == ConflictSide::Ours { &versions.ours } else { &versions.theirs };
        let new = text[opened.merge.conflicts[index].lines(side)].to_vec();
        let place = opened.merge.place(index, side).unwrap();
        let count = new.len();
        opened.lines.splice(place, new);
        opened.merge.take(index, side, count);
    }

    #[test]
    fn an_open_conflict_reads_as_the_common_ancestor() {
        let v = versions("a b c d e f g h i", "a b OURS d e f g h2 i", "a b THEIRS MORE d e f g h3 i");
        let file = merge(&v, &[]);
        let opened = Merge::open(&file, None, &v, &compare).unwrap();
        assert_eq!(opened.lines, lines("a b c d e f g h i"));
        let c = &opened.merge.conflicts;
        assert_eq!((c[0].rows.clone(), c[0].ours.clone(), c[0].theirs.clone()), (2..3, 2..3, 2..4));
        assert_eq!((c[1].rows.clone(), c[1].ours.clone(), c[1].theirs.clone()), (7..8, 7..8, 8..9));
        assert_eq!(opened.merge.open_count(), 2);
        // Written back, it is the file as git left it, markers and all.
        assert_eq!(opened.merge.file(&opened.lines, None).0, file);
    }

    /// A side that took lines out has none in the conflict. Where it belongs is known although the lines around it were changed
    /// since: nothing of what they were comes back.
    #[test]
    fn a_side_without_lines_is_found_beside_lines_changed_since() {
        let took_out = versions("a b c d e f g h", "a b c e f g h", "a b c THEIRS e f g h");
        let mirrored = versions("a b c d e f g h", "a b c OURS e f g h", "a b c e f g h");
        for (v, side) in [(&took_out, ConflictSide::Ours), (&mirrored, ConflictSide::Theirs)] {
            let file = merge(v, &[]);
            let block = &ConflictBlock::find(&file)[0];
            assert_eq!(block.start, 3);
            for (above, below) in [("a b cx", "ex f g h"), ("a b cx NEW", "ex f g h"), ("a b cx", "NEW ex f g h"), ("a b", "ex f g h"), ("a b cx", "f g h"), ("a b", "f g h"), ("a", "gx h"), ("a b", "e f g h"), ("a b c", "f g h")] {
                let mut edited = lines(above);
                edited.extend_from_slice(&file[block.start..=block.end]);
                edited.extend(lines(below));
                let mut opened = Merge::open(&edited, None, v, &compare).unwrap();
                assert_eq!(opened.merge.file(&opened.lines, None).0, edited);
                assert_eq!(opened.lines, lines(&format!("{above} d {below}")), "the ancestor's");
                assert_eq!(opened.merge.conflicts[0].lines(side), 3..3, "{above} | {below}");
                assert_eq!(opened.merge.conflicts[0].lines(side.other()), 3..4, "{above} | {below}");
                take(&mut opened, v, 0, side);
                assert_eq!(opened.lines, lines(&format!("{above} {below}")));
            }
        }
    }

    #[test]
    fn a_side_taken_resolves_it_and_the_other_can_be_added() {
        let v = versions("a b c d e f g h i", "a b OURS d e f g h2 i", "a b THEIRS MORE d e f g h3 i");
        let file = merge(&v, &[]);
        let mut opened = Merge::open(&file, None, &v, &compare).unwrap();
        take(&mut opened, &v, 0, ConflictSide::Theirs);
        assert_eq!(opened.lines, lines("a b THEIRS MORE d e f g h i"));
        assert!(!opened.merge.conflicts[0].is_open() && opened.merge.open_count() == 1);
        assert_eq!(opened.merge.conflicts[1].rows, 8..9, "the one below moved along");
        // The file has the lines taken, and the markers of the conflict that is left.
        let written = opened.merge.file(&opened.lines, None).0;
        assert_eq!(written[..8], lines("a b THEIRS MORE d e f g")[..]);
        assert_eq!(written[8..].join(" "), "<<<<<<< HEAD h2 ======= h3 >>>>>>> incoming i");

        // The other side goes below it, whatever was typed there meanwhile.
        assert!(opened.merge.conflicts[0].adds_below(ConflictSide::Ours));
        opened.lines[2] = "TYPED".into();
        opened.merge.follow(LineEdit { start: 2, removed: 1, inserted: 1 });
        take(&mut opened, &v, 0, ConflictSide::Ours);
        assert_eq!(opened.lines, lines("a b TYPED MORE OURS d e f g h i"));
        assert_eq!((opened.merge.conflicts[0].rows.clone(), opened.merge.conflicts[1].rows.clone()), (2..5, 9..10));
        assert!(opened.merge.place(0, ConflictSide::Ours).is_none() && opened.merge.place(0, ConflictSide::Theirs).is_none());
    }

    #[test]
    fn with_both_sides_dropped_the_ancestors_lines_stay() {
        let v = versions("a b c", "a OURS c", "a THEIRS c");
        let file = merge(&v, &[]);
        let mut opened = Merge::open(&file, None, &v, &compare).unwrap();
        opened.merge.drop_side(0, ConflictSide::Ours);
        assert!(opened.merge.conflicts[0].is_open(), "the incoming lines may still be wanted");
        assert_eq!(opened.merge.file(&opened.lines, None).0, file);
        let mut taken = opened.clone();
        take(&mut taken, &v, 0, ConflictSide::Theirs);
        assert_eq!(taken.lines, lines("a THEIRS c"), "in place of the ancestor's lines, not below them");
        opened.merge.drop_side(0, ConflictSide::Theirs);
        assert!(!opened.merge.conflicts[0].is_open());
        assert_eq!(opened.merge.file(&opened.lines, None).0, lines("a b c"));
    }

    #[test]
    fn typing_into_a_conflict_resolves_it_and_typing_around_moves_it() {
        let v = versions("a b c d e f g h", "a OURS c d e f g2 h", "a THEIRS c d e f g3 h");
        let opened = Merge::open(&merge(&v, &[]), None, &v, &compare).unwrap();
        let after = |edit: LineEdit| {
            let mut merge = opened.merge.clone();
            merge.follow(edit);
            merge.conflicts.iter().map(|c| (c.rows.clone(), c.is_open())).collect::<Vec<_>>()
        };
        let edit = |start, removed, inserted| LineEdit { start, removed, inserted };
        assert_eq!(after(edit(0, 0, 2)), [(3..4, true), (8..9, true)], "lines above");
        assert_eq!(after(edit(1, 0, 1)), [(2..3, true), (7..8, true)], "a line put right above it");
        assert_eq!(after(edit(2, 0, 1)), [(1..2, true), (7..8, true)], "a line put right below it");
        assert_eq!(after(edit(1, 1, 3)), [(1..4, false), (8..9, true)], "its line typed over");
        assert_eq!(after(edit(0, 2, 1)), [(0..1, false), (5..6, true)], "its line joined with the one above");
        assert_eq!(after(edit(0, 8, 1)), [(0..1, false), (1..1, false)], "everything replaced");
        assert_eq!(after(edit(7, 1, 0)), [(1..2, true), (6..7, true)], "a line below taken out");
        assert_eq!(after(edit(3, 0, 0)), [(1..2, true), (6..7, true)], "nothing changed");
    }

    #[test]
    fn a_file_both_sides_added_has_no_ancestor() {
        let v = Versions { base: None, ours: lines("one two"), theirs: lines("three") };
        let file = lines("<<<<<<< one two ======= three >>>>>>>");
        let mut opened = Merge::open(&file, None, &v, &compare).unwrap();
        assert_eq!((opened.lines.clone(), opened.merge.conflicts[0].rows.clone()), (vec![String::new()], 0..1), "a text has a line");
        assert_eq!(opened.merge.file(&opened.lines, None).0, file);
        take(&mut opened, &v, 0, ConflictSide::Ours);
        assert_eq!(opened.merge.file(&opened.lines, None).0, lines("one two"), "and it is gone with the conflict");
    }

    #[test]
    fn the_ancestors_lines_in_the_file_are_taken_from_there() {
        let v = versions("a b c d", "a OURS c d", "a THEIRS c d");
        let mut file = merge(&v, &["--diff3"]);
        assert!(file.iter().any(|l| l.starts_with("|||||||")));
        // Even when somebody wrote something else there.
        let at = file.iter().position(|l| l == "b").unwrap();
        file[at] = "B".into();
        let opened = Merge::open(&file, None, &v, &compare).unwrap();
        assert_eq!(opened.lines, lines("a B c d"));
        assert_eq!((opened.merge.conflicts[0].ours.clone(), opened.merge.conflicts[0].theirs.clone()), (1..2, 1..2));
        assert_eq!(opened.merge.file(&opened.lines, None).0, file);
    }

    #[test]
    fn each_line_keeps_how_it_ends() {
        let v = versions("a b c", "a OURS c", "a THEIRS c");
        let file = merge(&v, &[]);
        let ends: Vec<bool> = (0..file.len()).map(|i| i % 2 == 1).collect();
        let mut opened = Merge::open(&file, Some(&ends), &v, &compare).unwrap();
        assert_eq!(opened.crlf.as_ref().map(Vec::len), Some(opened.lines.len()));
        assert_eq!(opened.merge.file(&opened.lines, opened.crlf.as_deref()), (file, Some(ends.clone())));
        opened.merge.drop_side(0, ConflictSide::Ours);
        opened.merge.drop_side(0, ConflictSide::Theirs);
        let (written, kept) = opened.merge.file(&opened.lines, opened.crlf.as_deref());
        assert_eq!((written, kept), (lines("a b c"), Some(vec![ends[0], ends[1], *ends.last().unwrap()])));
    }

    #[test]
    fn conflicts_are_held_against_each_other_whole() {
        // The left lines of the conflict stand in the right text as well, but below it.
        let (left, right) = (lines("a x y b c"), lines("a z b x y c"));
        let pins = [(1..3, 1..2)];
        let found = pinned_hunks(&left, &right, &pins, &compare).unwrap();
        let shape: Vec<_> = found.hunks.iter().map(|h| (h.left_start, h.left_count, h.right_start, h.right_count)).collect();
        assert_eq!(shape, [(1, 2, 1, 1), (4, 0, 3, 2)]);
        assert_eq!(found.conflicts, [0]);
        // Without the pin the lines themselves are matched.
        assert_ne!(pinned_hunks(&left, &right, &[], &compare).unwrap().hunks, found.hunks);
        // One that is empty on both sides is there all the same.
        let found = pinned_hunks(&lines("a b"), &lines("a b"), &[(1..1, 1..1)], &compare).unwrap();
        assert_eq!((found.hunks, found.conflicts), (vec![Hunk::lines(1, 0, 1, 0)], vec![0]));
        // Rows a text does not have, and rows two of them claim, are no reason to fail.
        let beyond = pinned_hunks(&lines("a b"), &lines("a"), &[(1..3, 1..4), (0..2, 5..6)], &compare).unwrap();
        assert_eq!(beyond.hunks, [Hunk::lines(1, 1, 1, 0), Hunk::lines(2, 0, 1, 0)]);
    }

    #[test]
    fn the_result_scrolls_the_same_beside_both_sides() {
        // Left: rows 1..3 are one in the result; right: row 1 is three, and two more follow row 4.
        let left = [Hunk::lines(1, 2, 1, 1)];
        let right = [Hunk::lines(1, 1, 1, 3), Hunk::lines(5, 0, 7, 2)];
        let (a, b) = shared_segments(&left, &right, [8, 7, 11]);
        let steps: Vec<_> = a.iter().zip(&b).map(|(a, b)| (a.virtual_start, a.span, a.left_count, a.right_count, b.right_count)).collect();
        assert_eq!(steps, [(0, 1, 1, 1, 1), (1, 3, 2, 1, 3), (4, 3, 3, 3, 3), (7, 2, 0, 0, 2), (9, 2, 2, 2, 2)]);
        assert!(a.iter().zip(&b).all(|(a, b)| (a.virtual_start, a.span, a.right_start, a.right_count) == (b.virtual_start, b.span, b.left_start, b.left_count)));
        assert_eq!((a[1].hunk, b[1].hunk, a[3].hunk, b[3].hunk), (Some(0), Some(0), None, Some(1)));
        // Changes that share rows of the result are one step.
        let (a, b) = shared_segments(&[Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)], &[Hunk::lines(0, 4, 0, 1)], [5, 6, 3]);
        assert_eq!((a[0].span, a[0].left_count, a[0].right_count, b[0].right_count, a[0].hunk, b[0].hunk), (4, 3, 4, 1, None, Some(0)));
        assert_eq!((a.len(), a[1].span), (2, 2));
        assert_eq!(shared_segments(&[], &[], [0, 0, 0]), (vec![], vec![]));
    }

    /// Texts out of a few different lines, so that the same ones turn up all over.
    pub(crate) fn random_versions(random: &mut impl FnMut(usize) -> usize) -> Versions {
        let words = ["{", "}", "", "a", "b", "c", "return", "if", "x", "y", "z", "end"];
        let base: Vec<String> = (0..12 + random(30)).map(|_| words[random(words.len())].to_string()).collect();
        let mut changed = |mark: &str| {
            let mut text = base.clone();
            for _ in 0..1 + random(4) {
                let at = random(text.len());
                let end = (at + random(4)).min(text.len());
                let new: Vec<String> = (0..random(4)).map(|_| if random(3) == 0 { words[random(words.len())].to_string() } else { format!("{mark}{}", random(9)) }).collect();
                text.splice(at..end, new);
            }
            text
        };
        let (ours, theirs) = (changed("o"), changed("t"));
        Versions { base: Some(base.clone()), ours, theirs }
    }

    /// Half resolved, with the lines between the conflicts changed at will, and read again: a side that is taken is what git wrote
    /// into the file for it, and what is around it stays as it is.
    #[test]
    fn a_file_changed_around_its_conflicts_opens_again() {
        let mut seed = 20_261_225u64;
        let mut random = move |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let (mut seen, mut moved) = (0, 0);
        for round in 0..150 {
            let v = random_versions(&mut random);
            let file = merge(&v, &[]);
            let blocks = ConflictBlock::find(&file);
            let before = Merge::open(&file, None, &v, &compare).unwrap();
            let mut edited = Vec::new();
            let mut next = 0;
            for end in blocks.iter().map(|b| b.start).chain([file.len()]) {
                let mut around = file[next..end].to_vec();
                // Right below a conflict, right above one, and anywhere.
                for from in 0..3 {
                    let count = random(4).min(around.len());
                    let at = [0, around.len() - count, random(around.len() - count + 1)][from];
                    let new: Vec<String> = (0..random(4)).map(|n| format!("typed {n}")).collect();
                    if count > 0 || random(3) == 0 {
                        around.splice(at..at + count, new);
                    }
                }
                edited.extend(around);
                if let Some(block) = blocks.iter().find(|b| b.start == end) {
                    edited.extend_from_slice(&file[block.start..=block.end]);
                    next = block.end + 1;
                }
            }
            let blocks = ConflictBlock::find(&edited);
            let opened = Merge::open(&edited, None, &v, &compare).unwrap();
            assert_eq!(opened.merge.file(&opened.lines, None).0, edited, "round {round}");
            seen += blocks.len();
            for (now, then) in opened.merge.conflicts.iter().zip(&before.merge.conflicts) {
                moved += usize::from((&now.ours, &now.theirs) != (&then.ours, &then.theirs) || opened.lines[now.rows.clone()] != before.lines[then.rows.clone()]);
            }
            for side in [ConflictSide::Ours, ConflictSide::Theirs] {
                let mut wanted = Vec::new();
                let mut next = 0;
                for block in &blocks {
                    wanted.extend_from_slice(&edited[next..block.start]);
                    wanted.extend_from_slice(&edited[if side == ConflictSide::Ours { block.ours() } else { block.theirs() }]);
                    next = block.end + 1;
                }
                wanted.extend_from_slice(&edited[next..]);
                let mut one = opened.clone();
                (0..blocks.len()).for_each(|i| take(&mut one, &v, i, side));
                assert_eq!(one.lines, wanted, "round {round} {side:?}");
            }
        }
        // Where the same lines turn up again beside it, there are two places it could be from.
        assert!(seen > 80 && moved * 10 < seen, "{moved} of {seen} conflicts are taken for another place");
    }

    /// What git makes of them is right.
    #[test]
    fn whatever_git_merges_comes_out_as_git_resolves_it() {
        let mut seed = 20_261_224u64;
        let mut random = move |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let mut seen = 0;
        for round in 0..90 {
            let v = random_versions(&mut random);
            let file = merge(&v, &[]);
            let opened = Merge::open(&file, None, &v, &compare).unwrap();
            let count = opened.merge.conflicts.len();
            seen += count;
            assert_eq!(opened.merge.file(&opened.lines, None).0, file, "round {round}");
            let blocks = ConflictBlock::find(&file);
            for (conflict, block) in opened.merge.conflicts.iter().zip(&blocks) {
                assert_eq!(v.ours[conflict.ours.clone()], file[block.ours()], "round {round}");
                assert_eq!(v.theirs[conflict.theirs.clone()], file[block.theirs()], "round {round}");
            }
            for (side, option) in [(ConflictSide::Ours, "--ours"), (ConflictSide::Theirs, "--theirs")] {
                let mut one = opened.clone();
                (0..count).for_each(|i| take(&mut one, &v, i, side));
                assert_eq!(one.merge.file(&one.lines, None).0, merge(&v, &[option]), "round {round} {option}");
            }
            let mut both = opened.clone();
            // From the bottom up, and the incoming side last: the order things are clicked in is nobody's business.
            (0..count).rev().for_each(|i| take(&mut both, &v, i, ConflictSide::Ours));
            (0..count).for_each(|i| take(&mut both, &v, i, ConflictSide::Theirs));
            assert_eq!(both.lines, merge(&v, &["--union"]), "round {round}");

            // The changes on both sides fit the texts, and the result has one place between them.
            for state in [&opened, &both] {
                let left = pinned_hunks(&v.ours, &state.lines, &state.merge.pins(ConflictSide::Ours), &compare).unwrap();
                let right = pinned_hunks(&state.lines, &v.theirs, &state.merge.pins(ConflictSide::Theirs), &compare).unwrap();
                assert_eq!((left.conflicts.len(), right.conflicts.len()), (count, count));
                for (from, to, found) in [(&v.ours, &state.lines, &left), (&state.lines, &v.theirs, &right)] {
                    let (mut l, mut r) = (0, 0);
                    for hunk in &found.hunks {
                        assert_eq!(from[l..hunk.left_start], to[r..hunk.right_start], "round {round}");
                        (l, r) = (hunk.left_end(), hunk.right_end());
                    }
                    assert_eq!(from[l..], to[r..], "round {round}");
                }
                let (a, b) = shared_segments(&left.hunks, &right.hunks, [v.ours.len(), state.lines.len(), v.theirs.len()]);
                let mut next = [0; 4];
                for (a, b) in a.iter().zip(&b) {
                    assert_eq!((a.virtual_start, a.left_start, a.right_start, b.right_start), (next[0], next[1], next[2], next[3]), "round {round}");
                    assert_eq!((b.virtual_start, b.span, b.left_start, b.left_count), (a.virtual_start, a.span, a.right_start, a.right_count));
                    assert_eq!(a.span, a.left_count.max(a.right_count).max(b.right_count));
                    next = [next[0] + a.span, next[1] + a.left_count, next[2] + a.right_count, next[3] + b.right_count];
                }
                assert_eq!(next[1..], [v.ours.len(), state.lines.len(), v.theirs.len()], "round {round}");
            }
        }
        assert!(seen > 40, "{seen} conflicts");
    }
}
