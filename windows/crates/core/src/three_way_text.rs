//! The third text of a file in conflict (#178), beside the two of its document: that one has HEAD's version on the left and
//! the result on the right, and its `incoming` one has the incoming version on the right, and on the left a stand-in for the
//! result, whose text is the document's alone.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::diff::{self, DiffDocument, DiffRequest, Hunk, HunkKind, ReadResult, SideFile, TextBuffer, MAX_TEXT_BYTES};
use crate::git::ChangeKind;
use crate::remote::{ConflictBase, ConflictBlock, ConflictSide};
use crate::syntax::{self, LanguageSpec};
use crate::text_codec;
use crate::text_editing::{self, LineEdit, TextPosition};
use crate::three_way::{pinned_hunks, shared_segments, Answer, Merge, Versions};

/// What goes for all three texts of a file in three panes.
#[derive(Debug)]
pub struct ThreeWayText {
    pub versions: Arc<Versions>,
    merge: Merge,
    /// What git's marker lines call the two sides: `HEAD` and the branch, say; empty when no marker is left to say it.
    pub names: (String, String),
    /// Whether the last line of either side ends with a line break.
    pub ends_lines: (bool, bool),
    /// The conflict each change is, by the change's place: of the document's changes, and of the incoming one's.
    conflicts_of_changes: [HashMap<usize, usize>; 2],
    bands: Vec<Band>,
}

/// How a change shows: as in any comparison, for one git merged by itself; or as a conflict, still open or resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Look {
    Modified,
    Added,
    Deleted,
    Conflict,
    Settled,
}

impl Look {
    pub const ALL: [Look; 5] = [Look::Modified, Look::Added, Look::Deleted, Look::Conflict, Look::Settled];
}

impl From<HunkKind> for Look {
    fn from(kind: HunkKind) -> Self {
        match kind {
            HunkKind::Modified => Look::Modified,
            HunkKind::Added => Look::Added,
            HunkKind::Deleted => Look::Deleted,
        }
    }
}

/// A change as the result shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Band {
    /// Rows of the result; none where it has nothing of the change.
    pub rows: Range<usize>,
    pub look: Look,
}

/// Where there is something to do or to look at next: the rows of the result, and the conflict there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub rows: Range<usize>,
    pub conflict: Option<usize>,
}

/// The changes from HEAD's version to the result, and from the result to the incoming version.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub ours: Vec<Hunk>,
    pub theirs: Vec<Hunk>,
}

/// What a decision about conflicts comes to.
#[derive(Clone, Debug)]
pub struct Decision {
    /// Of the result, from the bottom up: each is given in the text as the ones before it leave it.
    pub edits: Vec<(TextPosition, TextPosition, String)>,
    /// The conflicts once they are made.
    pub merge: Merge,
    /// The topmost row that is decided about, then.
    pub row: usize,
    /// Whether the result ends with a line break from then on; None when that stays as it is.
    pub ends_line: Option<bool>,
}

/// The comparison everything here is shown by.
fn compare(a: &[String], b: &[String], near: &Path) -> Option<Vec<Hunk>> {
    let bytes = |lines: &[String]| {
        let mut out = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out
    };
    diff::compute_hunks(Some(&bytes(a)), Some(&bytes(b)), false, near)
}

/// Both comparisons for a result that reads `result`. None when git could not make them. Blocking.
pub fn changes(versions: &Versions, result: &[String], merge: &Merge, near: &Path) -> Option<Changes> {
    let compare = |a: &[String], b: &[String]| compare(a, b, near);
    let (ours, theirs) = std::thread::scope(|s| {
        let ours = s.spawn(|| pinned_hunks(&versions.ours, result, &merge.pins_for(ConflictSide::Ours, versions, result), &compare));
        let theirs = pinned_hunks(result, &versions.theirs, &merge.pins_for(ConflictSide::Theirs, versions, result), &compare);
        (ours.join().ok().flatten(), theirs)
    });
    let mut changes = Changes { ours: ours?.hunks, theirs: theirs?.hunks };
    diff::add_inline_highlights(&mut changes.ours, &versions.ours, result, false);
    diff::add_inline_highlights(&mut changes.theirs, result, &versions.theirs, false);
    Some(changes)
}

fn place(side: ConflictSide) -> usize {
    if side == ConflictSide::Ours { 0 } else { 1 }
}

impl ThreeWayText {
    pub fn new(versions: Arc<Versions>, merge: Merge, names: (String, String), ends_lines: (bool, bool)) -> Self {
        ThreeWayText { versions, merge, names, ends_lines, conflicts_of_changes: Default::default(), bands: Vec::new() }
    }

    pub fn merge(&self) -> &Merge {
        &self.merge
    }

    /// The changes of both sides as the result shows them, from top to bottom and apart from each other.
    pub fn bands(&self) -> &[Band] {
        &self.bands
    }

    /// The conflict that change `index` of a side is, when it is one.
    pub fn conflict_of_change(&self, index: usize, side: ConflictSide) -> Option<usize> {
        self.conflicts_of_changes[place(side)].get(&index).copied()
    }

    /// How change `index` of a side shows. Green is what the result has more than that side, on both of them.
    pub fn look(&self, index: usize, side: ConflictSide, hunk: &Hunk) -> Look {
        match self.conflict_of_change(index, side) {
            Some(conflict) if self.merge.conflicts[conflict].is_open() => Look::Conflict,
            Some(_) => Look::Settled,
            None if side == ConflictSide::Ours => hunk.kind().into(),
            None => mirrored(hunk.kind()).into(),
        }
    }

    /// Every conflict while one is open, and only those; every change after that.
    pub fn stops(&self) -> Vec<Stop> {
        let conflicts = self.merge.conflicts.iter().enumerate();
        let open: Vec<Stop> = conflicts.filter(|(_, c)| c.is_open()).map(|(i, c)| Stop { rows: c.rows.clone(), conflict: Some(i) }).collect();
        if !open.is_empty() {
            return open;
        }
        self.bands.iter().map(|b| Stop { rows: b.rows.clone(), conflict: None }).collect()
    }

