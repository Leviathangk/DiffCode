//! What a series of patches tells of a file (#206): the lines they name, put together into one comparison of the file before the
//! first of them and after the last. Of the lines between there is nothing to show but that something is left out.

use std::ops::Range;
use std::sync::Arc;

use crate::diff::{myers_matches, Hunk};
use crate::text_codec::split_lines;

/// Lines of the file from top to bottom, those before and those after it in one row.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    /// Lines no patch names, the same before and after.
    Unknown(usize),
    Same(Arc<str>),
    Removed(Arc<str>),
    Added(Arc<str>),
}

impl Entry {
    /// How many lines of the file as it is after the patches so far.
    fn count(&self) -> usize {
        match self {
            Entry::Unknown(count) => *count,
            Entry::Same(_) | Entry::Added(_) => 1,
            Entry::Removed(_) => 0,
        }
    }

    fn is_change(&self) -> bool {
        matches!(self, Entry::Removed(_) | Entry::Added(_))
    }
}

/// More lines than any file has: how many follow the last one named is not known either.
const TO_THE_END: usize = usize::MAX / 4;

/// A line is not what the patches before say it is: something else changed the file in between.
struct Mismatch;

#[derive(Clone, Debug)]
pub struct PatchedFile {
    entries: Vec<Entry>,
    /// There was no file before the first patch.
    pub is_new: bool,
    /// There is none after the last.
    pub is_gone: bool,
}

impl Default for PatchedFile {
    fn default() -> Self {
        PatchedFile { entries: vec![Entry::Unknown(TO_THE_END)], is_new: false, is_gone: false }
    }
}

impl PatchedFile {
    // MARK: Patches

    /// The file is written as a whole: a new one, or over one of which every line is known. False otherwise, and nothing
    /// taken in.
    pub fn write(&mut self, text: &str) -> bool {
        let lines = split_lines(text).into_iter().map(|line| Entry::Added(line.into()));
        if self.entries == [Entry::Unknown(TO_THE_END)] {
            self.is_new = true;
            self.entries = lines.collect();
            return true;
        }
        let Some(before) = self.gone_before(None) else { return false };
        self.is_gone = false;
        self.entries = before.into_iter().chain(lines).collect();
        true
    }

    /// The file is deleted; `text` was in it. False, and nothing taken in, when that is not what is known of it.
    pub fn delete(&mut self, text: &str) -> bool {
        let Some(before) = self.gone_before(Some(&split_lines(text))) else { return false };
        self.is_gone = true;
        self.entries = before;
        true
    }

    /// Every line there was before the first patch as one taken out. The ones no patch names come from `now`, the lines of
    /// the file as it is; None when there are such and `now` does not tell them.
    fn gone_before(&self, now: Option<&[String]>) -> Option<Vec<Entry>> {
        let (mut gone, mut at) = (Vec::new(), 0);
        for entry in &self.entries {
            match entry {
                Entry::Unknown(count) => {
                    let now = now?;
                    let end = if *count >= TO_THE_END / 2 { now.len() } else { at + count };
                    gone.extend(now.get(at..end)?.iter().map(|line| Entry::Removed(line.as_str().into())));
                    at = end;
                }
                Entry::Removed(_) => gone.push(entry.clone()),
                Entry::Same(line) | Entry::Added(line) => {
                    if now.is_some_and(|now| now.get(at).is_none_or(|l| **l != **line)) {
                        return None;
                    }
                    if matches!(entry, Entry::Same(_)) {
                        gone.push(Entry::Removed(line.clone()));
                    }
                    at += 1;
                }
            }
        }
        now.is_none_or(|now| at == now.len()).then_some(gone)
    }

    /// Takes in what `git diff` or Codex writes of a change; false, and nothing taken in, when it does not follow on what is
    /// known.
    pub fn apply(&mut self, diff: &str) -> bool {
        let mut next = self.clone();
        let fits = next.take(diff).is_ok();
        if fits {
            *self = next;
        }
        fits
    }

