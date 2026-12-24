//! The staging-area mode (#35): ticks put files, changes and lines into git's index, and Commit commits what the index
//! has, as plain git does. What the index had is kept each time, so that undo can put it back: a staged version that
//! differs from both HEAD and the working tree is in no file, and would otherwise be gone.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use crate::commit::{amend_target, is_root_commit, partial_content, relocate, staged_alone, trimmed_message, ChangeLine, CommitResult, Sides};
use crate::host::{self, Scratch};
use crate::diff::{self, join_repo_path, Hunk};
use crate::git::{self, ChangeKind, FileChange, EMPTY_TREE, INDEX_REV};
use crate::lang::l;
use crate::lf;
use crate::text_codec;
use crate::working_tree::{self, git_paths, Failure, Record, Result};

/// The index entries of some paths, before and after an operation: `path → "mode,hash"`, None for a path the index
/// did not have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexSnapshot {
    pub before: BTreeMap<String, Option<String>>,
    pub after: BTreeMap<String, Option<String>>,
}

/// `path → "mode,hash"` of what the index has for `paths` (stage 0), None where it has nothing.
pub fn index_entries(paths: &[String], root: &Path) -> Result<BTreeMap<String, Option<String>>> {
    let mut result: BTreeMap<String, Option<String>> = paths.iter().map(|p| (p.clone(), None)).collect();
    for chunk in paths.chunks(400) {
        let mut args: Vec<String> =
            ["--literal-pathspecs", "ls-files", "--stage", "-z", "--"].iter().map(|s| s.to_string()).collect();
        args.extend(chunk.iter().cloned());
        let data = git::run(root, args)?;
        for record in data.split(|&b| b == 0).filter(|r| !r.is_empty()) {
            // "<mode> <hash> <stage>\t<path>"
            let Some(tab) = record.iter().position(|&b| b == b'\t') else { continue };
            let fields = String::from_utf8_lossy(&record[..tab]).into_owned();
            let fields: Vec<&str> = fields.split(' ').collect();
            let path = String::from_utf8_lossy(&record[tab + 1..]).into_owned();
            if fields.len() == 3 && fields[2] == "0" && result.contains_key(&path) {
                result.insert(path, Some(format!("{},{}", fields[0], fields[1])));
            }
        }
    }
    Ok(result)
}

/// Gives the index the entries of `entries`: an entry for each path that has one, none for the others. `env` is added
/// to git's own (`GIT_INDEX_FILE`, for another index than the repository's).
pub fn set_index_entries(entries: &BTreeMap<String, Option<String>>, root: &Path, env: &[(&str, &str)]) -> Result<()> {
    // What goes first: a folder may stand where a file was.
    let absent: Vec<String> = entries.iter().filter(|(_, e)| e.is_none()).map(|(p, _)| p.clone()).collect();
    git_paths(&["update-index", "--force-remove"], &absent, root, env)?;
    // "<mode> <hash> 0\t<path>" each, on standard input: a command line has no room for many.
    let mut lines: Vec<u8> = Vec::new();
    for (path, entry) in entries.iter().filter_map(|(p, e)| Some((p, e.as_ref()?))) {
        lines.extend(format!("{} 0\t{path}\0", entry.replacen(',', " ", 1)).into_bytes());
    }
    if lines.is_empty() {
        return Ok(());
    }
    let mut command = git::cmd(root, ["update-index", "-z", "--index-info"]).stdin(lines);
    for (key, value) in env {
        command = command.env(key, *value);
    }
    command.run()?;
    Ok(())
}

/// Every path a change touches in the index: a rename's old name too.
fn index_paths<'a>(changes: impl IntoIterator<Item = &'a FileChange>) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for change in changes {
        let mut add = |p: &String| {
            if !paths.contains(p) {
                paths.push(p.clone());
            }
        };
        add(&change.path);
        if change.kind == ChangeKind::Renamed {
            if let Some(old) = &change.old_path {
                add(old);
            }
        }
    }
    paths
}

