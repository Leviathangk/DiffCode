//! Committing the files ticked in the Changes list (whole, or only some of their lines), and taking that commit back.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::diff::{self, join_repo_path, Hunk};
use crate::git::{self, ChangeKind, FileChange};
use crate::host::{self, Scratch};
use crate::lang::l;
use crate::lf;
use crate::text_codec;
use crate::working_tree::{git_paths, line_ranges, Failure, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitResult {
    pub hash: String,
    /// The first commit of the repository: undoing it leaves the branch unborn.
    pub is_root: bool,
    pub file_count: usize,
    pub message: String,
    /// The commit this one replaced (Amend): undoing brings it back.
    pub amended: Option<String>,
}

impl CommitResult {
    pub fn short_hash(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

pub(crate) fn trimmed_message(message: &str) -> Result<String> {
    let text = message.trim();
    if text.is_empty() {
        return Err(Failure::new(l("Write a commit message first.", "先写提交说明。")));
    }
    Ok(text.to_string())
}

/// The paths a commit of `changes` takes: a rename brings its old path along, or the old file's removal would stay behind.
fn commit_paths<'a>(changes: impl IntoIterator<Item = &'a FileChange>) -> Vec<String> {
    let mut paths = Vec::new();
    for change in changes {
        paths.push(change.path.clone());
        if change.kind == ChangeKind::Renamed {
            if let Some(old) = &change.old_path {
                paths.push(old.clone());
            }
        }
    }
    paths
}

/// HEAD's hash; fails when the branch has no commit yet.
pub fn head(root: &Path) -> git::Result<String> {
    Ok(git::run_string(root, ["rev-parse", "--verify", "HEAD"])?.trim().to_string())
}

/// The commit an amend replaces: HEAD, which must exist.
pub(crate) fn amend_target(root: &Path) -> Result<String> {
    head(root).map_err(|_| Failure::new(l("There is no commit to amend yet.", "还没有可以修改的提交。")))
}

pub(crate) fn is_root_commit(hash: &str, root: &Path) -> Result<bool> {
    let line = git::run_string(root, ["rev-list", "--parents", "-n", "1", hash])?;
    Ok(line.split_whitespace().count() <= 1)
}

/// Commits exactly `changes`, as they are on disk.
///
/// Uses `git commit --only`, so whatever else is staged stays staged and out of this commit.
/// New files are added first (and taken out of the index again if the commit fails, e.g. a hook refuses it).
/// With `amend`, replaces the last commit with one that has these changes too, and this message;
/// with no changes, only the message changes.
pub fn commit(message: &str, changes: &[FileChange], amend: bool, root: &Path) -> Result<CommitResult> {
    let text = trimmed_message(message)?;
    if changes.is_empty() && !amend {
        return Err(Failure::new(l("Tick the files to commit first.", "先勾选要提交的文件。")));
    }
    let paths = commit_paths(changes);
    // A removal the index has staged on purpose (a file git stopped tracking, still on disk): `commit --only` takes the
    // file as it is on disk and would put it back, so this commit is put together in an index of its own.
    if !paths.is_empty() {
        let removed = crate::untrack::staged_removals(root);
        if paths.iter().any(|p| removed.contains(p)) {
            return commit_partial(message, changes, &[], amend, root);
        }
    }
    let amended = if amend { Some(amend_target(root)?) } else { None };
    let untracked: Vec<String> =
        changes.iter().filter(|c| c.kind == ChangeKind::Untracked).map(|c| c.path.clone()).collect();

    // Beside the repository: on another computer (#13), git there reads them.
    let scratch = Scratch::make(root)?;
    let message_file = scratch.write("message", format!("{text}\n").as_bytes())?;
    // NUL-separated, so any file name is passed exactly; no command line is long enough to matter.
    let mut list = paths.join("\0").into_bytes();
    list.push(0);
    let paths_file = scratch.write("paths", &list)?;

    git_paths(&["add"], &untracked, root, &[])?;
    let mut args: Vec<String> = vec![
        "--literal-pathspecs".into(),
        "commit".into(),
        "--quiet".into(),
        "--only".into(),
        format!("--file={message_file}"),
    ];
    if amend {
        args.push("--amend".into());
    }
    // Amending with no files: `--only` and no paths takes nothing that is staged, just the new message.
    if !paths.is_empty() {
        args.push(format!("--pathspec-from-file={paths_file}"));
        args.push("--pathspec-file-nul".into());
    }
    if let Err(e) = git::run(root, args) {
        let _ = git_paths(&["rm", "--cached", "-q", "--ignore-unmatch"], &untracked, root, &[]);
        // Git before 2.25 takes no list of paths from a file (#145): the same commit, put together in an index of its own.
        if lacks_path_list(&e.message()) {
            return commit_partial(message, changes, &[], amend, root);
        }
        return Err(e.into());
    }
    let hash = head(root)?;
    let is_root = is_root_commit(&hash, root)?;
    Ok(CommitResult { hash, is_root, file_count: changes.len(), message: text, amended })
}

/// Git's words for an option it does not know: "error: unknown option `pathspec-from-file=…'".
fn lacks_path_list(message: &str) -> bool {
    message.lines().any(|line| line.contains("unknown option") && line.contains("pathspec-from-file"))
}

/// A changed line of a file, against HEAD: one that HEAD has and the working tree does not (`removed`), or the other
/// way round. Its text comes along, so that a line number that no longer holds it is never trusted.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChangeLine {
    pub removed: bool,
    /// 0-based: in HEAD's version of the file for a removed line, in the working tree's for an added one.
    pub line: usize,
    pub text: String,
}

/// Committing part of a file: some of its changed lines stay out of the commit, and in the working tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartialFile {
    pub change: FileChange,
    pub excluded: HashSet<ChangeLine>,
}