    fn take(&mut self, diff: &str) -> Result<(), Mismatch> {
        // Where the next line of the patch is in the file as it is now, and how far the lines of the patch are from there.
        let (mut at, mut shift, mut is_in_hunk) = (0, 0isize, false);
        for line in split_lines(diff) {
            if let Some((start, count)) = line.strip_prefix("@@").and_then(|_| old_range(&line)) {
                // After line 12 for `12,0`, at line 12 otherwise.
                let first = if count == 0 { start } else { start.saturating_sub(1) };
                at = first.checked_add_signed(shift).ok_or(Mismatch)?;
                is_in_hunk = true;
                continue;
            }
            if !is_in_hunk {
                continue;
            }
            if let Some(text) = line.strip_prefix(' ') {
                self.see(text, at)?;
                at += 1;
            } else if let Some(text) = line.strip_prefix('-') {
                self.remove(text, at)?;
                shift -= 1;
            } else if let Some(text) = line.strip_prefix('+') {
                self.insert(text, at);
                at += 1;
                shift += 1;
            }
            // Anything else is "\ No newline at end of file".
        }
        Ok(())
    }

    /// The entry line `at` is in, and which of its lines it is.
    fn place(&self, at: usize) -> Option<(usize, usize)> {
        let mut first = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            let count = entry.count();
            if at < first + count {
                return Some((index, at - first));
            }
            first += count;
        }
        None
    }

    /// Puts `entry` for the line at `offset` among the unknown ones of an entry.
    fn learn(&mut self, entry: Entry, index: usize, offset: usize) {
        let Entry::Unknown(count) = self.entries[index] else { return };
        let parts = [Entry::Unknown(offset), entry, Entry::Unknown(count - offset - 1)];
        self.entries.splice(index..=index, parts.into_iter().filter(|e| *e != Entry::Unknown(0)));
    }

    fn see(&mut self, text: &str, at: usize) -> Result<(), Mismatch> {
        let (index, offset) = self.place(at).ok_or(Mismatch)?;
        match &self.entries[index] {
            Entry::Unknown(_) => self.learn(Entry::Same(text.into()), index, offset),
            Entry::Same(line) | Entry::Added(line) if **line != *text => return Err(Mismatch),
            _ => {}
        }
        Ok(())
    }

    fn remove(&mut self, text: &str, at: usize) -> Result<(), Mismatch> {
        let (index, offset) = self.place(at).ok_or(Mismatch)?;
        match &self.entries[index] {
            Entry::Unknown(_) => self.learn(Entry::Removed(text.into()), index, offset),
            Entry::Same(line) | Entry::Added(line) if **line != *text => return Err(Mismatch),
            Entry::Same(line) => self.entries[index] = Entry::Removed(line.clone()),
            Entry::Added(_) => {
                self.entries.remove(index);
            }
            Entry::Removed(_) => {}
        }
        Ok(())
    }

    fn insert(&mut self, text: &str, at: usize) {
        let added = Entry::Added(text.into());
        match self.place(at) {
            None => self.entries.push(added),
            Some((index, offset)) => match self.entries[index] {
                Entry::Unknown(count) if offset > 0 => {
                    self.entries.splice(index..=index, [Entry::Unknown(offset), added, Entry::Unknown(count - offset)]);
                }
                _ => self.entries.insert(index, added),
            },
        }
    }

    // MARK: The comparison

    pub fn comparison(&self) -> Comparison {
        let mut made = Comparison::default();
        // The number the next line has before and after.
        let mut next = (1, 1);
        let mut index = 0;
        while let Some(entry) = self.entries.get(index) {
            match entry {
                Entry::Unknown(count) => {
                    index += 1;
                    // Whether there is anything below the last line named, no patch tells.
                    if index < self.entries.len() {
                        made.leave_out();
                    }
                    next = (next.0 + count, next.1 + count);
                }
                Entry::Same(line) => {
                    made.add(std::slice::from_ref(line), std::slice::from_ref(line), &mut next);
                    index += 1;
                }
                Entry::Removed(_) | Entry::Added(_) => {
                    let (mut removed, mut added) = (Vec::new(), Vec::new());
                    for entry in self.entries[index..].iter().take_while(|e| e.is_change()) {
                        match entry {
                            Entry::Removed(line) => removed.push(line.clone()),
                            Entry::Added(line) => added.push(line.clone()),
                            _ => {}
                        }
                        index += 1;
                    }
                    made.change(&removed, &added, &mut next);
                }
            }
        }
        made
    }
}