fn is_unborn(root: &Path) -> bool {
    git::run(root, ["rev-parse", "--verify", "--quiet", "HEAD"]).is_err()
}

/// Stages `changes` whole, as they are in the working tree: a deleted file's removal, a new file's addition.
pub fn stage(changes: &[FileChange], root: &Path) -> Result<IndexSnapshot> {
    let paths = index_paths(changes);
    let before = index_entries(&paths, root)?;
    git_paths(&["add", "-A"], &paths, root, &[])?;
    Ok(IndexSnapshot { before, after: index_entries(&paths, root)? })
}

/// Takes `changes` out of the index: it has HEAD's version of them again (nothing, before the first commit).
/// The working tree is not touched.
pub fn unstage(changes: &[FileChange], root: &Path) -> Result<IndexSnapshot> {
    let paths = index_paths(changes);
    let before = index_entries(&paths, root)?;
    if is_unborn(root) {
        git_paths(&["rm", "--cached", "-q", "--ignore-unmatch"], &paths, root, &[])?;
    } else {
        git_paths(&["reset", "-q", "HEAD"], &paths, root, &[])?;
    }
    Ok(IndexSnapshot { before, after: index_entries(&paths, root)? })
}

/// The two versions a change of the staging-area mode compares, as the viewer has them: the index's and the working
/// tree's for an unstaged change, HEAD's and the index's for a staged one.
pub fn staging_sides(change: &FileChange, root: &Path) -> Result<Sides> {
    let staged = change.is_staged();
    let name = change.name();
    let changed = || Failure::new(lf!("“{name}” changed. Look at it again.", "“{name}”变了，请再看一眼。"));
    let has_old = !matches!(change.kind, ChangeKind::Added | ChangeKind::Untracked);
    let has_new = change.kind != ChangeKind::Deleted;
    let mut old = Vec::new();
    let mut new = Vec::new();
    if has_old {
        let (rev, path) = if staged { ("HEAD", change.old_path.as_deref().unwrap_or(&change.path)) } else { (INDEX_REV, change.path.as_str()) };
        old = git::blob(rev, path, root).ok_or_else(changed)?;
    }
    if has_new {
        if staged {
            new = git::blob(INDEX_REV, &change.path, root).ok_or_else(changed)?;
        } else {
            new = host::read_regular(&join_repo_path(root, &change.path))
                .ok_or_else(|| Failure::new(lf!("“{name}” can only be staged whole.", "“{name}”只能整个暂存。")))?;
        }
    }
    if diff::is_utf16(&old) || diff::is_utf16(&new) {
        return Err(Failure::new(l("UTF-16 files can only be staged whole.", "UTF-16 文件只能整个暂存。")));
    }
    let old_text = text_codec::split_lines(&text_codec::decode(&old));
    let new_text = text_codec::split_lines(&text_codec::decode(&new));
    let hunks = if !has_old {
        if new_text.is_empty() {
            Vec::new()
        } else {
            vec![Hunk::lines(0, 0, 0, new_text.len())]
        }
    } else if !has_new {
        if old_text.is_empty() {
            Vec::new()
        } else {
            vec![Hunk::lines(0, old_text.len(), 0, 0)]
        }
    } else {
        diff::compute_hunks(Some(&old), Some(&new), false, root)
            .ok_or_else(|| Failure::new(lf!("Could not compare “{name}”.", "无法比较“{name}”。")))?
    };
    Ok(Sides { old, new, old_text, new_text, hunks })
}

/// Every changed line of `sides`, on both sides.
pub fn change_lines(sides: &Sides) -> HashSet<ChangeLine> {
    let mut lines = HashSet::new();
    for hunk in &sides.hunks {
        for (line, text) in sides.old_text.iter().enumerate().skip(hunk.left_start).take(hunk.left_count) {
            lines.insert(ChangeLine { removed: true, line, text: text.clone() });
        }
        for (line, text) in sides.new_text.iter().enumerate().skip(hunk.right_start).take(hunk.right_count) {
            lines.insert(ChangeLine { removed: false, line, text: text.clone() });
        }
    }
    lines
}