#[derive(Clone, Debug)]
pub struct Sides {
    pub old: Vec<u8>,
    pub new: Vec<u8>,
    pub old_text: Vec<String>,
    pub new_text: Vec<String>,
    /// The exact differences, whitespace included.
    pub hunks: Vec<Hunk>,
}

/// Commits `whole` as they are on disk and `partial` without the lines left out of them; the working tree is not touched.
///
/// The commit is put together in an index of DiffCode's own, started from HEAD, so whatever is staged stays staged
/// and out of it, as with `commit --only`. Afterwards the real index takes what was committed for these paths:
/// the lines left out of a file show as changed still.
/// Nothing happens if a partial file changed in a way its picked lines cannot be found in again.
pub fn commit_partial(
    message: &str,
    whole: &[FileChange],
    partial: &[PartialFile],
    amend: bool,
    root: &Path,
) -> Result<CommitResult> {
    let text = trimmed_message(message)?;
    let amended = if amend { Some(amend_target(root)?) } else { None };
    stage(whole, partial, root)?.commit(text, whole.len() + partial.len(), amended, root)
}

/// What a commit of `whole` and `partial` would bring, as `git diff --stat --patch` prints it: exactly what Commit
/// would put in (#35), staged nowhere but in an index of DiffCode's own. With `amend`, the whole amended commit.
pub fn pending_diff(whole: &[FileChange], partial: &[PartialFile], amend: bool, root: &Path) -> Result<String> {
    stage(whole, partial, root)?.diff(amend, root)
}

/// An index of DiffCode's own, in a folder that goes when this does, holding what a commit would have.
pub(crate) struct StagedIndex {
    scratch: Scratch,
    index_arg: String,
    /// The branch has no commit yet: the index was started empty.
    pub(crate) unborn: bool,
    /// Every path put in, the old path of a rename too.
    paths: Vec<String>,
}

impl StagedIndex {
    fn env(&self) -> [(&str, &str); 1] {
        [("GIT_INDEX_FILE", self.index_arg.as_str())]
    }

    /// Git, pointed at this index.
    pub(crate) fn cmd(&self, root: &Path, args: Vec<String>) -> git::Cmd {
        git::cmd(root, args).env("GIT_INDEX_FILE", self.index_arg.clone())
    }

    /// An index that has what HEAD has, for `paths` to be put in.
    fn from_head(paths: Vec<String>, root: &Path) -> Result<StagedIndex> {
        let scratch = Scratch::make(root)?;
        let mut staged = StagedIndex { index_arg: scratch.arg("index"), scratch, unborn: false, paths };
        let strings = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        staged.unborn = git::run(root, ["rev-parse", "--verify", "--quiet", "HEAD"]).is_err();
        if staged.unborn {
            staged.cmd(root, strings(&["read-tree", "--empty"])).run()?;
            return Ok(staged);
        }
        // Started from a copy of the real index, whose file stamps carry over to the files HEAD has as they are:
        // the commit (and its hooks) then need not read every file of the working tree again.
        let mut started = false;
        if let Ok(real) = git::run_string(root, ["rev-parse", "--git-path", "index"]) {
            let real_index = git::resolved_path_from_git(root, real.trim_end_matches(['\r', '\n']));
            if staged.scratch.copy(&real_index, "index") && staged.cmd(root, strings(&["read-tree", "-m", "HEAD"])).run().is_ok() {
                started = true;
            }
        }
        if !started {
            staged.scratch.remove("index");
            staged.cmd(root, strings(&["read-tree", "HEAD"])).run()?;
        }
        Ok(staged)
    }