/// `-12,3` of a line that begins with `@@`.
fn old_range(line: &str) -> Option<(usize, usize)> {
    let old = line.split(' ').find_map(|part| part.strip_prefix('-'))?;
    let (start, count) = old.split_once(',').map_or((old, None), |(start, count)| (start, Some(count)));
    let start = start.parse().ok().filter(|start| *start < TO_THE_END)?;
    Some((start, count.map_or(1, |count| count.parse().unwrap_or(1))))
}

/// The lines of a file that are known on one side, with the number each has in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Side {
    pub lines: Vec<String>,
    /// Counted from 1; 0 where lines are left out.
    pub numbers: Vec<usize>,
}

/// Two sides made of the lines that are known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub left: Side,
    pub right: Side,
    pub hunks: Vec<Hunk>,
}

/// What stands in for the lines that are left out.
pub const LEFT_OUT: &str = "⋯";

impl Comparison {
    pub fn is_empty(&self) -> bool {
        self.left.lines.is_empty() && self.right.lines.is_empty()
    }

    pub fn additions(&self) -> usize {
        self.hunks.iter().map(|h| h.right_count).sum()
    }

    pub fn deletions(&self) -> usize {
        self.hunks.iter().map(|h| h.left_count).sum()
    }

    /// Another comparison of the same file, what came of it after this one.
    pub fn append(&mut self, other: Comparison) {
        if other.is_empty() {
            return;
        }
        self.leave_out();
        let (l, r) = (self.left.lines.len(), self.right.lines.len());
        for (side, more) in [(&mut self.left, other.left), (&mut self.right, other.right)] {
            side.lines.extend(more.lines);
            side.numbers.extend(more.numbers);
        }
        self.hunks.extend(other.hunks.iter().map(|h| Hunk::lines(h.left_start + l, h.left_count, h.right_start + r, h.right_count)));
    }

    /// The same with lines that differ in nothing but white space taken for unchanged.
    pub fn ignoring_whitespace(&self) -> Comparison {
        let bare = |lines: &[String]| -> Vec<String> { lines.iter().map(|l| l.chars().filter(|c| !c.is_whitespace()).collect()).collect() };
        let hunks = self.hunks.iter().flat_map(|h| {
            let (removed, added) = (bare(&self.left.lines[h.left_start..h.left_end()]), bare(&self.right.lines[h.right_start..h.right_end()]));
            changes(&removed, &added).into_iter().map(|(removed, added)| Hunk::lines(h.left_start + removed.start, removed.len(), h.right_start + added.start, added.len()))
        });
        Comparison { left: self.left.clone(), right: self.right.clone(), hunks: hunks.collect() }
    }

    /// Says that lines are left out, unless there are none above: there the first number says it.
    fn leave_out(&mut self) {
        if self.is_empty() {
            return;
        }
        for side in [&mut self.left, &mut self.right] {
            side.lines.push(LEFT_OUT.into());
            side.numbers.push(0);
        }
    }

    fn add(&mut self, before: &[Arc<str>], after: &[Arc<str>], next: &mut (usize, usize)) {
        for (side, lines, number) in [(&mut self.left, before, &mut next.0), (&mut self.right, after, &mut next.1)] {
            side.lines.extend(lines.iter().map(|line| line.to_string()));
            side.numbers.extend(*number..*number + lines.len());
            *number += lines.len();
        }
    }