/// Stages or unstages some of a change's lines (those of the diff on screen: the index against the working tree for an
/// unstaged change, HEAD against the index for a staged one), and leaves the rest where it is.
///
/// The index gets a version of the file worked out line by line, as a partial commit does. All of a change's lines
/// stage or unstage the file whole. Fails, changing nothing, when the lines cannot be found in the file as it is now.
pub fn move_lines(lines: &HashSet<ChangeLine>, change: &FileChange, root: &Path) -> Result<IndexSnapshot> {
    let staged = change.is_staged();
    let name = change.name();
    let changed = || Failure::new(lf!("“{name}” changed. Look at it again.", "“{name}”变了，请再看一眼。"));
    let sides = staging_sides(change, root)?;
    let (moved, lost) = relocate(lines, &sides.old_text, &sides.new_text, &sides.hunks);
    let all = change_lines(&sides);
    let picked: HashSet<ChangeLine> = moved.intersection(&all).cloned().collect();
    if lost > 0 || picked.is_empty() {
        return Err(changed());
    }
    if picked == all {
        let whole = std::slice::from_ref(change);
        return if staged { unstage(whole, root) } else { stage(whole, root) };
    }
    // Staging takes the picked lines into the index's version; unstaging leaves them out of it.
    let excluded: HashSet<ChangeLine> = if staged { picked } else { all.difference(&picked).cloned().collect() };
    let data = partial_content(&sides.old, &sides.new, &sides.hunks, &excluded).ok_or_else(changed)?;
    let paths = vec![change.path.clone()];
    let before = index_entries(&paths, root)?;
    let mut mode = before.get(&change.path).cloned().flatten().and_then(|e| e.split(',').next().map(str::to_string));
    if mode.is_none() && staged {
        // A staged deletion: the index has nothing, HEAD has the mode.
        let path = change.old_path.clone().unwrap_or(change.path.clone());
        let line = git::run_string(root, ["--literal-pathspecs", "ls-tree", "HEAD", "--", &path]).unwrap_or_default();
        mode = line.split(' ').next().filter(|m| !m.is_empty()).map(str::to_string);
    }
    let mode = mode.unwrap_or_else(|| disk_mode(&join_repo_path(root, &change.path)).to_string());
    if mode != "100644" && mode != "100755" {
        return Err(Failure::new(lf!("“{name}” can only be staged whole.", "“{name}”只能整个暂存。")));
    }
    // Beside the repository: on another computer (#13), git there reads it.
    let scratch = Scratch::make(root)?;
    let file = scratch.write("part", &data)?;
    // From the working tree, the content goes through the file's filters as `git add` would take it; from HEAD and the
    // index, it is what git keeps already.
    let filter = if staged { "--no-filters".to_string() } else { format!("--path={}", change.path) };
    let hash = git::run_string(root, ["hash-object".to_string(), "-w".into(), filter, file])?.trim().to_string();
    git::run(root, ["update-index".to_string(), "--add".into(), "--cacheinfo".into(), format!("{mode},{hash},{}", change.path)])?;
    Ok(IndexSnapshot { before, after: index_entries(&paths, root)? })
}

/// The mode a new file would be staged with.
fn disk_mode(path: &Path) -> &'static str {
    if crate::ssh::is_remote(path) {
        let executable = host::info(path).is_some_and(|i| i.kind == host::Kind::File && i.executable);
        return if executable { "100755" } else { "100644" };
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false) {
            return "100755";
        }
    }
    let _ = path;
    "100644"
}