    /// Commits this index. The real one follows the commit for the paths put in (as `commit --only` leaves it);
    /// anything else staged stays. `amended`: the commit this one replaces.
    pub(crate) fn commit(&self, message: String, file_count: usize, amended: Option<String>, root: &Path) -> Result<CommitResult> {
        let message_file = self.scratch.write("message", format!("{message}\n").as_bytes())?;
        let mut args = vec!["commit".to_string(), "--quiet".into(), format!("--file={message_file}")];
        if amended.is_some() {
            args.push("--amend".into());
        }
        self.cmd(root, args).run()?;
        let _ = git_paths(&["reset", "--quiet"], &self.paths, root, &[]);
        let hash = head(root)?;
        // An amended first commit is still the first.
        let is_root = self.unborn || is_root_commit(&hash, root)?;
        Ok(CommitResult { hash, is_root, file_count, message, amended })
    }

    /// What committing it would bring, as `git diff --stat --patch` prints it; with `amend`, the whole amended commit.
    pub(crate) fn diff(&self, amend: bool, root: &Path) -> Result<String> {
        let base = if self.unborn {
            git::EMPTY_TREE.to_string()
        } else if amend {
            // The commit an amend replaces brings its own changes along; a first commit has none before it.
            let parent = git::run_string(root, ["rev-parse", "--verify", "--quiet", "HEAD^"]).unwrap_or_default();
            let parent = parent.trim();
            if parent.is_empty() { git::EMPTY_TREE.to_string() } else { parent.to_string() }
        } else {
            "HEAD".to_string()
        };
        let args = ["diff", "--cached", "--no-ext-diff", "--stat", "--patch", "-M", &base];
        let out = self.cmd(root, args.iter().map(|s| s.to_string()).collect()).run()?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
}

/// Puts together, in an index started from HEAD, what the real index has staged for `changes` and nothing else that is
/// staged there: a project narrowed to a folder commits only that folder's. The files on disk do not count.
pub(crate) fn staged_alone(changes: &[FileChange], root: &Path) -> Result<StagedIndex> {
    let staged = StagedIndex::from_head(commit_paths(changes), root)?;
    let entries = crate::staging::index_entries(&staged.paths, root)?;
    crate::staging::set_index_entries(&entries, root, &staged.env())?;
    Ok(staged)
}

/// Puts together, in an index started from HEAD, `whole` as they are on disk and `partial` without the lines left out
/// of them. Fails, changing nothing, if a partial file's picked lines cannot be found in it again, or it is a kind of
/// file that can only be committed whole.
pub(crate) fn stage(whole: &[FileChange], partial: &[PartialFile], root: &Path) -> Result<StagedIndex> {
    // Every partial file's content first: if one cannot be worked out, nothing is done.
    let mut contents: Vec<(String, Vec<u8>)> = Vec::new();
    for file in partial {
        let change = &file.change;
        let sides = partial_sides(change, root)?;
        let (lines, lost) = relocate(&file.excluded, &sides.old_text, &sides.new_text, &sides.hunks);
        let data = if lost == 0 { partial_content(&sides.old, &sides.new, &sides.hunks, &lines) } else { None };
        let Some(data) = data else {
            let name = change.name();
            return Err(Failure::new(lf!(
                "“{name}” changed after its lines were picked. Look at it again before committing.",
                "“{name}”在选好行之后又改过了。请再看一眼再提交。"
            )));
        };
        contents.push((change.path.clone(), data));
    }

    let partial_paths: Vec<String> = contents.iter().map(|(p, _)| p.clone()).collect();
    let staged = StagedIndex::from_head(commit_paths(whole.iter().chain(partial.iter().map(|p| &p.change))), root)?;
    let env = staged.env();
    // The modes HEAD has, for a partial file the working tree no longer has (deleted, in part).
    let head_modes = staged_modes(&partial_paths, root, &env)?;
    // Removals the real index has staged on purpose (files git stopped tracking, left on disk) go in as removals:
    // `add` would take the files back from the disk.
    let removed = if staged.unborn { HashSet::new() } else { crate::untrack::staged_removals(root) };
    let (gone, added): (Vec<String>, Vec<String>) = staged.paths.iter().cloned().partition(|p| removed.contains(p));
    // `-f`: a ticked file git tracks in an ignored folder is added all the same, but `add` fails without it.
    git_paths(&["add", "-A", "-f"], &added, root, &env)?;
    git_paths(&["update-index", "--force-remove"], &gone, root, &env)?;
    let modes = staged_modes(&partial_paths, root, &env)?;
    for (number, (path, data)) in contents.iter().enumerate() {
        let mode = modes.get(path).or_else(|| head_modes.get(path)).map(String::as_str).unwrap_or("100644");
        if mode != "100644" && mode != "100755" {
            let name = crate::util::file_name(path);
            return Err(Failure::new(lf!("“{name}” can only be committed whole.", "“{name}”只能整个提交。")));
        }
        let file = staged.scratch.write(&format!("part{number}"), data)?;
        // `--path`: the content goes through the file's filters (line endings) the way `git add` would take it.
        let hash =
            git::run_string(root, ["hash-object".to_string(), "-w".into(), format!("--path={path}"), file])?
                .trim()
                .to_string();
        staged.cmd(root, vec!["update-index".into(), "--add".into(), "--cacheinfo".into(), format!("{mode},{hash},{path}")]).run()?;
    }
    Ok(staged)
}

/// `path → mode` of the entries the index has for `paths`.
fn staged_modes(paths: &[String], root: &Path, env: &[(&str, &str)]) -> Result<HashMap<String, String>> {
    let mut modes = HashMap::new();
    for chunk in paths.chunks(400) {
        let mut args: Vec<String> =
            ["--literal-pathspecs", "ls-files", "--stage", "-z", "--"].iter().map(|s| s.to_string()).collect();
        args.extend(chunk.iter().cloned());
        let mut c = git::cmd(root, args);
        for (k, v) in env {
            c = c.env(k, *v);
        }
        let data = c.run()?;
        for record in data.split(|&b| b == 0).filter(|r| !r.is_empty()) {
            // "<mode> <hash> <stage>\t<path>"
            let Some(tab) = record.iter().position(|&b| b == b'\t') else { continue };
            let fields = String::from_utf8_lossy(&record[..tab]);
            let Some(mode) = fields.split(' ').next() else { continue };
            modes.insert(String::from_utf8_lossy(&record[tab + 1..]).into_owned(), mode.to_string());
        }
    }
    Ok(modes)
}

/// Finishes a merge that stopped for conflicts. Git commits a merge whole (it refuses a partial one), so this is
/// what the merge staged, conflicts resolved, plus the ticked files, which are added first.
pub fn commit_merge(message: &str, adding: &[FileChange], root: &Path) -> Result<CommitResult> {
    let text = trimmed_message(message)?;
    let paths = commit_paths(adding);
    let scratch = Scratch::make(root)?;
    let message_file = scratch.write("message", format!("{text}\n").as_bytes())?;
    // A deletion or a rename git staged itself (the other side's) is in neither the index nor the working tree: it is
    // already as it goes in, and naming it to `add` would fail (#48).
    let present = crate::working_tree::present_paths(&paths, root)?;
    let paths: Vec<String> = paths.into_iter().filter(|p| present.contains(p)).collect();
    // `-A` also takes a ticked file's deletion.
    git_paths(&["add", "-A"], &paths, root, &[])?;
    git::run(root, ["commit".to_string(), "--quiet".into(), format!("--file={message_file}")])?;
    let hash = head(root)?;
    Ok(CommitResult { hash, is_root: false, file_count: adding.len(), message: text, amended: None })
}

/// Takes back a commit made here: the branch moves back one commit and the changes stay, staged.
/// Refuses when anything has happened since (a new commit, a checkout) or the commit was pushed.
pub fn undo_commit(result: &CommitResult, root: &Path) -> Result<()> {
    let current = git::run_string(root, ["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string());
    if current.as_deref() != Some(result.hash.as_str()) {
        return Err(Failure::new(l(
            "HEAD has moved since that commit, so it was left alone.",
            "这次提交之后 HEAD 已经变了，所以没有撤销。",
        )));
    }
    let remote = git::run_string(root, ["branch", "-r", "--contains", &result.hash])?;
    if !remote.trim().is_empty() {
        return Err(Failure::new(l(
            "That commit has already been pushed, so it was left alone.",
            "这次提交已经推送到远程，所以没有撤销。",
        )));
    }
    if let Some(amended) = &result.amended {
        // The commit that was amended comes back; what the amend added stays, staged.
        git::run(root, ["reset", "--soft", "--quiet", amended])?;
    } else if result.is_root {
        git::run(root, ["update-ref", "-d", "HEAD", &result.hash])?;
    } else {
        git::run(root, ["reset".to_string(), "--soft".into(), "--quiet".into(), format!("{}^", result.hash)])?;
    }
    Ok(())
}

// MARK: - Partial files

/// The two versions a local change compares, as the viewer has them: HEAD's (none for a new file) and the
/// working tree's (none for a deleted one).
pub fn partial_sides(change: &FileChange, root: &Path) -> Result<Sides> {
    let has_old = !matches!(change.kind, ChangeKind::Added | ChangeKind::Untracked);
    let has_new = change.kind != ChangeKind::Deleted;
    let name = change.name();
    let mut old = Vec::new();
    let mut new = Vec::new();
    if has_old {
        old = git::blob("HEAD", change.old_path.as_deref().unwrap_or(&change.path), root)
            .ok_or_else(|| Failure::new(lf!("HEAD has no “{name}”.", "HEAD 里没有“{name}”。")))?;
    }
    if has_new {
        new = host::read_regular(&join_repo_path(root, &change.path))
            .ok_or_else(|| Failure::new(lf!("“{name}” can only be committed whole.", "“{name}”只能整个提交。")))?;
    }
    if diff::is_utf16(&old) || diff::is_utf16(&new) {
        return Err(Failure::new(l("UTF-16 files can only be committed whole.", "UTF-16 文件只能整个提交。")));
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
        diff::compute_hunks(Some(&old), Some(&new), false, root).ok_or_else(|| {
            Failure::new(lf!("Could not compare “{name}” with HEAD.", "无法把“{name}”和 HEAD 比较。"))
        })?
    };
    Ok(Sides { old, new, old_text, new_text, hunks })
}

/// Finds the lines of `excluded` in the two versions as they are now: the working tree's may have been edited since
/// they were picked, moving its lines. An added line is looked for nearby by its text.
///
/// Returns the lines where they are now, and how many could not be found. A removed line that is no longer a change
/// (put back in the working tree) is simply dropped: it stays either way.
pub fn relocate(
    excluded: &HashSet<ChangeLine>,
    old: &[String],
    new: &[String],
    hunks: &[Hunk],
) -> (HashSet<ChangeLine>, usize) {
    if excluded.is_empty() {
        return (HashSet::new(), 0);
    }
    let mut removed_lines = BTreeSet::new();
    let mut added_lines = BTreeSet::new();
    for hunk in hunks {
        removed_lines.extend(hunk.left_start..hunk.left_end());
        added_lines.extend(hunk.right_start..hunk.right_end());
    }
    let mut result = HashSet::new();
    let mut lost = 0;
    let mut missing: Vec<&ChangeLine> = Vec::new();
    for line in excluded {
        if line.removed {
            if old.get(line.line) != Some(&line.text) {
                lost += 1;
                continue;
            }
            if removed_lines.contains(&line.line) {
                result.insert(line.clone());
            }
        } else if new.get(line.line) == Some(&line.text) && added_lines.contains(&line.line) {
            result.insert(line.clone());
        } else {
            missing.push(line);
        }
    }
    if missing.is_empty() {
        return (result, lost);
    }
    // Where each text is an added line now, for the lines that moved.
    let wanted: HashSet<&str> = missing.iter().map(|l| l.text.as_str()).collect();
    let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
    for &index in &added_lines {
        if let Some(text) = new.get(index) {
            if wanted.contains(text.as_str()) {
                places.entry(text.as_str()).or_default().push(index);
            }
        }
    }
    let mut taken: HashSet<usize> = result.iter().filter(|l| !l.removed).map(|l| l.line).collect();
    missing.sort_by_key(|l| l.line);
    for line in missing {
        let nearest = places
            .get(line.text.as_str())
            .and_then(|candidates| {
                candidates.iter().copied().filter(|i| !taken.contains(i)).min_by_key(|&i| i.abs_diff(line.line))
            });
        let Some(nearest) = nearest else {
            lost += 1;
            continue;
        };
        taken.insert(nearest);
        result.insert(ChangeLine { removed: false, line: nearest, text: line.text.clone() });
    }
    (result, lost)
}

/// What a commit takes of a file when the lines of `excluded` stay out of it: the working tree's version (`new`),
/// with each of those lines the way HEAD's (`old`) has it. A removed line stays; an added one does not come.
///
/// Within a change the two sides go row by row, so a modified line that stays out keeps its place among the lines
/// that go in. Bytes are copied as they are, so encodings and line endings stay what they were; only when HEAD's version
/// ends all of its lines another way than `new` does, its lines take the ending of those around them.
/// Returns None when `hunks` do not fit the two versions, or a line of `excluded` does not hold its text.
pub fn partial_content(old: &[u8], new: &[u8], hunks: &[Hunk], excluded: &HashSet<ChangeLine>) -> Option<Vec<u8>> {
    if diff::is_utf16(old) || diff::is_utf16(new) {
        return None;
    }
    let old = &*text_codec::ending_like(old, new);
    let old_lines = line_ranges(old);
    let new_lines = line_ranges(new);
    let old_text = text_codec::split_lines(&text_codec::decode(old));
    let new_text = text_codec::split_lines(&text_codec::decode(new));
    if old_text.len() != old_lines.len() || new_text.len() != new_lines.len() {
        return None;
    }
    let mut kept = HashSet::new();
    let mut dropped = HashSet::new();
    for line in excluded {
        let text = if line.removed { &old_text } else { &new_text };
        if text.get(line.line) != Some(&line.text) {
            return None;
        }
        if line.removed {
            kept.insert(line.line);
        } else {
            dropped.insert(line.line);
        }
    }

    // Only a file's last line may lack its line break; one that is no longer last gets one, in the file's style.
    let has_crlf = |d: &[u8]| d.windows(2).any(|w| w == b"\r\n");
    let newline: &[u8] = if has_crlf(new) || (!new.contains(&b'\n') && has_crlf(old)) { b"\r\n" } else { b"\n" };
    let mut result = Vec::with_capacity(new.len());
    let mut open = false;
    let mut put = |data: &[u8], range: &std::ops::Range<usize>| {
        if open {
            result.extend_from_slice(newline);
        }
        let bytes = &data[range.clone()];
        result.extend_from_slice(bytes);
        open = bytes.last() != Some(&b'\n');
    };

    let (mut old_pos, mut new_pos) = (0usize, 0usize);
    for hunk in hunks {
        if hunk.left_start < old_pos
            || hunk.right_start < new_pos
            || hunk.left_start - old_pos != hunk.right_start - new_pos
            || hunk.left_end() > old_lines.len()
            || hunk.right_end() > new_lines.len()
        {
            return None;
        }
        for range in &new_lines[new_pos..hunk.right_start] {
            put(new, range);
        }
        for row in 0..hunk.left_count.max(hunk.right_count) {
            if row < hunk.left_count && kept.contains(&(hunk.left_start + row)) {
                put(old, &old_lines[hunk.left_start + row]);
            }
            if row < hunk.right_count && !dropped.contains(&(hunk.right_start + row)) {
                put(new, &new_lines[hunk.right_start + row]);
            }
        }
        old_pos = hunk.left_end();
        new_pos = hunk.right_end();
    }
    if old_lines.len() - old_pos != new_lines.len() - new_pos {
        return None;
    }
    for range in &new_lines[new_pos..] {
        put(new, range);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::working_tree::tests::{repo, sh};

    fn added(line: usize, text: &str) -> ChangeLine {
        ChangeLine { removed: false, line, text: text.into() }
    }

    fn removed(line: usize, text: &str) -> ChangeLine {
        ChangeLine { removed: true, line, text: text.into() }
    }

    #[test]
    fn partial_content_keeps_left_out_lines() {
        let old = b"a\nb\nc\n";
        let new = b"a\nB\nc\nd\n";
        let hunks = vec![Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)];
        // Leave out the added "d": only the b → B change goes in.
        let ex: HashSet<_> = [added(3, "d")].into_iter().collect();
        assert_eq!(partial_content(old, new, &hunks, &ex).unwrap(), b"a\nB\nc\n");
        // Leave out the change of b: b stays, B does not come.
        let ex: HashSet<_> = [removed(1, "b"), added(1, "B")].into_iter().collect();
        assert_eq!(partial_content(old, new, &hunks, &ex).unwrap(), b"a\nb\nc\nd\n");
        // A line that no longer holds its text: nothing.
        let ex: HashSet<_> = [added(3, "x")].into_iter().collect();
        assert!(partial_content(old, new, &hunks, &ex).is_none());
    }

    /// Lines left out of a file whose line endings changed end like the rest of it: the commit's version has no mixture.
    #[test]
    fn lines_left_out_end_like_the_others() {
        let hunks = [Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)];
        let ex: HashSet<_> = [removed(1, "b"), added(1, "B")].into_iter().collect();
        assert_eq!(partial_content(b"a\nb\nc\n", b"a\r\nB\r\nc\r\nd\r\n", &hunks, &ex).unwrap(), b"a\r\nb\r\nc\r\nd\r\n");
        assert_eq!(partial_content(b"a\r\nb\r\nc\r\n", b"a\nB\nc\nd\n", &hunks, &ex).unwrap(), b"a\nb\nc\nd\n");
        // Both ways in one of them already: as they are.
        assert_eq!(partial_content(b"a\nb\nc\n", b"a\r\nB\nc\r\nd\r\n", &hunks, &ex).unwrap(), b"a\r\nb\nc\r\nd\r\n");
    }

    #[test]
    fn relocate_follows_moved_lines() {
        let new: Vec<String> = ["new top", "a", "B", "c", "d"].iter().map(|s| s.to_string()).collect();
        let old: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        let hunks = vec![Hunk::lines(0, 0, 0, 1), Hunk::lines(1, 1, 2, 1), Hunk::lines(3, 0, 4, 1)];
        let ex: HashSet<_> = [added(3, "d"), removed(1, "b")].into_iter().collect();
        let (lines, lost) = relocate(&ex, &old, &new, &hunks);
        assert_eq!(lost, 0);
        assert!(lines.contains(&added(4, "d")));
        assert!(lines.contains(&removed(1, "b")));
    }

    /// Git before 2.25 refuses `--pathspec-from-file` (#145), and the commit is put together in an index of its own
    /// instead: the same commit, with the same left staged and changed.
    #[test]
    fn without_a_path_list_the_commit_is_the_same() {
        assert!(lacks_path_list("error: unknown option `pathspec-from-file=C:\\Temp\\paths'\nusage: git commit [<options>] [--] <pathspec>..."));
        assert!(!lacks_path_list("lint: unknown option\nerror: pathspec-from-file"));
        if !git::is_available() {
            return;
        }
        let results: Vec<[String; 5]> = [false, true]
            .into_iter()
            .map(|own_index| {
                let dir = repo();
                let root = dir.path();
                for (name, text) in [("a.txt", "a\n"), ("gone.txt", "gone\n"), ("old.txt", "moved as it is\n"), ("staged.txt", "s\n")] {
                    std::fs::write(root.join(name), text).unwrap();
                }
                sh(root, &["add", "."]);
                sh(root, &["commit", "-q", "-m", "init"]);
                std::fs::write(root.join("a.txt"), "A\n").unwrap();
                std::fs::remove_file(root.join("gone.txt")).unwrap();
                sh(root, &["mv", "old.txt", "new name.txt"]);
                std::fs::write(root.join("fresh.txt"), "fresh\n").unwrap();
                std::fs::write(root.join("staged.txt"), "S\n").unwrap();
                sh(root, &["add", "staged.txt"]);
                std::fs::write(root.join("left.txt"), "left\n").unwrap();
                let status = git::status(root, None).unwrap();
                let ticked: Vec<FileChange> = status.changes.into_iter().filter(|c| !matches!(c.path.as_str(), "staged.txt" | "left.txt")).collect();
                assert_eq!(ticked.len(), 4, "{ticked:?}");
                let result = if own_index { commit_partial("Four", &ticked, &[], false, root) } else { commit("Four", &ticked, false, root) }.unwrap();
                assert_eq!((result.file_count, result.is_root), (4, false));
                [
                    sh(root, &["ls-tree", "-r", "HEAD"]),
                    sh(root, &["log", "--format=%s"]),
                    sh(root, &["status", "--porcelain"]),
                    sh(root, &["diff", "--cached", "--name-status"]),
                    sh(root, &["ls-files", "-s"]),
                ]
            })
            .collect();
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0][3].trim(), "M\tstaged.txt");
    }