    /// Lines taken out and others put in at one place.
    fn change(&mut self, removed: &[Arc<str>], added: &[Arc<str>], next: &mut (usize, usize)) {
        let (mut i, mut j) = (0, 0);
        for (old, new) in changes(removed, added) {
            self.add(&removed[i..old.start], &added[j..new.start], next);
            self.hunks.push(Hunk::lines(self.left.lines.len(), old.len(), self.right.lines.len(), new.len()));
            self.add(&removed[old.clone()], &added[new.clone()], next);
            (i, j) = (old.end, new.end);
        }
        self.add(&removed[i..], &added[j..], next);
    }
}

/// What differs between the lines taken out at one place and those put in there: one patch may put back what another took
/// out.
fn changes<T: PartialEq>(removed: &[T], added: &[T]) -> Vec<(Range<usize>, Range<usize>)> {
    let whole = || vec![(0..removed.len(), 0..added.len())];
    if removed.is_empty() || added.is_empty() {
        return whole();
    }
    let Some((same_a, same_b)) = myers_matches(removed, added, 2000) else { return whole() };
    let (mut changes, mut i, mut j) = (Vec::new(), 0, 0);
    while i < removed.len() || j < added.len() {
        let start = (i, j);
        while i < removed.len() && !same_a[i] {
            i += 1;
        }
        while j < added.len() && !same_b[j] {
            j += 1;
        }
        if (i, j) != start {
            changes.push((start.0..i, start.1..j));
        }
        while i < removed.len() && j < added.len() && same_a[i] && same_b[j] {
            (i, j) = (i + 1, j + 1);
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{DiffDocument, RowKind, TextBuffer};
    use crate::syntax::PLAIN;

    /// `-3 text` for a line taken out, `+3`, ` 3/4` for one that stays, `⋯` where lines are left out.
    fn shown(made: &Comparison) -> Vec<String> {
        assert_eq!((made.left.lines.len(), made.right.lines.len()), (made.left.numbers.len(), made.right.numbers.len()));
        let doc = DiffDocument::new(TextBuffer::new(made.left.lines.clone()), TextBuffer::new(made.right.lines.clone()), made.hunks.clone(), &PLAIN);
        let at = |side: &Side, row: Option<u32>| (side.numbers[row.unwrap() as usize], side.lines[row.unwrap() as usize].clone());
        let rows = doc.unified_rows().iter().map(|row| match row.kind {
            RowKind::Removed => {
                let (number, line) = at(&made.left, row.left);
                format!("-{number} {line}")
            }
            RowKind::Added => {
                let (number, line) = at(&made.right, row.right);
                format!("+{number} {line}")
            }
            RowKind::Context => {
                let ((l, line), (r, same)) = (at(&made.left, row.left), at(&made.right, row.right));
                assert_eq!(line, same, "both sides have it");
                if l == 0 { line } else { format!(" {l}/{r} {line}") }
            }
        });
        rows.collect()
    }

    fn patched(patches: &[&str]) -> PatchedFile {
        let mut file = PatchedFile::default();
        for patch in patches {
            assert!(file.apply(patch), "{patch}");
        }
        file
    }

    #[test]
    fn one_patch_shows_what_it_names() {
        let file = patched(&["@@ -10,3 +10,4 @@\n a\n-b\n+B\n+B2\n c\n@@ -40,2 +41,1 @@\n x\n-y\n"]);
        let made = file.comparison();
        assert_eq!(shown(&made), [" 10/10 a", "-11 b", "+11 B", "+12 B2", " 12/13 c", "⋯", " 40/41 x", "-41 y"]);
        assert_eq!((made.additions(), made.deletions()), (2, 2));
        assert!(!file.is_new && !file.is_gone);
    }

    #[test]
    fn patches_of_one_turn_become_one_change() {
        // The numbers of each are those of the file as the one before left it.
        let file = patched(&[
            "@@ -10,2 +10,4 @@\n a\n+one\n+two\n b\n",
            "@@ -11,3 +11,3 @@\n one\n-two\n+TWO\n b\n@@ -30,1 +30,2 @@\n z\n+end\n",
            "@@ -2,1 +2,0 @@\n-early\n",
        ]);
        assert_eq!(shown(&file.comparison()), ["-2 early", "⋯", " 10/9 a", "+10 one", "+11 TWO", " 11/12 b", "⋯", " 28/29 z", "+30 end"]);
    }

    #[test]
    fn what_is_put_back_is_no_change() {
        let mut file = patched(&["@@ -5,3 +5,1 @@\n a\n-b\n-c\n", "@@ -5,1 +5,3 @@\n a\n+b\n+C\n"]);
        assert_eq!(shown(&file.comparison()), [" 5/5 a", " 6/6 b", "-7 c", "+7 C"]);
        assert!(file.apply("@@ -7,1 +7,1 @@\n-C\n+c\n"));
        assert!(file.comparison().hunks.is_empty());
    }

    #[test]
    fn a_new_file_is_wholly_added() {
        let mut file = PatchedFile::default();
        assert!(file.write("a\nb\n") && file.apply("@@ -1,2 +1,3 @@\n a\n-b\n+B\n+c\n"));
        assert!(file.is_new);
        assert_eq!(shown(&file.comparison()), ["+1 a", "+2 B", "+3 c"]);
        assert!(file.write("x\n"), "written once more");
        assert_eq!(shown(&file.comparison()), ["+1 x"]);
        assert!(file.is_new);
    }

    #[test]
    fn a_deleted_file_is_wholly_taken_out() {
        let mut file = PatchedFile::default();
        assert!(file.delete("a\nb\n") && file.is_gone);
        assert_eq!(shown(&file.comparison()), ["-1 a", "-2 b"]);
        // Deleted and written again: only what differs is a change.
        assert!(file.write("a\nB\n"));
        assert!(!file.is_gone && !file.is_new);
        assert_eq!(shown(&file.comparison()), [" 1/1 a", "-2 b", "+2 B"]);

        // Its text also tells the lines a patch before left open, as they were at first.
        let mut changed = patched(&["@@ -2,1 +2,2 @@\n-b\n+B\n+B2\n"]);
        assert!(!changed.delete("a\nother\nB2\nc\n"), "not what the patch left");
        assert!(!changed.delete("a\n") && !changed.delete(""), "less than the patch left");
        assert!(changed.delete("a\nB\nB2\nc\n"));
        assert_eq!(shown(&changed.comparison()), ["-1 a", "-2 b", "-3 c"]);
        assert!(!changed.delete("a\n"), "gone already");
    }

    #[test]
    fn a_patch_that_does_not_follow_is_refused() {
        let mut file = patched(&["@@ -5,2 +5,2 @@\n a\n-b\n+B\n"]);
        let before = file.comparison();
        assert!(!file.apply("@@ -5,2 +5,2 @@\n changed by a script\n-B\n+C\n"));
        assert!(!file.apply("@@ -5,2 +5,1 @@\n a\n-b\n"), "that line is gone");
        assert!(!file.write("all new\n"), "most of the file is not known");
        assert_eq!(file.comparison(), before, "nothing of it was taken in");

        // What came of it after that stands below, by itself.
        let (mut both, later) = (file.comparison(), patched(&["@@ -2,1 +2,1 @@\n-x\n+y\n"]).comparison());
        both.append(later.clone());
        assert_eq!(shown(&both), [" 5/5 a", "-6 b", "+6 B", "⋯", "-2 x", "+2 y"]);
        both.append(PatchedFile::default().comparison());
        assert_eq!(both.left.lines.len(), 4);
        let mut nothing = PatchedFile::default().comparison();
        nothing.append(later);
        assert_eq!(shown(&nothing), ["-2 x", "+2 y"]);
    }

    #[test]
    fn lines_that_differ_in_white_space_alone() {
        let made = patched(&["@@ -3,3 +3,4 @@\n-a b\n-if x\n-end\n+  a  b\n+if (x) {\n+\tend\n+}\n@@ -9,1 +10,1 @@\n-z\n+ z\n"]).comparison();
        assert_eq!(made.hunks.len(), 2);
        let bare = made.ignoring_whitespace();
        assert_eq!(bare.hunks, [Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)]);
        assert_eq!((bare.left, bare.right), (made.left, made.right), "the lines themselves stay");
    }

    #[test]
    fn headers_and_marks_are_no_lines() {
        let file = patched(&["--- a/x\n+++ b/x\n@@ -1 +1 @@ func a() {\n-a\n\\ No newline at end of file\n+-- b\n\\ No newline at end of file\n@@ -3,0 +4,2 @@\n+c\n+\n"]);
        assert_eq!(shown(&file.comparison()), ["-1 a", "+1 -- b", "⋯", "+4 c", "+5 "]);
        let file = patched(&["", "nothing of the kind\n@@ broken @@\n-a\n", "@@ -0,0 +1 @@\n+first\n", "@@ -99999999999999999999 +1 @@\n-a\n"]);
        assert_eq!(shown(&file.comparison()), ["+1 first"]);
        assert!(!PatchedFile::default().apply("@@ -5 +5 @@\n-a\n@@ -1 +0,0 @@\n-b\n@@ -1 +0,0 @@\n-c\n"), "above the first line");
    }

    /// Against git itself: random edits of a file, a patch for each with one line around the changes, as Codex writes them.
    #[test]
    fn random_edits_come_out_as_git_has_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut seed = 20_261_226u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % below
        };
        let diff = |a: &[String], b: &[String]| {
            for (name, lines) in [("a", a), ("b", b)] {
                std::fs::write(dir.path().join(name), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
            }
            let args = ["-c", "core.autocrlf=false", "diff", "--no-index", "--no-color", "--no-ext-diff", "-U1", "a", "b"];
            let out = std::process::Command::new("git").args(args).current_dir(dir.path()).output().unwrap();
            assert!(out.status.code().is_some_and(|code| code < 2), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        for round in 0..12 {
            let first: Vec<String> = (0..1 + random(60)).map(|n| format!("line {}", n % 17)).collect();
            let (mut now, mut file) = (first.clone(), PatchedFile::default());
            for step in 0..1 + random(5) {
                let mut next = now.clone();
                for _ in 0..1 + random(3) {
                    let at = random(next.len() + 1);
                    if at < next.len() && random(2) == 0 {
                        next.remove(at);
                    }
                    if random(2) == 0 {
                        next.insert(at.min(next.len()), format!("new {round}.{step}.{}", random(4)));
                    }
                }
                let patch = diff(&now, &next);
                assert!(file.apply(&patch), "round {round}, step {step}:\n{patch}");
                now = next;
            }
            let made = file.comparison();
            for (side, whole) in [(&made.left, &first), (&made.right, &now)] {
                for (line, number) in side.lines.iter().zip(&side.numbers).filter(|(_, number)| **number > 0) {
                    assert_eq!(*line, whole[number - 1], "line {number} of round {round}");
                }
            }
            // Everything that differs is in it: the changes made to the first text give the last one.
            let mut changed = first.clone();
            for hunk in made.hunks.iter().rev() {
                let old = &made.left.numbers[hunk.left_start..hunk.left_end()];
                // Lines that replace none go by the numbers of the new file, less what was put in above.
                let at = old.first().map_or_else(
                    || {
                        let above = made.hunks.iter().filter(|h| h.right_start < hunk.right_start);
                        let shift: isize = above.map(|h| h.left_count as isize - h.right_count as isize).sum();
                        (made.right.numbers[hunk.right_start] - 1).checked_add_signed(shift).unwrap().min(first.len())
                    },
                    |number| number - 1,
                );
                changed.splice(at..at + old.len(), made.right.lines[hunk.right_start..hunk.right_end()].iter().cloned());
            }
            assert_eq!(changed, now, "round {round}");
        }
    }
}