/// Puts unstaged changes back to what the index has, in the working tree; the index is not touched.
pub fn rollback_to_index(changes: &[FileChange], root: &Path) -> Result<(Record, Option<Failure>)> {
    let targets: Vec<&FileChange> = changes
        .iter()
        .filter(|c| working_tree::can_roll_back(c) && c.kind != ChangeKind::Conflicted)
        .collect();
    if targets.is_empty() {
        return Err(Failure::new(l("Nothing here can be rolled back.", "这里没有可以回滚的内容。")));
    }
    let mut record = Record::new(root);
    let (submodules, files): (Vec<&FileChange>, Vec<&FileChange>) = targets.into_iter().partition(|c| c.is_submodule);
    let paths: Vec<String> = files.iter().map(|c| c.path.clone()).collect();
    working_tree::keep_copies(&paths, &mut record)?;
    let failure = git_paths(&["checkout"], &paths, root, &[]).err();
    let submodules: Vec<String> = submodules.iter().map(|c| c.path.clone()).collect();
    let failure = failure.or(working_tree::follow(&submodules, &mut record));
    if let Some(failure) = failure.clone().filter(|_| paths.is_empty() && record.submodules.is_empty()) {
        return Err(failure);
    }
    for (entry, after) in record.entries.iter_mut().zip(working_tree::stamps(&paths, root)) {
        entry.after = after;
    }
    Ok((record, failure))
}

/// Rollback in the staging-area mode: a staged change goes back to HEAD, in the index and on disk; an unstaged one to
/// what the index has, on disk only. What the index had comes back with the rest when the record is undone.
pub fn rollback_staging(changes: &[FileChange], root: &Path) -> Result<(Record, Option<Failure>)> {
    // A conflict has nothing staged to go back to: HEAD's version, as in the usual list.
    let to_head: Vec<FileChange> =
        changes.iter().filter(|c| c.is_staged() || c.kind == ChangeKind::Conflicted).cloned().collect();
    let head_paths: HashSet<&str> = to_head.iter().map(|c| c.path.as_str()).collect();
    let to_index: Vec<FileChange> = changes
        .iter()
        .filter(|c| !c.is_staged() && c.kind != ChangeKind::Conflicted && !head_paths.contains(c.path.as_str()))
        .cloned()
        .collect();
    let paths = index_paths(to_head.iter().chain(to_index.iter()));
    let before = index_entries(&paths, root)?;
    let mut record: Option<Record> = None;
    let mut failure: Option<Failure> = None;
    if !to_index.is_empty() {
        let (done, failed) = rollback_to_index(&to_index, root)?;
        record = Some(done);
        failure = failed;
    }
    if !to_head.is_empty() {
        match working_tree::rollback(&to_head, root) {
            Ok((done, failed)) => {
                record = Some(match record.take() {
                    Some(mut first) => {
                        first.entries.extend(done.entries);
                        first.submodules.extend(done.submodules);
                        first.more_directories.extend(done.directory);
                        first.more_directories.extend(done.more_directories);
                        first
                    }
                    None => done,
                });
                failure = failure.or(failed);
            }
            Err(e) if record.is_some() => failure = failure.or(Some(e)),
            Err(e) => return Err(e),
        }
    }
    let mut result = record.ok_or_else(|| Failure::new(l("Nothing here can be rolled back.", "这里没有可以回滚的内容。")))?;
    result.index = Some(Box::new(IndexSnapshot { before, after: index_entries(&paths, root).unwrap_or_default() }));
    Ok((result, failure))
}

/// Gives back what the index had before an operation, for the paths nothing has changed in the index since.
/// Returns the paths given back and how many were left alone.
pub fn restore_index(snapshot: &IndexSnapshot, root: &Path) -> (Vec<String>, usize) {
    let paths: Vec<String> = snapshot.after.keys().cloned().collect();
    let now = index_entries(&paths, root).unwrap_or_default();
    let untouched: BTreeMap<String, Option<String>> = snapshot
        .before
        .iter()
        .filter(|(path, _)| now.contains_key(*path) && now.get(*path) == snapshot.after.get(*path))
        .map(|(p, e)| (p.clone(), e.clone()))
        .collect();
    let skipped = snapshot.before.len() - untouched.len();
    if set_index_entries(&untouched, root, &[]).is_err() {
        return (Vec::new(), snapshot.before.len());
    }
    (untouched.into_keys().collect(), skipped)
}