    /// Takes a side's lines into the result, which reads `result`, for each of the conflicts, also where they were left out
    /// before, or leaves them out of it. None when all of it was decided before.
    pub fn decide(&self, indices: &[usize], side: ConflictSide, take: bool, result: &[String]) -> Option<Decision> {
        let conflicts = &self.merge.conflicts;
        let is_undecided = |index: usize| {
            let answer = conflicts.get(index).map(|c| c.answer(side));
            answer == Some(Answer::Open) || (take && answer == Some(Answer::Dropped))
        };
        let mut undecided: Vec<usize> = indices.iter().copied().filter(|&index| is_undecided(index)).collect();
        undecided.sort_unstable();
        undecided.dedup();
        let first = *undecided.first()?;
        let text = self.versions.side(side);
        let mut decision = Decision { edits: Vec::new(), merge: self.merge.clone(), row: conflicts[first].rows.start, ends_line: None };
        if !take {
            undecided.iter().for_each(|&index| decision.merge.drop_side(index, side));
            return Some(decision);
        }
        let mut lines = result.to_vec();
        for &index in undecided.iter().rev() {
            let own = conflicts[index].lines(side);
            let was_empty = decision.merge.is_empty;
            if was_empty && !own.is_empty() {
                // The empty line that is left makes way for the lines, whichever conflict it counts for.
                decision.merge.leave_no_rows();
            }
            let Some(rows) = decision.merge.place(index, side) else { continue };
            let is_last = index == conflicts.len() - 1 && own.end >= text.len();
            if is_last && (rows.end >= lines.len() || was_empty) {
                decision.ends_line = Some(if side == ConflictSide::Ours { self.ends_lines.0 } else { self.ends_lines.1 });
            }
            decision.merge.is_empty = own.is_empty() && (was_empty || rows == (0..lines.len()));
            if let Some((from, to, new)) = text_editing::edit_of_rows(&lines, rows.clone(), &text[own.clone()], was_empty) {
                text_editing::replace(&mut lines, from, to, &new);
                decision.edits.push((from, to, new));
            }
            decision.merge.take(index, side, own.len());
            decision.row = rows.start;
        }
        Some(decision)
    }

    /// A side's changes, moved along with an edit, with every conflict as one of its own, or as none where the result reads as
    /// that side does: as they will be once the texts are compared again. `result` is what the result reads.
    fn with_conflicts_whole(&self, side: ConflictSide, hunks: &[Hunk], result: &[String]) -> Vec<Hunk> {
        let change = |own: Range<usize>, shown: Range<usize>| match side {
            ConflictSide::Ours => Hunk::lines(own.start, own.len(), shown.start, shown.len()),
            ConflictSide::Theirs => Hunk::lines(shown.start, shown.len(), own.start, own.len()),
        };
        let clamped = |r: &Range<usize>, to: &Range<usize>| {
            let start = r.start.clamp(to.start, to.end);
            start..r.end.clamp(start, to.end)
        };
        let mut out = Vec::with_capacity(hunks.len());
        let mut hunks_left = hunks;
        let (mut own, mut shown) = (0, 0);
        for index in 0..=self.merge.conflicts.len() {
            let conflict = self.merge.conflicts.get(index);
            let (lines, rows) = match conflict {
                Some(c) => (c.lines(side), c.rows.clone()),
                None => (self.versions.side(side).len()..self.versions.side(side).len(), result.len()..result.len()),
            };
            // The lines above it, up to the conflict before. A change that reaches into either ends there.
            let above = (own..lines.start.max(own), shown..rows.start.max(shown));
            let (mut whole, mut cut) = (Vec::new(), Vec::new());
            while hunks_left.first().is_some_and(|h| ranges(h, side).0.end < own || ranges(h, side).1.end < shown) {
                hunks_left = &hunks_left[1..];
            }
            for hunk in hunks_left {
                let (a, b) = ranges(hunk, side);
                if a.start > above.0.end || b.start > above.1.end {
                    break;
                }
                let part = (clamped(&a, &above.0), clamped(&b, &above.1));
                if part.0.is_empty() && part.1.is_empty() {
                    continue;
                }
                if part == (a, b) {
                    whole.push(hunk.clone());
                    cut.push(hunk.clone());
                } else {
                    cut.push(change(part.0, part.1));
                }
            }
            // What no change covers has to be as many lines on both sides. An edit may be taken for one a line or two further
            // down where the same lines follow, and is none of theirs.
            let is_even = |hunks: &[Hunk]| {
                let (mut a, mut b) = (above.0.len() as isize, above.1.len() as isize);
                for hunk in hunks {
                    let (own, shown) = ranges(hunk, side);
                    (a, b) = (a - own.len() as isize, b - shown.len() as isize);
                }
                a == b && a >= 0
            };
            if is_even(&cut) {
                out.append(&mut cut);
            } else if is_even(&whole) {
                out.append(&mut whole);
            } else {
                return hunks.to_vec();
            }
            if conflict.is_some() && self.merge.is_pinned(index, side, &self.versions, result) {
                // One that is as it was keeps its highlights.
                let mut same = hunks_left.iter().take_while(|h| ranges(h, side).1.start <= rows.start);
                let known = same.find(|h| ranges(h, side) == (lines.clone(), rows.clone()));
                out.push(known.cloned().unwrap_or_else(|| change(lines.clone(), rows.clone())));
            }
            (own, shown) = (lines.end.max(own), rows.end.max(shown));
        }
        out
    }

    /// Finds which changes the conflicts are, and what the result shows of all of them. `ours` and `theirs` are the changes on
    /// both sides of it.
    fn find_conflicts(&mut self, ours: &[Hunk], theirs: &[Hunk], result: &[String]) {
        for (side, hunks) in [(ConflictSide::Ours, ours), (ConflictSide::Theirs, theirs)] {
            let mut found = HashMap::new();
            let mut next = 0;
            for (index, conflict) in self.merge.conflicts.iter().enumerate() {
                if !self.merge.is_pinned(index, side, &self.versions, result) {
                    continue;
                }
                let (lines, rows) = (conflict.lines(side), conflict.rows.clone());
                let holds = |hunk: &Hunk| {
                    let (own, shown) = ranges(hunk, side);
                    own.start <= lines.start && own.end >= lines.end && shown.start <= rows.start && shown.end >= rows.end
                };
                while hunks.get(next).is_some_and(|h| !holds(h) && ranges(h, side).1.end <= rows.end) {
                    next += 1;
                }
                if hunks.get(next).is_some_and(holds) {
                    found.insert(next, index);
                    next += 1;
                }
            }
            self.conflicts_of_changes[place(side)] = found;
        }
        self.find_bands(ours, theirs);
    }