    #[test]
    fn commit_partial_and_undo() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("f.txt"), "a\nb\nc\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "init"]);
        std::fs::write(root.join("f.txt"), "a\nB\nc\nd\n").unwrap();
        std::fs::write(root.join("other.txt"), "o\n").unwrap();
        let status = git::status(root, None).unwrap();
        let f = status.changes.iter().find(|c| c.path == "f.txt").unwrap().clone();
        let other = status.changes.iter().find(|c| c.path == "other.txt").unwrap().clone();
        let partial = PartialFile { change: f, excluded: [added(3, "d")].into_iter().collect() };
        let result = commit_partial("Part", &[other], &[partial], false, root).unwrap();
        assert!(!result.is_root);
        assert_eq!(sh(root, &["show", "HEAD:f.txt"]), "a\nB\nc\n");
        assert_eq!(sh(root, &["show", "HEAD:other.txt"]), "o\n");
        // The working tree is untouched and the left-out line still shows as a change.
        assert_eq!(std::fs::read_to_string(root.join("f.txt")).unwrap(), "a\nB\nc\nd\n");
        let after = git::status(root, None).unwrap();
        assert_eq!(after.changes.len(), 1);
        assert_eq!(after.changes[0].path, "f.txt");

        undo_commit(&result, root).unwrap();
        assert_eq!(sh(root, &["log", "--format=%s"]).trim(), "init");
    }

    /// The same where the repository's own rules have CRLF in the working tree and LF in git: only the change that was
    /// ticked is in the commit.
    #[test]
    fn commit_partial_where_the_repository_converts_line_endings() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join(".gitattributes"), "* text eol=crlf\n").unwrap();
        std::fs::write(root.join("f.txt"), "a\r\nb\r\nc\r\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "init"]);
        std::fs::write(root.join("f.txt"), "a\r\nB\r\nc\r\nd\r\n").unwrap();
        let change = git::status(root, None).unwrap().changes.remove(0);
        assert_eq!(partial_sides(&change, root).unwrap().hunks, [Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)]);
        let partial = PartialFile { change, excluded: [removed(1, "b"), added(1, "B")].into_iter().collect() };
        commit_partial("Part", &[], &[partial], false, root).unwrap();
        assert_eq!(sh(root, &["show", "HEAD:f.txt"]), "a\nb\nc\nd\n");
        assert_eq!(sh(root, &["diff", "--numstat"]), "1\t1\tf.txt\n");
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"a\r\nB\r\nc\r\nd\r\n");
    }

    /// A merge whose other side deleted a file: git staged the deletion, so the file is in neither the index nor the
    /// working tree, and adding it by name failed with "pathspec did not match" (#48). So did a rename's old path.
    #[test]
    fn merge_commit_keeps_what_git_already_staged() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("legacy.txt"), "old\n").unwrap();
        std::fs::write(root.join("conflict.txt"), "line\n").unwrap();
        std::fs::write(root.join("moved.txt"), "moved\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "init"]);
        sh(root, &["checkout", "-q", "-b", "incoming"]);
        sh(root, &["rm", "-q", "legacy.txt"]);
        sh(root, &["mv", "moved.txt", "renamed.txt"]);
        std::fs::write(root.join("conflict.txt"), "theirs\n").unwrap();
        sh(root, &["commit", "-q", "-am", "incoming"]);
        sh(root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("conflict.txt"), "ours\n").unwrap();
        sh(root, &["commit", "-q", "-am", "main"]);
        // Stops on the conflict.
        assert!(git::cmd(root, ["merge", "-q", "--no-ff", "incoming"]).run().is_err());
        std::fs::write(root.join("conflict.txt"), "both\n").unwrap();
        sh(root, &["add", "conflict.txt"]);
        // And something of the user's own, ticked too.
        std::fs::write(root.join("notes.txt"), "mine\n").unwrap();

        let changes = git::status(root, None).unwrap().changes;
        assert!(changes.iter().any(|c| c.path == "legacy.txt"), "{changes:?}");
        commit_merge("Merge incoming", &changes, root).unwrap();
        assert_eq!(sh(root, &["rev-list", "--parents", "-n", "1", "HEAD"]).split_whitespace().count(), 3);
        assert_eq!(sh(root, &["show", "HEAD:conflict.txt"]), "both\n");
        assert_eq!(sh(root, &["show", "HEAD:renamed.txt"]), "moved\n");
        assert_eq!(sh(root, &["show", "HEAD:notes.txt"]), "mine\n");
        for gone in ["legacy.txt", "moved.txt"] {
            assert!(git::cmd(root, ["cat-file", "-e", &format!("HEAD:{gone}")]).run().is_err(), "{gone}");
        }
    }

    #[test]
    fn whole_commit_takes_only_the_ticked_files() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        std::fs::write(root.join("b.txt"), "b\n").unwrap();
        sh(root, &["add", "b.txt"]);
        let status = git::status(root, None).unwrap();
        let a = status.changes.iter().find(|c| c.path == "a.txt").unwrap().clone();
        let result = commit("First\n\n", &[a], false, root).unwrap();
        assert!(result.is_root);
        assert_eq!(result.message, "First");
        assert_eq!(sh(root, &["show", "--name-only", "--format=", "HEAD"]).trim(), "a.txt");
        // b.txt stays staged and out of the commit.
        assert!(sh(root, &["diff", "--cached", "--name-only"]).contains("b.txt"));
        undo_commit(&result, root).unwrap();
        assert!(git::run(root, ["rev-parse", "--verify", "--quiet", "HEAD"]).is_err());
    }

    #[test]
    fn the_pending_diff_is_what_commit_would_put_in() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        let first = git::status(root, None).unwrap().changes;
        assert!(pending_diff(&first, &[], false, root).unwrap().contains("+a"), "a first commit: everything");
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "init"]);
        std::fs::write(root.join("f.txt"), "one\ntwo\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "Add f"]);
        std::fs::write(root.join("f.txt"), "ONE\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("new.txt"), "brand new\n").unwrap();
        std::fs::write(root.join("a.txt"), "a changed\n").unwrap();
        let status = git::status(root, None).unwrap();
        let find = |p: &str| status.changes.iter().find(|c| c.path == p).unwrap().clone();
        let partial = PartialFile { change: find("f.txt"), excluded: [added(2, "three")].into_iter().collect() };
        let diff = pending_diff(&[find("new.txt")], std::slice::from_ref(&partial), false, root).unwrap();
        assert!(diff.contains("+brand new") && diff.contains("+ONE"));
        assert!(!diff.contains("three"), "a line left out");
        assert!(!diff.contains("a changed"), "a file not ticked");
        assert!(diff.contains("2 files changed"), "the summary comes first");
        assert_eq!(sh(root, &["diff", "--cached", "--name-only"]), "", "nothing staged on the way");
        // Amending: the last commit's own changes come along.
        let amended = pending_diff(&[find("new.txt")], &[], true, root).unwrap();
        assert!(amended.contains("+one") && amended.contains("+brand new"));
        assert!(!amended.contains("+a"));
    }
}