/// Commits what the index has, as `git commit` does; with `only`, what it has staged for these changes and nothing else,
/// and the rest stays staged. Hooks run.
/// `amend` replaces the last commit with one that has what is staged too, and this message; with nothing staged, only
/// the message changes.
pub fn commit_index(message: &str, only: Option<&[FileChange]>, amend: bool, root: &Path) -> Result<CommitResult> {
    let text = trimmed_message(message)?;
    let count = match only {
        Some(only) => only.len(),
        None => {
            let staged = git::run(root, ["diff", "--cached", "--name-only", "-z", "--no-renames"])?;
            staged.split(|&b| b == 0).filter(|r| !r.is_empty()).count()
        }
    };
    if count == 0 && !amend {
        return Err(Failure::new(l("Stage the files to commit first.", "先暂存要提交的文件。")));
    }
    let amended = if amend { Some(amend_target(root)?) } else { None };
    if let Some(only) = only {
        return staged_alone(only, root)?.commit(text, count, amended, root);
    }
    let scratch = Scratch::make(root)?;
    let message_file = scratch.write("message", format!("{text}\n").as_bytes())?;
    let mut args: Vec<String> = vec!["commit".into(), "--quiet".into(), format!("--file={message_file}")];
    if amend {
        args.push("--amend".into());
    }
    git::run(root, args)?;
    let hash = crate::commit::head(root)?;
    let is_root = is_root_commit(&hash, root)?;
    Ok(CommitResult { hash, is_root, file_count: count, message: text, amended })
}