    fn find_bands(&mut self, ours: &[Hunk], theirs: &[Hunk]) {
        let mut changes: Vec<Band> = Vec::new();
        for (side, hunks) in [(ConflictSide::Ours, ours), (ConflictSide::Theirs, theirs)] {
            for (index, hunk) in hunks.iter().enumerate() {
                if self.conflict_of_change(index, side).is_none() {
                    changes.push(Band { rows: ranges(hunk, side).1, look: self.look(index, side, hunk) });
                }
            }
        }
        changes.sort_by_key(|b| (b.rows.start, b.rows.end));
        // Rows both sides changed are one change.
        let mut joined: Vec<Band> = Vec::new();
        for change in changes {
            match joined.last_mut() {
                Some(last) if change.rows.start < last.rows.end || change.rows == last.rows => {
                    last.rows.end = last.rows.end.max(change.rows.end);
                    if last.look != change.look {
                        last.look = Look::Modified;
                    }
                }
                _ => joined.push(change),
            }
        }
        // What a conflict covers of them is the conflict's.
        let conflicts = self.merge.conflicts.iter();
        let mut conflicts = conflicts.map(|c| Band { rows: c.rows.clone(), look: if c.is_open() { Look::Conflict } else { Look::Settled } }).peekable();
        let mut bands = Vec::with_capacity(joined.len());
        let mut covered = 0;
        for change in joined {
            let mut start = change.rows.start.max(covered);
            while let Some(conflict) = conflicts.next_if(|c| c.rows.start < change.rows.end) {
                if conflict.rows.start > start {
                    bands.push(Band { rows: start..conflict.rows.start, look: change.look });
                }
                start = start.max(conflict.rows.end);
                covered = start;
                bands.push(conflict);
            }
            if start < change.rows.end || (change.rows.is_empty() && start == change.rows.start) {
                bands.push(Band { rows: start..change.rows.end, look: change.look });
            }
        }
        bands.extend(conflicts);
        self.bands = bands;
    }
}

/// The lines a change has in a side's text, and those it has in the result.
fn ranges(hunk: &Hunk, side: ConflictSide) -> (Range<usize>, Range<usize>) {
    let (left, right) = (hunk.left_start..hunk.left_end(), hunk.right_start..hunk.right_end());
    if side == ConflictSide::Ours { (left, right) } else { (right, left) }
}

fn mirrored(kind: HunkKind) -> HunkKind {
    match kind {
        HunkKind::Added => HunkKind::Deleted,
        HunkKind::Deleted => HunkKind::Added,
        HunkKind::Modified => HunkKind::Modified,
    }
}

impl DiffDocument {
    /// Lays the changes on both sides of a file in three panes out beside each other.
    pub fn place_changes(&mut self, changes: Changes) {
        let Some(incoming) = &mut self.incoming else { return };
        let rows = [self.left.len(), self.right.len(), incoming.right.len()];
        // Clamped as `layout` does it: the result may have changed since it was compared.
        fn fitting(mut hunks: Vec<Hunk>, left: usize, right: usize) -> Vec<Hunk> {
            let (mut l, mut r) = (0, 0);
            for h in &mut hunks {
                h.left_start = h.left_start.max(l).min(left);
                h.right_start = h.right_start.max(r).min(right);
                h.left_count = h.left_count.min(left - h.left_start);
                h.right_count = h.right_count.min(right - h.right_start);
                (l, r) = (h.left_end(), h.right_end());
            }
            hunks
        }
        let (ours, theirs) = (fitting(changes.ours, rows[0], rows[1]), fitting(changes.theirs, rows[1], rows[2]));
        let (left, right) = shared_segments(&ours, &theirs, rows);
        incoming.left.stand_in(rows[1]);
        incoming.set_laid_out(theirs, right);
        self.set_laid_out(ours, left);
        self.find_conflicts();
    }

    /// The result was edited: the conflicts and the changes on both sides move along until they are compared again.
    /// `is_composed`: by an input method, which has not typed it yet or takes it out again. That stays within a line, and
    /// decides nothing about a conflict.
    pub(crate) fn follow_merge(&mut self, change: LineEdit, is_composed: bool) {
        let (Some(three), Some(incoming)) = (&mut self.three_way, &self.incoming) else { return };
        if !is_composed {
            three.merge.follow(change);
            three.merge.is_empty = matches!(self.right.lines(), [only] if only.is_empty());
        }
        // The same, seen from the other side.
        let theirs: Vec<Hunk> = incoming.hunks().iter().map(Hunk::mirrored).collect();
        let theirs = text_editing::adjust(&theirs, change).iter().map(Hunk::mirrored).collect();
        self.place_moved(Changes { ours: text_editing::adjust(self.hunks(), change), theirs });
    }

    /// What was decided is what `merge` says, for a text it goes with.
    pub fn restore_merge(&mut self, merge: Merge) {
        let (Some(three), Some(incoming)) = (&mut self.three_way, &self.incoming) else { return };
        three.merge = merge;
        let changes = Changes { ours: self.hunks().to_vec(), theirs: incoming.hunks().to_vec() };
        self.place_moved(changes);
    }

    fn place_moved(&mut self, changes: Changes) {
        let Some(three) = &self.three_way else { return };
        let whole = |side, hunks: &[Hunk]| three.with_conflicts_whole(side, hunks, self.right.lines());
        let (ours, theirs) = (whole(ConflictSide::Ours, &changes.ours), whole(ConflictSide::Theirs, &changes.theirs));
        self.place_changes(Changes { ours, theirs });
    }

    fn find_conflicts(&mut self) {
        let Some(mut three) = self.three_way.take() else { return };
        three.find_conflicts(self.hunks(), self.incoming.as_ref().map_or(&[], |i| i.hunks()), self.right.lines());
        self.three_way = Some(three);
    }
}