/// What committing the index would bring, as `git diff --stat --patch` prints it; with `amend`, the whole amended commit.
/// `only` as `commit_index` takes it.
pub fn staged_diff(only: Option<&[FileChange]>, amend: bool, root: &Path) -> Result<String> {
    if let Some(only) = only {
        return staged_alone(only, root)?.diff(amend, root);
    }
    let mut args: Vec<String> =
        ["diff", "--cached", "--no-ext-diff", "--stat", "--patch", "-M"].iter().map(|s| s.to_string()).collect();
    if amend {
        let parent = git::run_string(root, ["rev-parse", "--verify", "--quiet", "HEAD^"]).ok();
        args.push(parent.map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).unwrap_or(EMPTY_TREE.to_string()));
    }
    Ok(git::run_string(root, args)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::Stage;
    use crate::working_tree::tests::{repo, sh};

    fn status(root: &Path) -> git::RepoStatus {
        git::status_with(root, None, true).unwrap()
    }

    fn entry(status: &git::RepoStatus, path: &str, stage: Stage) -> FileChange {
        let list = if stage == Stage::Staged { &status.staged } else { &status.unstaged };
        list.iter().find(|c| c.path == path).unwrap_or_else(|| panic!("{path} {stage:?}")).clone()
    }

    fn write(root: &Path, path: &str, text: &str) {
        std::fs::write(root.join(path), text).unwrap();
    }

    fn read(root: &Path, path: &str) -> String {
        std::fs::read_to_string(root.join(path)).unwrap()
    }

    fn commit_all(root: &Path) {
        sh(root, &["add", "-A"]);
        sh(root, &["commit", "-q", "-m", "Initial import"]);
    }

    fn paths(list: &[FileChange]) -> Vec<&str> {
        let mut v: Vec<&str> = list.iter().map(|c| c.path.as_str()).collect();
        v.sort();
        v
    }

    #[test]
    fn a_staged_deletion_stays_in_the_file_list_but_a_moved_file_does_not() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "gone.txt", "old\n");
        write(root, "a.txt", "a\n");
        commit_all(root);
        sh(root, &["rm", "-q", "gone.txt"]);
        sh(root, &["mv", "a.txt", "b.txt"]);
        let mut files = git::list_files(root);
        files.sort();
        assert_eq!(files, ["b.txt", "gone.txt"]);
    }

    #[test]
    fn a_file_with_both_is_in_both_lists() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "a.txt", "one\ntwo\n");
        write(root, "gone.txt", "bye\n");
        write(root, "old.txt", "moved\n");
        commit_all(root);
        write(root, "a.txt", "ONE\ntwo\n");
        sh(root, &["add", "a.txt"]);
        write(root, "a.txt", "ONE\nTWO\n");
        write(root, "new.txt", "fresh\n");
        sh(root, &["add", "new.txt"]);
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        sh(root, &["mv", "old.txt", "renamed.txt"]);
        write(root, "loose.txt", "untracked\n");

        let s = status(root);
        assert_eq!(paths(&s.staged), ["a.txt", "new.txt", "renamed.txt"]);
        assert_eq!(paths(&s.unstaged), ["a.txt", "gone.txt", "loose.txt"]);
        assert_eq!(entry(&s, "new.txt", Stage::Staged).kind, ChangeKind::Added);
        let renamed = entry(&s, "renamed.txt", Stage::Staged);
        assert_eq!((renamed.kind, renamed.old_path.as_deref()), (ChangeKind::Renamed, Some("old.txt")));
        assert_eq!(entry(&s, "gone.txt", Stage::Unstaged).kind, ChangeKind::Deleted);
        assert_eq!(entry(&s, "loose.txt", Stage::Unstaged).kind, ChangeKind::Untracked);
        let (staged, unstaged) = (entry(&s, "a.txt", Stage::Staged), entry(&s, "a.txt", Stage::Unstaged));
        assert_eq!((staged.additions, staged.deletions), (Some(1), Some(1)));
        assert_eq!((unstaged.additions, unstaged.deletions), (Some(1), Some(1)));
        assert!(staged.index_hash.is_some());
        assert_eq!(s.changes.iter().find(|c| c.path == "a.txt").unwrap().stage, None);
    }

    #[test]
    fn staging_and_unstaging_files_can_be_taken_back() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "a.txt", "one\n");
        commit_all(root);
        write(root, "a.txt", "staged\n");
        sh(root, &["add", "a.txt"]);
        write(root, "a.txt", "newer\n");
        write(root, "new.txt", "fresh\n");

        let s = status(root);
        let snapshot = unstage(&[entry(&s, "a.txt", Stage::Staged)], root).unwrap();
        assert!(status(root).staged.is_empty());
        let mut record = Record::new(root);
        record.index = Some(Box::new(snapshot));
        working_tree::undo(&record);
        assert_eq!(sh(root, &["show", ":a.txt"]), "staged\n");

        let s = status(root);
        let snapshot = stage(&[entry(&s, "new.txt", Stage::Unstaged), entry(&s, "a.txt", Stage::Unstaged)], root).unwrap();
        let s = status(root);
        assert_eq!(paths(&s.staged), ["a.txt", "new.txt"]);
        assert!(s.unstaged.is_empty());
        record.index = Some(Box::new(snapshot));
        working_tree::undo(&record);
        let s = status(root);
        assert_eq!(paths(&s.staged), ["a.txt"]);
        assert_eq!(sh(root, &["show", ":a.txt"]), "staged\n");
        assert_eq!(entry(&s, "new.txt", Stage::Unstaged).kind, ChangeKind::Untracked);
    }

    #[test]
    fn one_change_of_a_file_stages_and_unstages_alone() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        let lines: Vec<String> = (1..=30).map(|n| format!("line {n}")).collect();
        write(root, "a.txt", &(lines.join("\n") + "\n"));
        commit_all(root);
        let mut edited = lines.clone();
        edited[2] = "LINE 3".into();
        edited[25] = "LINE 26".into();
        let edited_text = edited.join("\n") + "\n";
        write(root, "a.txt", &edited_text);

        let line = |removed: bool, line: usize, text: &str| ChangeLine { removed, line, text: text.into() };
        let first: HashSet<ChangeLine> = [line(true, 2, "line 3"), line(false, 2, "LINE 3")].into();
        move_lines(&first, &entry(&status(root), "a.txt", Stage::Unstaged), root).unwrap();
        let index = sh(root, &["show", ":a.txt"]);
        assert!(index.contains("LINE 3\n") && index.contains("line 26\n"));
        assert_eq!(read(root, "a.txt"), edited_text, "the working tree is not touched");

        let second: HashSet<ChangeLine> = [line(true, 25, "line 26"), line(false, 25, "LINE 26")].into();
        move_lines(&second, &entry(&status(root), "a.txt", Stage::Unstaged), root).unwrap();
        assert!(status(root).unstaged.is_empty(), "all of it is staged");
        move_lines(&first, &entry(&status(root), "a.txt", Stage::Staged), root).unwrap();
        let index = sh(root, &["show", ":a.txt"]);
        assert!(index.contains("line 3\n") && index.contains("LINE 26\n"));

        let gone: HashSet<ChangeLine> = [line(false, 2, "nothing like it")].into();
        assert!(move_lines(&gone, &entry(&status(root), "a.txt", Stage::Unstaged), root).is_err());
    }

    #[test]
    fn part_of_a_new_file_and_of_a_staged_deletion() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "gone.txt", "one\ntwo\nthree\n");
        commit_all(root);
        write(root, "new.txt", "a\nb\nc\n");
        sh(root, &["rm", "-q", "gone.txt"]);
        let line = |removed: bool, line: usize, text: &str| ChangeLine { removed, line, text: text.into() };
        let s = status(root);
        move_lines(&[line(false, 0, "a"), line(false, 2, "c")].into(), &entry(&s, "new.txt", Stage::Unstaged), root).unwrap();
        assert_eq!(sh(root, &["show", ":new.txt"]), "a\nc\n");
        move_lines(&[line(true, 1, "two")].into(), &entry(&s, "gone.txt", Stage::Staged), root).unwrap();
        assert_eq!(sh(root, &["show", ":gone.txt"]), "two\n");
        assert!(sh(root, &["ls-files", "-s", "gone.txt"]).starts_with("100644 "));
    }

    #[test]
    fn commit_takes_the_index() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "a.txt", "a\n");
        sh(root, &["add", "a.txt"]);
        write(root, "b.txt", "b\n");
        let first = staged_diff(None, false, root).unwrap();
        assert!(first.contains("+a") && !first.contains("+b"));
        let made = commit_index("Add a", None, false, root).unwrap();
        assert!(made.is_root);
        assert_eq!(made.file_count, 1);
        assert_eq!(sh(root, &["ls-files"]), "a.txt\n");
        assert!(commit_index("Nothing", None, false, root).is_err());

        sh(root, &["add", "b.txt"]);
        let amend_diff = staged_diff(None, true, root).unwrap();
        assert!(amend_diff.contains("+a") && amend_diff.contains("+b"));
        let amended = commit_index("Add a and b", None, true, root).unwrap();
        assert_eq!(amended.amended.as_deref(), Some(made.hash.as_str()));
        assert_eq!(sh(root, &["log", "--format=%s"]), "Add a and b\n");
    }

    /// A project narrowed to a folder commits what is staged in there: as it is staged, not as it is on disk, and what
    /// is staged elsewhere stays staged.
    #[test]
    fn only_some_of_the_index_can_be_committed() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        for (path, text) in [("pay/a.txt", "one\n"), ("pay/gone.txt", "gone\n"), ("pay/old.txt", "moved\nas it\nis\n"), ("other/b.txt", "bee\n"), ("spot", "a file\n")] {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            write(root, path, text);
        }
        commit_all(root);
        write(root, "pay/a.txt", "staged\n");
        write(root, "pay/new.txt", "new\n");
        write(root, "other/b.txt", "BEE\n");
        std::fs::remove_file(root.join("pay/gone.txt")).unwrap();
        std::fs::rename(root.join("pay/old.txt"), root.join("pay/newer name.txt")).unwrap();
        sh(root, &["add", "-A"]);
        write(root, "pay/a.txt", "newer\n");

        let s = status(root);
        let only: Vec<FileChange> = s.staged.iter().filter(|c| c.path.starts_with("pay/")).cloned().collect();
        assert_eq!(paths(&only), ["pay/a.txt", "pay/gone.txt", "pay/new.txt", "pay/newer name.txt"]);
        let diff = staged_diff(Some(&only), false, root).unwrap();
        assert!(diff.contains("+staged") && diff.contains("+new") && diff.contains("rename from pay/old.txt"));
        assert!(!diff.contains("newer\n") && !diff.contains("BEE"));

        let made = commit_index("Pay", Some(&only), false, root).unwrap();
        assert_eq!(made.file_count, 4);
        assert_eq!(sh(root, &["show", "--format=", "--name-status", "HEAD"]), "M\tpay/a.txt\nD\tpay/gone.txt\nA\tpay/new.txt\nR100\tpay/old.txt\tpay/newer name.txt\n");
        assert_eq!(sh(root, &["show", "HEAD:pay/a.txt"]), "staged\n");
        // The rest is as it was: staged elsewhere, and newer on disk here.
        assert_eq!(sh(root, &["diff", "--cached", "--name-status"]), "M\tother/b.txt\n");
        assert_eq!(sh(root, &["diff", "--name-status"]), "M\tpay/a.txt\n");
        assert_eq!(read(root, "pay/a.txt"), "newer\n");

        // Nothing staged there: a commit has nothing to take, an amended one only its message.
        assert!(commit_index("Nothing", Some(&[]), false, root).is_err());
        commit_index("Payments", Some(&[]), true, root).unwrap();
        assert_eq!(sh(root, &["log", "--format=%s", "-n", "1"]), "Payments\n");
        assert_eq!(sh(root, &["diff", "--cached", "--name-status"]), "M\tother/b.txt\n");

        // A folder where a file was.
        std::fs::remove_file(root.join("spot")).unwrap();
        std::fs::create_dir(root.join("spot")).unwrap();
        write(root, "spot/in.txt", "in\n");
        sh(root, &["add", "-A"]);
        let only: Vec<FileChange> = status(root).staged.iter().filter(|c| c.path.starts_with("spot")).cloned().collect();
        commit_index("Spot", Some(&only), false, root).unwrap();
        assert_eq!(sh(root, &["ls-tree", "-r", "--name-only", "HEAD", "spot"]), "spot/in.txt\n");
    }

    #[test]
    fn rollback_sends_staged_to_head_and_unstaged_to_the_index() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        write(root, "a.txt", "one\n");
        write(root, "b.txt", "bee\n");
        commit_all(root);
        write(root, "a.txt", "staged\n");
        sh(root, &["add", "a.txt"]);
        write(root, "a.txt", "newer\n");
        write(root, "b.txt", "BEE staged\n");
        sh(root, &["add", "b.txt"]);
        write(root, "b.txt", "BEE newer\n");

        let s = status(root);
        let targets = [entry(&s, "a.txt", Stage::Unstaged), entry(&s, "b.txt", Stage::Staged), entry(&s, "b.txt", Stage::Unstaged)];
        let (record, failure) = rollback_staging(&targets, root).unwrap();
        assert!(failure.is_none());
        assert_eq!(read(root, "a.txt"), "staged\n");
        assert_eq!(read(root, "b.txt"), "bee\n");
        let s = status(root);
        assert_eq!(paths(&s.staged), ["a.txt"]);
        assert!(s.unstaged.is_empty());

        working_tree::undo(&record);
        assert_eq!(read(root, "a.txt"), "newer\n");
        assert_eq!(read(root, "b.txt"), "BEE newer\n");
        assert_eq!(sh(root, &["show", ":b.txt"]), "BEE staged\n");
        record.discard();
    }
}