/// A file in conflict as three panes show it. None when it is not three texts that can be shown so, or not one that can be
/// typed in: the two panes say what there is, and why.
pub(crate) fn load(request: &DiffRequest, language: &'static LanguageSpec) -> ReadResult<Option<DiffDocument>> {
    if request.kind != Some(ChangeKind::Conflicted) || diff::is_image(&request.path) {
        return Ok(None);
    }
    let path = request.full_path();
    let version = |rev| diff::read_version(rev, &request.path, &request.root);
    let (base, ours, theirs, file) = std::thread::scope(|s| {
        let versions = [ConflictBase::Base.rev(), ConflictSide::Ours.rev(), ConflictSide::Theirs.rev()].map(|rev| s.spawn(move || version(rev)));
        let file = crate::host::read_or_explain(&path);
        let [base, ours, theirs] = versions.map(|v| v.join().unwrap_or_else(|_| Err(String::new())));
        (base, ours, theirs, file)
    });
    let base = base?;
    let (Some(ours), Some(theirs), Some(file)) = (ours?, theirs?, file?) else { return Ok(None) };
    let texts = [base.as_ref(), Some(&ours), Some(&theirs), Some(&file)];
    if texts.into_iter().flatten().any(|data| data.len() > MAX_TEXT_BYTES || text_codec::looks_binary(data)) {
        return Ok(None);
    }
    let (written, mut editing) = diff::make_worktree_side(&file, language, &path, Some(ours.clone()));
    if editing.read_only_reason.is_some() {
        return Ok(None);
    }
    let (left, right) = std::thread::scope(|s| {
        let left = s.spawn(|| diff::make_buffer(Some(&ours), language));
        let right = diff::make_buffer(Some(&theirs), language);
        (left.join().unwrap_or_default(), right)
    });
    let base = base.map(|data| text_codec::split_lines(&text_codec::decode(&data)));
    let versions = Versions { base, ours: left.lines().to_vec(), theirs: right.lines().to_vec() };
    let near = &request.root;
    let Some(opened) = Merge::open(written.lines(), editing.crlf.as_deref(), &versions, &|a, b| compare(a, b, near)) else { return Ok(None) };
    let Some(changes) = changes(&versions, &opened.lines, &opened.merge, near) else { return Ok(None) };
    editing.crlf = opened.crlf;
    let (spans, states) = syntax::highlight_tracking(&opened.lines, language);
    let mut result = TextBuffer::new(opened.lines);
    result.spans = spans;
    result.states = Some(states);

    // The marker lines say what they call either side.
    let name = |mark: char, line: Option<&String>| line.map_or(String::new(), |l| l.trim_start_matches(mark).trim().to_string());
    let blocks = ConflictBlock::find(written.lines());
    let block = blocks.first();
    let names = (name('<', block.map(|b| &written.lines()[b.start])), name('>', block.map(|b| &written.lines()[b.end])));
    let ends_line = |data: &[u8]| text_codec::decode_for_editing(data).is_none_or(|text| text.format.final_newline);

    let mut document = DiffDocument::new(left, result, Vec::new(), language);
    document.editing = Some(editing);
    document.left_file = SideFile::of(Some(&ours));
    document.right_file = SideFile::of(Some(&file));
    document.incoming = Some(Box::new(DiffDocument::new(TextBuffer::default(), right, Vec::new(), language)));
    document.three_way = Some(Box::new(ThreeWayText::new(Arc::new(versions), opened.merge, names, (ends_line(&ours), ends_line(&theirs)))));
    document.place_changes(changes);
    Ok(Some(document))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::diff::{Side, Source};
    use crate::editor_session::{EditKind, EditorSession, Selection};

    /// A repository stopped at the conflicts of `story.txt`, whose three versions are given.
    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Fixture {
        fn new(base: Option<&str>, ours: &str, theirs: &str) -> Self {
            let root = std::env::temp_dir().join(format!("diffcode-panes-{}", diff::unique_name()));
            std::fs::create_dir_all(&root).unwrap();
            let f = Fixture(root);
            f.git(&["init", "-q", "-b", "main"]);
            for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("merge.conflictStyle", "merge"), ("core.autocrlf", "false")] {
                f.git(&["config", key, value]);
            }
            f.commit(base, "Start");
            f.git(&["checkout", "-q", "-b", "other"]);
            f.commit(Some(theirs), "Theirs");
            f.git(&["checkout", "-q", "main"]);
            f.commit(Some(ours), "Ours");
            assert!(!f.run(&["merge", "-q", "other"]).0, "it stops at a conflict");
            f
        }

        fn run(&self, args: &[&str]) -> (bool, String) {
            let out = std::process::Command::new("git").args(["-c", "commit.gpgsign=false"]).args(args).current_dir(&self.0).output().unwrap();
            (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
        }

        fn git(&self, args: &[&str]) -> String {
            let (ok, out) = self.run(args);
            assert!(ok, "git {args:?}");
            out
        }

        fn commit(&self, text: Option<&str>, message: &str) {
            if let Some(text) = text {
                self.write(text);
            }
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        }

        fn write(&self, text: &str) {
            std::fs::write(self.0.join("story.txt"), text).unwrap();
        }

        fn file(&self) -> String {
            std::fs::read_to_string(self.0.join("story.txt")).unwrap()
        }

        fn request(&self, kind: ChangeKind) -> DiffRequest {
            DiffRequest {
                root: self.0.clone(),
                path: "story.txt".into(),
                old_path: None,
                kind: Some(kind),
                source: Source::Worktree { base: "HEAD".into() },
                ignore_whitespace: false,
                index_version: None,
            }
        }

        fn load(&self) -> DiffDocument {
            let doc = diff::load_in_panes(&self.request(ChangeKind::Conflicted), true);
            assert!(doc.three_way.is_some() && doc.incoming.is_some());
            doc
        }

        fn session(&self, doc: &DiffDocument) -> EditorSession {
            EditorSession::new(doc, self.0.clone(), "story.txt".into(), false).unwrap()
        }
    }

    /// Twenty lines, some of them written as something else.
    fn changed(lines: &[(usize, &[&str])]) -> Vec<String> {
        let mut out = Vec::new();
        for n in 1..=20 {
            match lines.iter().find(|(line, _)| *line == n) {
                Some((_, new)) => out.extend(new.iter().map(|s| s.to_string())),
                None => out.push(format!("line {n}")),
            }
        }
        out
    }

    fn text(lines: &[String]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    /// Two conflicts, with a change of either side between them.
    fn ours() -> Vec<String> {
        changed(&[(3, &["three of ours"]), (8, &["eight of ours"]), (17, &[])])
    }

    fn theirs() -> Vec<String> {
        changed(&[(3, &["three of theirs", "and more"]), (12, &["line 12", "twelve and a half"]), (17, &["seventeen of theirs"])])
    }

    /// The result, with the lines that stand where the conflicts are.
    fn resolved(first: &[&str], second: &[&str]) -> Vec<String> {
        changed(&[(3, first), (8, &["eight of ours"]), (12, &["line 12", "twelve and a half"]), (17, second)])
    }

    const OPEN: ([&str; 1], [&str; 1]) = (["line 3"], ["line 17"]);
    const SECOND_AS_MERGED: [&str; 4] = ["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"];

    fn at_two() -> Fixture {
        Fixture::new(Some(&text(&changed(&[]))), &text(&ours()), &text(&theirs()))
    }

    /// What a click on a conflict's button does, as the viewer does it.
    fn answer(doc: &mut DiffDocument, session: &mut EditorSession, indices: &[usize], side: ConflictSide, take: bool) -> bool {
        let three = doc.three_way.as_ref().unwrap();
        let before = three.merge().clone();
        let Some(decision) = three.decide(indices, side, take, doc.right.lines()) else { return false };
        let caret = Selection::caret(TextPosition::new(decision.row, 0));
        if decision.edits.is_empty() {
            session.decided(before, caret);
        } else {
            session.replace_many(doc, &decision.edits, caret, caret);
        }
        doc.restore_merge(decision.merge);
        if let Some(ends_line) = decision.ends_line {
            session.set_final_newline(ends_line);
        }
        true
    }

    /// Both scroll along the same steps, and between them every line of the three texts has its place.
    fn check_steps(doc: &DiffDocument) {
        let incoming = doc.incoming.as_ref().unwrap();
        assert_eq!(incoming.left.len(), doc.right.len());
        assert_eq!(doc.virtual_line_count(), incoming.virtual_line_count());
        assert_eq!(doc.segments().len(), incoming.segments().len());
        let mut next = [0; 4];
        for (a, b) in doc.segments().iter().zip(incoming.segments()) {
            assert_eq!([a.virtual_start, a.left_start, a.right_start, b.right_start], next);
            assert_eq!((b.virtual_start, b.span, b.left_start, b.left_count), (a.virtual_start, a.span, a.right_start, a.right_count));
            next = [next[0] + a.span, next[1] + a.left_count, next[2] + a.right_count, next[3] + b.right_count];
        }
        assert_eq!(next[1..], [doc.left.len(), doc.right.len(), incoming.right.len()]);
        // What no change covers is as many lines on both sides of it.
        for (hunks, left, right) in [(doc.hunks(), doc.left.len(), doc.right.len()), (incoming.hunks(), doc.right.len(), incoming.right.len())] {
            let (mut l, mut r) = (0, 0);
            for hunk in hunks {
                assert_eq!(hunk.left_start - l, hunk.right_start - r, "{hunks:?}");
                (l, r) = (hunk.left_end(), hunk.right_end());
            }
            assert_eq!(left - l, right - r, "{hunks:?}");
        }
        let bands = doc.three_way.as_ref().unwrap().bands();
        assert!(bands.windows(2).all(|b| b[0].rows.end <= b[1].rows.start), "{bands:?}");
    }

    /// What is shown at once after a decision, or after one was taken back, is what comparing the texts again gives.
    fn check_compared(f: &Fixture, doc: &mut DiffDocument) {
        check_steps(doc);
        let shape = |hunks: &[Hunk]| hunks.iter().map(|h| (h.left_start, h.left_count, h.right_start, h.right_count)).collect::<Vec<_>>();
        let state = |doc: &DiffDocument| (shape(doc.hunks()), shape(doc.incoming.as_ref().unwrap().hunks()), doc.three_way.as_ref().unwrap().bands().to_vec());
        let shown = state(doc);
        let three = doc.three_way.as_ref().unwrap();
        let found = changes(&three.versions, doc.right.lines(), three.merge(), &f.0).unwrap();
        doc.place_changes(found);
        assert_eq!(shown, state(doc));
    }

    #[test]
    fn a_file_in_conflict_loads_as_three_texts() {
        let f = at_two();
        let doc = f.load();
        let three = doc.three_way.as_ref().unwrap();
        assert_eq!(doc.left.lines(), ours());
        assert_eq!(doc.right.lines(), resolved(&OPEN.0, &OPEN.1), "the conflicts as the common ancestor has them, without git's markers");
        assert_eq!(doc.incoming.as_ref().unwrap().right.lines(), theirs());
        assert_eq!((three.names.0.as_str(), three.names.1.as_str()), ("HEAD", "other"));
        let rows: Vec<_> = three.merge().conflicts.iter().map(|c| c.rows.clone()).collect();
        assert_eq!(rows, [2..3, 17..18]);
        let band = |rows: Range<usize>, look| Band { rows, look };
        assert_eq!(
            three.bands(),
            [band(2..3, Look::Conflict), band(7..8, Look::Modified), band(12..13, Look::Added), band(17..18, Look::Conflict)]
        );
        assert_eq!(three.stops(), [Stop { rows: 2..3, conflict: Some(0) }, Stop { rows: 17..18, conflict: Some(1) }]);
        // What each side has of them: HEAD's version its own line 8, and nothing where it took line 17 out.
        let looks = |side: ConflictSide, hunks: &[Hunk]| hunks.iter().enumerate().map(|(i, h)| three.look(i, side, h)).collect::<Vec<_>>();
        assert_eq!(looks(ConflictSide::Ours, doc.hunks()), [Look::Conflict, Look::Added, Look::Conflict]);
        assert_eq!(looks(ConflictSide::Theirs, doc.incoming.as_ref().unwrap().hunks()), [Look::Conflict, Look::Modified, Look::Conflict]);
        check_steps(&doc);
        assert_eq!(f.session(&doc).encoded(&doc).unwrap(), f.file().as_bytes(), "written as it is, it is the file as git left it");
    }

    /// Two panes where three texts cannot be shown, or typed in.
    #[test]
    fn others_load_as_two() {
        let f = at_two();
        let check = |three: bool, kind: ChangeKind| assert_eq!(diff::load_in_panes(&f.request(kind), true).three_way.is_some(), three);
        check(true, ChangeKind::Conflicted);
        check(false, ChangeKind::Modified);
        assert!(diff::load(&f.request(ChangeKind::Conflicted)).three_way.is_none(), "nor when three were not asked for");
        // Too long a line to type in, and bytes that are no text.
        f.write(&format!("{}{}\n", f.file(), "x".repeat(text_editing::MAX_LINE_BYTES + 1)));
        check(false, ChangeKind::Conflicted);
        f.write(&format!("{}\0", f.file()));
        check(false, ChangeKind::Conflicted);
        // Added as it is, no version of either side is left to show.
        f.write(&text(&changed(&[])));
        f.git(&["add", "story.txt"]);
        check(false, ChangeKind::Conflicted);
        f.git(&["merge", "--abort"]);
        f.git(&["rm", "-q", "story.txt"]);
        f.git(&["commit", "-q", "-m", "Gone here"]);
        assert!(!f.run(&["merge", "-q", "other"]).0);
        check(false, ChangeKind::Conflicted);
    }

    #[test]
    fn a_side_taken_or_left_out_is_a_step_that_undo_takes_back() {
        let f = at_two();
        let as_merged = f.file();
        let mut doc = f.load();
        let mut session = f.session(&doc);
        let written = |doc: &DiffDocument, session: &EditorSession| String::from_utf8(session.encoded(doc).unwrap()).unwrap();
        let open = |doc: &DiffDocument| doc.three_way.as_ref().unwrap().merge().open_count();

        assert!(answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, true));
        check_compared(&f, &mut doc);
        // The one still open keeps git's markers in the file.
        assert_eq!(written(&doc, &session), text(&resolved(&["three of theirs", "and more"], &SECOND_AS_MERGED)));
        assert!(answer(&mut doc, &mut session, &[0], ConflictSide::Ours, true));
        check_compared(&f, &mut doc);
        let both = text(&resolved(&["three of theirs", "and more", "three of ours"], &SECOND_AS_MERGED));
        assert_eq!(written(&doc, &session), both);
        assert!(!answer(&mut doc, &mut session, &[0], ConflictSide::Ours, true), "it was decided before");
        // Our side of the second has no lines: they go.
        assert!(answer(&mut doc, &mut session, &[1], ConflictSide::Ours, true));
        assert_eq!(written(&doc, &session), text(&resolved(&["three of theirs", "and more", "three of ours"], &[])));
        assert_eq!(open(&doc), 0);
        let settled: Vec<_> = doc.three_way.as_ref().unwrap().bands().iter().filter(|b| b.look == Look::Settled).map(|b| b.rows.clone()).collect();
        assert_eq!(settled, [2..5, 19..19]);
        check_compared(&f, &mut doc);
        assert_eq!(doc.three_way.as_ref().unwrap().stops().len(), 4, "with none open, every change is one to look at");
        check_steps(&doc);

        for count in [1, 1, 2] {
            session.undo(&mut doc).unwrap();
            assert_eq!(open(&doc), count);
            check_compared(&f, &mut doc);
        }
        assert_eq!(doc.right.lines(), resolved(&OPEN.0, &OPEN.1));
        assert_eq!(written(&doc, &session), as_merged);
        session.redo(&mut doc).unwrap();
        session.redo(&mut doc).unwrap();
        assert_eq!(written(&doc, &session), both);
        while session.can_undo() {
            session.undo(&mut doc).unwrap();
        }

        // Left out: with neither, the lines both started from stay.
        assert!(answer(&mut doc, &mut session, &[0], ConflictSide::Ours, false));
        assert_eq!((open(&doc), written(&doc, &session)), (2, as_merged.clone()), "the other side may still be wanted");
        assert!(answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, false));
        assert_eq!((open(&doc), written(&doc, &session)), (1, text(&resolved(&["line 3"], &SECOND_AS_MERGED))));
        session.undo(&mut doc).unwrap();
        assert_eq!((open(&doc), written(&doc, &session)), (2, as_merged.clone()));
        assert_eq!(doc.three_way.as_ref().unwrap().merge().conflicts[0].answer(ConflictSide::Ours), Answer::Dropped);
        session.undo(&mut doc).unwrap();

        // All at once, in one step.
        assert!(answer(&mut doc, &mut session, &[1, 0], ConflictSide::Theirs, true));
        check_compared(&f, &mut doc);
        assert_eq!(written(&doc, &session), text(&resolved(&["three of theirs", "and more"], &["seventeen of theirs"])));
        session.undo(&mut doc).unwrap();
        assert_eq!((session.can_undo(), written(&doc, &session)), (false, as_merged));
    }

    #[test]
    fn the_end_of_the_file_goes_with_the_lines_taken() {
        let f = Fixture::new(Some("one\ntwo\nthree\nfour\nfive\nsix\n"), "one\ntwo\nthree\nfour\nfive\nsix of ours", "one\ntwo\nthree\nfour\nfive\nsix of theirs\n");
        let mut doc = f.load();
        let mut session = f.session(&doc);
        let written = |doc: &DiffDocument, session: &EditorSession| String::from_utf8(session.encoded(doc).unwrap()).unwrap();
        answer(&mut doc, &mut session, &[0], ConflictSide::Ours, true);
        assert_eq!(written(&doc, &session), "one\ntwo\nthree\nfour\nfive\nsix of ours");
        answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, true);
        assert_eq!(written(&doc, &session), "one\ntwo\nthree\nfour\nfive\nsix of ours\nsix of theirs\n");
        session.undo(&mut doc).unwrap();
        assert_eq!(written(&doc, &session), "one\ntwo\nthree\nfour\nfive\nsix of ours");

        // Both sides added it, one of them empty: the result has nothing to start from, and may end as nothing.
        let f = Fixture::new(None, "ours\n", "theirs\nand more\n");
        let mut doc = f.load();
        let mut session = f.session(&doc);
        assert_eq!(doc.right.lines(), [""]);
        answer(&mut doc, &mut session, &[0], ConflictSide::Ours, true);
        assert_eq!(written(&doc, &session), "ours\n");
        answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, true);
        assert_eq!(written(&doc, &session), "ours\ntheirs\nand more\n");
        let f = Fixture::new(Some("one\n"), "", "theirs\nand more\n");
        let mut doc = f.load();
        let mut session = f.session(&doc);
        answer(&mut doc, &mut session, &[0], ConflictSide::Ours, true);
        assert_eq!(written(&doc, &session), "");
        answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, true);
        assert_eq!(written(&doc, &session), "theirs\nand more\n");
    }

    /// The file has git's markers where the result still has a conflict.
    /// An empty line is a line; only of a result with nothing in it, it is none.
    #[test]
    fn a_blank_line_that_both_sides_have_stays() {
        let (ours, theirs) = (ConflictSide::Ours, ConflictSide::Theirs);
        for (base, a, b, sides, wanted) in [
            (None, "\nfoo\n", "\nbar\n", vec![ours], "\nfoo\n"),
            (Some("\n"), "\nfoo\n", "\nbar\n", vec![theirs], "\nbar\n"),
            (None, "foo\n\n", "bar\n\n", vec![ours], "foo\n\n"),
            (None, "\n", "foo\n", vec![ours, theirs], "\nfoo\n"),
            (None, "\n", "foo\n", vec![theirs, ours], "foo\n\n"),
            (Some("one\n"), "", "foo\n", vec![ours, theirs], "foo\n"),
            (None, "foo\n", "bar", vec![ours, theirs], "foo\nbar"),
        ] {
            let f = Fixture::new(base, a, b);
            let mut doc = f.load();
            let mut session = f.session(&doc);
            for side in &sides {
                assert!(answer(&mut doc, &mut session, &[0], *side, true));
                check_steps(&doc);
            }
            assert_eq!(String::from_utf8(session.encoded(&doc).unwrap()).unwrap(), wanted, "{base:?} {a:?} {b:?} {sides:?}");
        }
    }

    #[test]
    fn a_line_of_the_result_has_its_place_in_the_file_and_the_other_way() {
        let f = at_two();
        let doc = f.load();
        let merge = doc.three_way.as_ref().unwrap().merge();
        let (written, result) = (f.file(), resolved(&OPEN.0, &OPEN.1));
        let written: Vec<&str> = written.lines().collect();
        for (row, line) in result.iter().enumerate().filter(|(row, _)| ![2, 17].contains(row)) {
            assert_eq!(written[merge.file_line(row)], line);
            assert_eq!(merge.row_of_file_line(merge.file_line(row)), row);
        }
        assert_eq!((written[merge.file_line(2)], written[merge.file_line(17)]), ("<<<<<<< HEAD", "<<<<<<< HEAD"));
        for (line, text) in written.iter().enumerate() {
            let row = merge.row_of_file_line(line);
            assert!([2, 17].contains(&row) || result[row] == *text, "{line} {text}");
        }
    }

    /// A history goes with the text it was made in, and typing that could not be written with the merge.
    #[test]
    fn steps_and_typing_come_back_over_the_text_they_were_made_in() {
        let f = at_two();
        let mut doc = f.load();
        let mut session = f.session(&doc);
        answer(&mut doc, &mut session, &[0], ConflictSide::Theirs, true);
        assert!(session.history(&doc).is_none(), "it is not written yet");
        let unsaved = session.unsaved(&doc).unwrap();
        let data = session.encoded(&doc).unwrap();
        std::fs::write(f.0.join("story.txt"), &data).unwrap();
        session.did_write(&data);
        let history = session.history(&doc).unwrap();

        // Read again, the lines taken are lines like any other, and the steps say what they were.
        let mut again = f.load();
        assert_eq!(again.right.lines(), doc.right.lines());
        assert_eq!(again.three_way.as_ref().unwrap().merge().conflicts.len(), 1);
        let mut other = f.session(&again);
        assert!(other.adopt(&mut again, history.clone()));
        assert_eq!(again.three_way.as_ref().unwrap().merge().conflicts.len(), 2);
        other.undo(&mut again).unwrap();
        assert_eq!(again.right.lines(), resolved(&OPEN.0, &OPEN.1));
        // The text with the markers in it is another one.
        let mut two = diff::load(&f.request(ChangeKind::Conflicted));
        assert!(!f.session(&two).adopt(&mut two, history));

        // Typing: over the same merge it is what it was, in two panes it has the markers, over a changed file it is a step back.
        f.write(&f.file().replace("three of theirs\nand more", "<<<<<<< HEAD\nthree of ours\n=======\nthree of theirs\nand more\n>>>>>>> other"));
        let mut doc = f.load();
        assert!(unsaved.is_three_way() && unsaved.fits(&doc));
        let mut session = f.session(&doc);
        let caret = Selection::default();
        assert!(!session.resume(&mut doc, unsaved.clone(), caret).1);
        assert_eq!(doc.right.lines(), resolved(&["three of theirs", "and more"], &OPEN.1));
        assert_eq!(doc.three_way.as_ref().unwrap().merge().open_count(), 1);
        session.undo(&mut doc).unwrap();
        assert_eq!(doc.three_way.as_ref().unwrap().merge().open_count(), 2);
        let mut two = diff::load(&f.request(ChangeKind::Conflicted));
        assert!(!unsaved.fits(&two));
        f.session(&two).resume(&mut two, unsaved.clone(), caret);
        assert_eq!(two.right.lines(), resolved(&["three of theirs", "and more"], &SECOND_AS_MERGED));
        f.write(&f.file().replace("line 20", "line 20 by another program"));
        let mut doc = f.load();
        let mut session = f.session(&doc);
        assert!(session.resume(&mut doc, unsaved, caret).1);
        assert_eq!((doc.right.lines().last().unwrap().as_str(), doc.three_way.as_ref().unwrap().merge().open_count()), ("line 20 by another program", 2));
        assert!(!session.is_dirty());
        session.undo(&mut doc).unwrap();
        assert_eq!(doc.right.lines(), resolved(&["three of theirs", "and more"], &OPEN.1));
        assert_eq!(doc.three_way.as_ref().unwrap().merge().open_count(), 1);
    }

    /// Typing anywhere keeps the three texts beside each other until they are compared again, and undone it is as it was.
    #[test]
    fn edits_keep_the_three_texts_beside_each_other() {
        let f = at_two();
        let mut doc = f.load();
        let mut session = f.session(&doc);
        let as_merged = f.file();
        let mut seed = 178u64;
        let mut random = move |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        for round in 0..300 {
            let row = random(doc.right.len());
            let to = (row + random(3)).min(doc.right.len() - 1);
            let from = TextPosition::new(row, random(doc.right.lines()[row].len() + 1));
            let to = TextPosition::new(to, random(doc.right.lines()[to].len() + 1));
            let new = ["", "x", "\n", "two\nlines"][random(4)];
            session.replace(&mut doc, from, to, new, EditKind::Other, Selection::caret(from));
            check_steps(&doc);
            if round % 60 == 0 {
                let three = doc.three_way.as_ref().unwrap();
                let found = changes(&three.versions, doc.right.lines(), three.merge(), &f.0).unwrap();
                doc.place_changes(found);
                check_steps(&doc);
            }
        }
        while session.can_undo() {
            session.undo(&mut doc).unwrap();
        }
        assert_eq!(doc.right.lines(), resolved(&OPEN.0, &OPEN.1));
        assert_eq!(session.encoded(&doc).unwrap(), as_merged.as_bytes());
    }

    /// Whatever is decided, typed and taken back, in texts whose lines turn up all over: every conflict that is compared whole
    /// is one change on each side.
    #[test]
    fn whatever_is_decided_every_conflict_is_a_change_of_its_own() {
        use crate::three_way::tests::{compare, merge, random_versions};
        let mut seed = 20_261_224u64;
        let mut random = move |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let mut decided = 0;
        for round in 0..60 {
            let versions = random_versions(&mut random);
            let file = merge(&versions, &[]);
            let opened = Merge::open(&file, None, &versions, &compare).unwrap();
            let count = opened.merge.conflicts.len();
            if count == 0 {
                continue;
            }
            let buffer = |lines: &[String]| TextBuffer::new(lines.to_vec());
            let mut doc = DiffDocument::new(buffer(&versions.ours), buffer(&opened.lines), Vec::new(), &syntax::PLAIN);
            doc.editing = Some(Default::default());
            doc.incoming = Some(Box::new(DiffDocument::new(TextBuffer::default(), buffer(&versions.theirs), Vec::new(), &syntax::PLAIN)));
            doc.three_way = Some(Box::new(ThreeWayText::new(Arc::new(versions), opened.merge, Default::default(), (true, true))));
            let compare_again = |doc: &mut DiffDocument| {
                let three = doc.three_way.as_ref().unwrap();
                let pins = |side| three.merge.pins_for(side, &three.versions, doc.right.lines());
                let ours = pinned_hunks(doc.left.lines(), doc.right.lines(), &pins(ConflictSide::Ours), &compare).unwrap().hunks;
                let theirs = pinned_hunks(doc.right.lines(), &three.versions.theirs, &pins(ConflictSide::Theirs), &compare).unwrap().hunks;
                doc.place_changes(Changes { ours, theirs });
            };
            compare_again(&mut doc);
            let mut session = EditorSession::new(&doc, PathBuf::new(), String::new(), false).unwrap();
            for step in 0..40 {
                match random(6) {
                    0 | 1 if session.can_undo() => drop(session.undo(&mut doc)),
                    2 if step > 20 => {
                        let row = random(doc.right.len());
                        let at = TextPosition::new(row, random(doc.right.lines()[row].len() + 1));
                        session.replace(&mut doc, at, at, ["x", "\n"][random(2)], EditKind::Other, Selection::caret(at));
                    }
                    _ => {
                        let side = [ConflictSide::Ours, ConflictSide::Theirs][random(2)];
                        decided += usize::from(answer(&mut doc, &mut session, &[random(count)], side, random(4) > 0));
                    }
                }
                check_steps(&doc);
                let three = doc.three_way.as_ref().unwrap();
                for (side, hunks) in [(ConflictSide::Ours, doc.hunks()), (ConflictSide::Theirs, doc.incoming.as_ref().unwrap().hunks())] {
                    let whole: Vec<usize> = (0..count).filter(|&i| three.merge.is_pinned(i, side, &three.versions, doc.right.lines())).collect();
                    let found: Vec<usize> = (0..hunks.len()).filter_map(|i| three.conflict_of_change(i, side)).collect();
                    assert_eq!(found, whole, "round {round} step {step} {side:?}");
                }
                if random(3) == 0 {
                    compare_again(&mut doc);
                }
            }
        }
        assert!(decided > 200, "{decided} decided");
    }

    #[test]
    fn rows_with_nothing_on_a_side_start_where_the_other_side_has_its_lines() {
        let f = at_two();
        let mut doc = f.load();
        let mut session = f.session(&doc);
        answer(&mut doc, &mut session, &[1], ConflictSide::Ours, true);
        // Row 17 is there twice: as the place of the line that was taken out, one line high beside the incoming one, and below it.
        let (start, below) = (doc.virtual_start_of_rows(&(17..17), Side::Right), doc.virtual_start_of_rows(&(17..18), Side::Right));
        assert_eq!(below - start, 1.0);
        assert_eq!(doc.incoming.as_ref().unwrap().virtual_start_of_rows(&(17..17), Side::Left), start);
        // From the result to HEAD's version and back every line comes to itself, but for the one only the incoming side added:
        // the line after it stands for that one.
        let added = doc.right.lines().iter().position(|l| l == "twelve and a half").unwrap();
        for line in 0..doc.right.len() {
            assert_eq!(doc.right_line(doc.left_line(line), Side::Left), if line == added { line + 1 } else { line });
        }
    }
}
