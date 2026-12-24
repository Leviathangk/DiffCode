//! Branches, remotes, git's interrupted operations and conflicts. Each runs git as the user would in a terminal;
//! nothing here forces anything (no `--force`, no `reset --hard`), but for taking one side of a conflict, which drops
//! what the file has.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::git::{self, cmd, parse_log, run, run_string, ChangeKind, Commit, FileChange, Result, LOG_FORMAT};
use crate::lang::l;
use crate::submodule::{self, Obstacle};
use crate::working_tree::Failure;

/// What git is in the middle of: a merge, rebase, cherry-pick or revert that stopped for the user to resolve conflicts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RepoOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl RepoOperation {
    /// "Merging", for the banner over the Changes list.
    pub fn title(self) -> String {
        match self {
            RepoOperation::Merge => l("Merging", "正在合并"),
            RepoOperation::Rebase => l("Rebasing", "正在变基"),
            RepoOperation::CherryPick => l("Cherry-picking", "正在拣选"),
            RepoOperation::Revert => l("Reverting", "正在还原"),
        }
    }

    /// The git command that continues or abandons it.
    pub fn command(self) -> &'static str {
        match self {
            RepoOperation::Merge => "merge",
            RepoOperation::Rebase => "rebase",
            RepoOperation::CherryPick => "cherry-pick",
            RepoOperation::Revert => "revert",
        }
    }
}

/// How a pull joins the branch with what came in, when they have both moved on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    /// Whatever the user's git settings say (`pull.rebase`, `pull.ff`).
    Configured,
    Merge,
    Rebase,
}

/// The repository's own directory: `.git`, or a linked worktree's directory inside the main one.
pub fn git_directory(dir: &Path) -> Option<PathBuf> {
    let out = run_string(dir, ["rev-parse", "--absolute-git-dir"]).ok()?;
    let p = out.trim();
    if p.is_empty() { None } else { Some(git::path_from_git(dir, p)) }
}

const OPERATION_MARKERS: [&str; 5] = ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"];

/// What git is in the middle of, from the marker files it keeps in its directory.
pub fn operation(git_directory: &Path) -> Option<RepoOperation> {
    state(git_directory).0
}

/// Prints the linked work trees whose folders are there, as git keeps them in its directory (`worktrees/<name>/gitdir`
/// names the `.git` file of one, from there when it is not a whole path).
const LOOK_FOR_WORKTREES: &str = r#"for n in worktrees/*/gitdir; do
  [ -f "$n" ] || continue
  g=
  IFS= read -r g <"$n"
  case $g in /*|[A-Za-z]:*) at=$g;; *) at=${n%/gitdir}/$g;; esac
  [ -e "$at" ] && printf 'worktree %s\n' "$g"
done"#;

/// `operation`; and, on another computer (#13), the linked work trees git has there (#166), as text that changes when
/// one comes, goes or moves. A folder there cannot be watched, and one command looks for all of it: a new work tree is
/// noticed at the next look, without a round trip of its own. None for the second here, or when it could not be asked.
pub fn state(git_directory: &Path) -> (Option<RepoOperation>, Option<String>) {
    let Some(at) = crate::ssh::location(git_directory) else {
        return (operation_from(|name| git_directory.join(name).exists()), None);
    };
    let script = format!(
        "cd -- {} || exit 3\nfor n in {}; do [ -e \"$n\" ] && echo \"$n\"; done\n{LOOK_FOR_WORKTREES}\nexit 0",
        crate::ssh::quote(&at.path),
        OPERATION_MARKERS.join(" ")
    );
    let Some(reply) = crate::ssh::run(&at.target, &script, None).ok().filter(|r| r.status == 0) else { return (None, None) };
    let text = reply.output_text();
    let found: Vec<&str> = text.lines().collect();
    let worktrees: Vec<&str> = found.iter().filter_map(|line| line.strip_prefix("worktree ")).collect();
    (operation_from(|name| found.contains(&name)), Some(worktrees.join("\n")))
}

fn operation_from(exists: impl Fn(&str) -> bool) -> Option<RepoOperation> {
    if exists("rebase-merge") || exists("rebase-apply") {
        return Some(RepoOperation::Rebase);
    }
    if exists("MERGE_HEAD") {
        return Some(RepoOperation::Merge);
    }
    if exists("CHERRY_PICK_HEAD") {
        return Some(RepoOperation::CherryPick);
    }
    if exists("REVERT_HEAD") {
        return Some(RepoOperation::Revert);
    }
    None
}

/// The message git prepared for the commit that finishes a merge (`MERGE_MSG`), without its comment lines.
pub fn prepared_message(git_directory: &Path) -> Option<String> {
    let text = String::from_utf8(crate::host::read(&git_directory.join("MERGE_MSG"))?).ok()?;
    let kept: Vec<&str> = text.split('\n').filter(|l| !l.starts_with('#')).collect();
    let message = kept.join("\n").trim().to_string();
    if message.is_empty() { None } else { Some(message) }
}

// MARK: Branches

/// Why `name` cannot be a new branch, or None when it can. Mirrors `git check-ref-format --branch`, without a process.
pub fn branch_name_problem(name: &str, existing: &std::collections::HashSet<String>) -> Option<String> {
    let trimmed = name.trim_matches(' ');
    if trimmed.is_empty() {
        return Some(l("Type a name", "请输入名称"));
    }
    if existing.contains(trimmed) {
        return Some(crate::lf!("A branch named “{trimmed}” already exists", "已有名为“{trimmed}”的分支"));
    }
    let bad = trimmed.starts_with('-')
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("//")
        || trimmed.contains("@{")
        || trimmed == "@"
        || trimmed == "HEAD"
        || trimmed.split('/').any(|p| p.starts_with('.'))
        || trimmed.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7F || " ~^:?*[\\".contains(c));
    if bad { Some(l("Not a valid branch name", "不是有效的分支名")) } else { None }
}

pub fn switch_branch(name: &str, dir: &Path) -> Result<()> {
    run(dir, ["switch", "--quiet", "--no-guess", name]).map(|_| ())
}

/// Creates `name` at `start` (HEAD when None) and switches to it.
pub fn create_branch(name: &str, start: Option<&str>, dir: &Path) -> Result<()> {
    let mut args = vec!["switch", "--quiet", "--no-track", "-c", name];
    if let Some(s) = start {
        args.push(s);
    }
    run(dir, args).map(|_| ())
}

/// A local branch following the remote branch `remote` ("origin/feature"), switched to.
pub fn track_branch(remote: &str, local: &str, dir: &Path) -> Result<()> {
    run(dir, ["switch", "--quiet", "-c", local, "--track", remote]).map(|_| ())
}

/// Checks out a commit with no branch (a detached HEAD), to look at or build an old version.
pub fn detach(commit: &str, dir: &Path) -> Result<()> {
    run(dir, ["switch", "--quiet", "--detach", commit]).map(|_| ())
}

/// The files a checkout refused to overwrite, from git's message; empty when that was not why it failed.
pub fn overwritten_files(message: &str) -> Vec<String> {
    if !message.contains("would be overwritten by") {
        return Vec::new();
    }
    let mut files = Vec::new();
    let mut listing = false;
    for line in message.split('\n') {
        if line.contains("would be overwritten by") {
            listing = true;
            continue;
        }
        if !listing {
            continue;
        }
        if line.starts_with('\t') {
            files.push(line.trim().to_string());
        } else if !files.is_empty() {
            break;
        }
    }
    files
}

// MARK: Stash (for a checkout that carries the local changes over)

pub fn stash(message: &str, dir: &Path) -> Result<()> {
    run(dir, ["stash", "push", "--quiet", "--message", message]).map(|_| ())
}

pub fn unstash(dir: &Path) -> Result<()> {
    run(dir, ["stash", "pop", "--quiet"]).map(|_| ())
}

// MARK: Remotes

pub fn remotes(dir: &Path) -> Vec<String> {
    run_string(dir, ["remote"])
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Brings every remote's branches up to date, dropping the ones deleted there.
/// What keeps git, ssh and credential helpers from showing anything during a fetch nobody asked for (#51): no terminal
/// prompt, no askpass program (an empty GIT_ASKPASS stops git looking further), none for ssh, no Git Credential Manager
/// window.
pub const QUIET_ENV: [(&str, &str); 4] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS_REQUIRE", "never"), ("GCM_INTERACTIVE", "never")];

/// A fetch the app makes by itself (#51): like `fetch`, but nothing may ask the user anything, so a remote that wants
/// a password fails.
pub fn fetch_quietly(dir: &Path, cancel: &git::CancelToken) -> Result<()> {
    let mut c = cmd(dir, ["fetch", "--all", "--prune", "--quiet"]).cancel(cancel);
    for (k, v) in QUIET_ENV {
        c = c.env(k, v);
    }
    c.run().map(|_| ())
}

pub fn fetch(dir: &Path, cancel: Option<&git::CancelToken>) -> Result<()> {
    let mut c = cmd(dir, ["fetch", "--all", "--prune", "--quiet"]);
    if let Some(t) = cancel {
        c = c.cancel(t);
    }
    c.run().map(|_| ())
}

/// A branch on a remote: "origin", "feature/login".
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteBranch {
    pub remote: String,
    pub branch: String,
}

impl RemoteBranch {
    pub fn new(remote: impl Into<String>, branch: impl Into<String>) -> Self {
        RemoteBranch { remote: remote.into(), branch: branch.into() }
    }

    /// "origin/feature/login", as git writes it.
    pub fn name(&self) -> String {
        format!("{}/{}", self.remote, self.branch)
    }

    /// Where the last fetch left it.
    pub fn full_ref(&self) -> String {
        format!("refs/remotes/{}/{}", self.remote, self.branch)
    }
}

/// - `autostash`: puts local changes aside first and back afterwards.
/// - `source`: the branch to pull (#143); None for the one the current branch follows.
pub fn pull(mode: PullMode, autostash: bool, source: Option<&RemoteBranch>, dir: &Path, cancel: Option<&git::CancelToken>) -> Result<()> {
    let mut args = vec!["pull", "--quiet"];
    match mode {
        PullMode::Configured => {}
        PullMode::Merge => args.push("--no-rebase"),
        PullMode::Rebase => args.push("--rebase"),
    }
    // A merge commit takes git's own message; there is no editor to ask.
    if mode != PullMode::Rebase {
        args.push("--no-edit");
    }
    if autostash {
        args.push("--autostash");
    }
    let from = source.map(|s| format!("refs/heads/{}", s.branch));
    if let (Some(source), Some(from)) = (source, &from) {
        args.extend([source.remote.as_str(), from.as_str()]);
    }
    let mut c = cmd(dir, args).env("GIT_EDITOR", "true").env("GIT_MERGE_AUTOEDIT", "no");
    if let Some(t) = cancel {
        c = c.cancel(t);
    }
    c.run().map(|_| ())
}

/// Pushes the current branch to its upstream, or to `remote` under its own name (then tracked from there).
pub fn push(branch: &str, set_upstream_to: Option<&str>, dir: &Path, cancel: Option<&git::CancelToken>) -> Result<()> {
    let mut args: Vec<String> = vec!["push".into(), "--quiet".into()];
    if let Some(remote) = set_upstream_to {
        args.extend(["--set-upstream".into(), remote.to_string(), format!("HEAD:refs/heads/{branch}")]);
    }
    let mut c = cmd(dir, args);
    if let Some(t) = cancel {
        c = c.cancel(t);
    }
    c.run().map(|_| ())
}

/// What bringing a branch that is not checked out up to its upstream came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchUpdate {
    /// Moved forward to the upstream, by this many commits.
    Updated(usize),
    /// The upstream has nothing the branch lacks; `ahead` of the branch's own commits are not on it yet.
    UpToDate { ahead: usize },
    /// Each has commits the other lacks: only a merge or a rebase brings them together, on the branch checked out.
    Diverged { ahead: usize, behind: usize },
}

/// The remote (a name, a URL, or "." for this repository) and the branch there that `branch` follows, as its
/// settings say; None when it follows nothing, or nothing a plain fetch of one branch can bring in.
pub fn fetch_source(branch: &str, dir: &Path) -> Option<(String, String)> {
    let config = |key: String| run_string(dir, ["config".to_string(), "--get".into(), key]).unwrap_or_default().trim().to_string();
    let remote = config(format!("branch.{branch}.remote"));
    let merge = config(format!("branch.{branch}.merge"));
    // A branch's name never holds ':', '*' or a space; anything else would make the refspec more than one branch
    // onto another. A remote starting with '-' would be read as an option.
    let plain = merge.starts_with("refs/heads/") && !merge.contains([':', '*']) && !merge.chars().any(char::is_whitespace);
    (plain && !remote.is_empty() && !remote.starts_with('-')).then_some((remote, merge))
}

/// Brings `branch`, which is not checked out, up to its upstream as `git fetch <remote> <its branch>:<branch>` does:
/// only ever forward, and without touching HEAD, the index or any work tree. Git itself refuses a branch that is
/// checked out in any work tree.
pub fn update_branch(branch: &str, dir: &Path, cancel: Option<&git::CancelToken>) -> Result<BranchUpdate> {
    let Some((remote, source)) = fetch_source(branch, dir) else {
        return Err(git::Error::Failed { status: 128, message: crate::lf!("{branch} follows no remote branch.", "{branch} 没有跟踪的远程分支。") });
    };
    let local = format!("refs/heads/{branch}");
    let tip = || crate::history::resolve_commit(&local, dir);
    let fetch = |refspec: String| {
        let mut c = cmd(dir, ["fetch".to_string(), "--quiet".into(), remote.clone(), refspec]);
        if let Some(t) = cancel {
            c = c.cancel(t);
        }
        c.run()
    };
    let before = tip();
    let fetched = fetch(format!("{source}:{local}"));
    if let (Some(before), Some(after)) = (&before, &tip()) {
        if before != after {
            let count = run_string(dir, ["rev-list".to_string(), "--count".into(), format!("{before}..{after}")]).unwrap_or_default();
            return Ok(BranchUpdate::Updated(count.trim().parse().unwrap_or(0)));
        }
    }
    let Err(e) = fetched else { return Ok(BranchUpdate::UpToDate { ahead: 0 }) };
    // 1 is the branch turned away as not a fast-forward, which --quiet leaves at that (a failure to reach the remote,
    // or a branch checked out somewhere, is 128). Which way it is, the upstream's tip tells: fetched on its own, which
    // also brings the upstream's tracking branch along (some versions of git leave that behind with the rejection).
    if e.status() != Some(1) {
        return Err(e);
    }
    fetch(source)?;
    let counts = run_string(dir, ["rev-list".to_string(), "--left-right".into(), "--count".into(), format!("{local}...FETCH_HEAD")]).unwrap_or_default();
    let numbers: Vec<usize> = counts.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    match numbers[..] {
        [ahead, 0] if ahead > 0 => Ok(BranchUpdate::UpToDate { ahead }),
        [ahead, behind] if ahead > 0 && behind > 0 => Ok(BranchUpdate::Diverged { ahead, behind }),
        _ => Err(e),
    }
}

/// Commits a push would send: those not on the upstream, or with none, those on no branch of `remote`.
pub fn outgoing_commits(upstream: Option<&str>, remote: Option<&str>, dir: &Path, limit: usize) -> Vec<Commit> {
    let mut args: Vec<String> = vec!["log".into(), format!("--format={LOG_FORMAT}"), format!("--max-count={limit}")];
    if upstream.is_some() {
        args.push("@{upstream}..HEAD".into());
    } else if let Some(r) = remote {
        args.extend(["HEAD".into(), "--not".into(), format!("--remotes={r}")]);
    } else {
        args.push("HEAD".into());
    }
    run(dir, args).map(|d| parse_log(&d)).unwrap_or_default()
}

/// Why a push was turned away, in git's words: the remote has commits the branch does not.
pub fn is_rejected_as_behind(message: &str) -> bool {
    message.contains("[rejected]") && (message.contains("non-fast-forward") || message.contains("fetch first"))
}

// MARK: Interrupted operations

pub fn continue_operation(operation: RepoOperation, dir: &Path) -> Result<()> {
    // The commit message is git's own, as prepared; no editor opens.
    cmd(dir, [operation.command(), "--continue"]).env("GIT_EDITOR", "true").run().map(|_| ())
}

pub fn abort_operation(operation: RepoOperation, dir: &Path) -> Result<()> {
    run(dir, [operation.command(), "--abort"]).map(|_| ())
}

// MARK: - Conflicts

/// The two versions of a file in conflict: HEAD's, and the one being merged in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictSide {
    Ours,
    Theirs,
}

impl ConflictSide {
    /// The number git's index keeps this side's version under.
    fn stage(self) -> &'static str {
        if self == ConflictSide::Ours { "2" } else { "3" }
    }

    /// Its version of a file in conflict, for `git cat-file`.
    pub fn rev(self) -> &'static str {
        if self == ConflictSide::Ours { ":2" } else { ":3" }
    }

    pub fn other(self) -> ConflictSide {
        if self == ConflictSide::Ours { ConflictSide::Theirs } else { ConflictSide::Ours }
    }
}

/// Which sides of a conflict have the file: they can also clash over one that either deleted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ConflictSides {
    pub ours: bool,
    pub theirs: bool,
}

impl ConflictSides {
    pub fn has(self, side: ConflictSide) -> bool {
        if side == ConflictSide::Ours { self.ours } else { self.theirs }
    }
}

/// Tells git a file in conflict is resolved, as it now is on disk.
pub fn mark_resolved(paths: &[String], dir: &Path) -> Result<()> {
    let mut args: Vec<String> = vec!["--literal-pathspecs".into(), "add".into(), "--".into()];
    args.extend(paths.iter().cloned());
    run(dir, args).map(|_| ())
}

/// A version of a file that clashed, as the index keeps it.
struct Version {
    path: String,
    /// The side it is of: 1 for the common ancestor, 2 for HEAD, 3 for what comes in.
    stage: String,
    mode: String,
    blob: String,
}

/// Has the index list the versions of files in conflict.
const IN_CONFLICT: &str = "--unmerged";
/// The same for files that were in conflict and were added since: git keeps them until the next checkout or merge.
const ADDED_SINCE: &str = "--resolve-undo";

/// The versions of the file at `path`, or of all files.
fn versions(which: &str, path: Option<&str>, dir: &Path) -> Result<Vec<Version>> {
    let mut args = vec!["--literal-pathspecs", "ls-files", which, "--full-name", "-z"];
    args.extend(path.iter().flat_map(|path| ["--", path]));
    let data = run(dir, args)?;
    let version = |entry: String| {
        // "<mode> <blob> <side>\t<path>"
        let (version, path) = entry.split_once('\t')?;
        let mut fields = version.split(' ').map(str::to_string);
        Some(Version { mode: fields.next()?, blob: fields.next()?, stage: fields.next()?, path: path.to_string() })
    };
    Ok(crate::util::split_nul(&data).into_iter().filter_map(version).collect())
}

/// Finds the files among `changes` that were in conflict in the merge going on and were added since. Git takes them for
/// resolved, but either side can still be taken whole (discussion 156).
pub fn note_added_conflicts(changes: &mut [FileChange], dir: &Path) {
    if changes.iter().all(|c| c.kind == ChangeKind::Conflicted) {
        return;
    }
    let mut found: HashMap<String, ConflictSides> = HashMap::new();
    for version in versions(ADDED_SINCE, None, dir).unwrap_or_default() {
        let sides = found.entry(version.path).or_default();
        sides.ours |= version.stage == ConflictSide::Ours.stage();
        sides.theirs |= version.stage == ConflictSide::Theirs.stage();
    }
    for change in changes.iter_mut().filter(|c| c.kind != ChangeKind::Conflicted) {
        change.conflict = found.get(&change.path).copied();
    }
}

/// Resolves a file in conflict by taking one side whole: its version, or no file where that side deleted it. Also for one
/// that was added since, as often as one likes.
pub fn take_side(side: ConflictSide, path: &str, dir: &Path) -> std::result::Result<(), Failure> {
    let mut known = versions(IN_CONFLICT, Some(path), dir)?;
    // A commit does not make git forget them: they count only while the merge is going on.
    if known.is_empty() && git_directory(dir).is_some_and(|directory| state(&directory).0.is_some()) {
        known = versions(ADDED_SINCE, Some(path), dir)?;
    }
    if known.is_empty() {
        return Err(Failure::new(l("It is not in conflict any more.", "它已经不在冲突中了。")));
    }
    let version = known.iter().find(|v| v.stage == side.stage());
    let is_submodule = known.iter().any(|v| v.mode == "160000");
    // A submodule that is checked out moves along, unless it is there already.
    let place = if is_submodule { submodule::place(path, dir) } else { None };
    let moves = place.filter(|place| version.is_none_or(|v| v.blob != place.commit));
    if moves.as_ref().is_some_and(|place| place.has_changes) {
        return Err(Failure::new(Obstacle::ChangesInside.message(crate::util::file_name(path))));
    }
    let Some(version) = version else {
        let mut args = vec!["--literal-pathspecs", "rm", "--quiet", "--ignore-unmatch"];
        // A submodule goes only when nothing in it would be lost: git looks, unless it is forced.
        if !is_submodule {
            args.push("--force");
        }
        args.extend(["--", path]);
        run(dir, args)?;
        return Ok(());
    };
    run(dir, ["update-index", "--add", "--cacheinfo", &format!("{},{},{path}", version.mode, version.blob)])?;
    if !is_submodule {
        run(dir, ["--literal-pathspecs", "checkout", "--", path])?;
    } else if moves.is_some() {
        if let Some(failure) = submodule::follow(path, dir).1 {
            return Err(failure);
        }
    }
    Ok(())
}

/// Whether `data` still has git's conflict markers in it (a line starting with `<<<<<<< ` or `>>>>>>> `).
pub fn has_conflict_markers(data: &[u8]) -> bool {
    let mut at_line_start = true;
    for (index, &byte) in data.iter().enumerate() {
        if at_line_start && (byte == b'<' || byte == b'>') {
            let end = (index + 8).min(data.len());
            let run = &data[index..end];
            if run.len() == 8
                && run[..7].iter().all(|&b| b == byte)
                && matches!(run[7], b' ' | b'\n' | b'\r')
            {
                return true;
            }
        }
        at_line_start = byte == b'\n';
    }
    false
}

/// One conflict git wrote into a file: HEAD's lines, the base's (with `merge.conflictStyle = diff3`), the incoming
/// lines, between marker lines. Line numbers are 0-based rows of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConflictBlock {
    /// The `<<<<<<<` line.
    pub start: usize,
    /// The `|||||||` line, when the common ancestor's lines are shown too.
    pub base: Option<usize>,
    /// The `=======` line.
    pub middle: usize,
    /// The `>>>>>>>` line.
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Ours,
    Theirs,
    Both,
}

impl ConflictBlock {
    pub fn ours(&self) -> std::ops::Range<usize> {
        (self.start + 1)..self.base.unwrap_or(self.middle)
    }

    pub fn theirs(&self) -> std::ops::Range<usize> {
        (self.middle + 1)..self.end
    }

    /// Every complete conflict in `lines`, in order. A marker line is seven of its character, then a space or nothing.
    pub fn find<S: AsRef<str>>(lines: &[S]) -> Vec<ConflictBlock> {
        fn marker(line: &str, ch: u8) -> bool {
            let b = line.as_bytes();
            if b.len() < 7 || !b[..7].iter().all(|&c| c == ch) {
                return false;
            }
            b.len() == 7 || b[7] == b' ' || b[7] == b'\r'
        }
        let mut blocks = Vec::new();
        let (mut start, mut base, mut middle): (Option<usize>, Option<usize>, Option<usize>) = (None, None, None);
        for (index, line) in lines.iter().enumerate() {
            let line = line.as_ref();
            let Some(&first) = line.as_bytes().first() else { continue };
            if !matches!(first, b'<' | b'|' | b'=' | b'>') {
                continue;
            }
            if marker(line, b'<') {
                start = Some(index);
                base = None;
                middle = None;
            } else if start.is_some() && middle.is_none() && base.is_none() && marker(line, b'|') {
                base = Some(index);
            } else if start.is_some() && middle.is_none() && marker(line, b'=') {
                middle = Some(index);
            } else if let (Some(s), Some(m)) = (start, middle) {
                if marker(line, b'>') {
                    blocks.push(ConflictBlock { start: s, base, middle: m, end: index });
                    start = None;
                    base = None;
                    middle = None;
                }
            }
        }
        blocks
    }

    /// The lines that replace the whole block for `choice`.
    pub fn resolution<S: AsRef<str>>(&self, choice: ConflictChoice, lines: &[S]) -> Vec<String> {
        let take = |r: std::ops::Range<usize>| lines[r].iter().map(|s| s.as_ref().to_string()).collect::<Vec<_>>();
        match choice {
            ConflictChoice::Ours => take(self.ours()),
            ConflictChoice::Theirs => take(self.theirs()),
            ConflictChoice::Both => {
                let mut v = take(self.ours());
                v.extend(take(self.theirs()));
                v
            }
        }
    }
}

/// Which version of a file in conflict the left side of the viewer shows; the right side is the file itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConflictBase {
    Head,
    Base,
    Incoming,
}

impl ConflictBase {
    pub const ALL: [ConflictBase; 3] = [ConflictBase::Head, ConflictBase::Base, ConflictBase::Incoming];

    /// For `git cat-file`: HEAD's version, or the index stage git keeps for the conflict (1 base, 3 incoming).
    pub fn rev(self) -> &'static str {
        match self {
            ConflictBase::Head => "HEAD",
            ConflictBase::Base => ":1",
            ConflictBase::Incoming => ":3",
        }
    }

    pub fn title(self) -> String {
        match self {
            ConflictBase::Head => "HEAD".to_string(),
            ConflictBase::Base => l("Base", "共同祖先"),
            ConflictBase::Incoming => l("Incoming", "传入"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn branch_names() {
        let existing: HashSet<String> = ["main".to_string()].into();
        assert!(branch_name_problem("feature/x", &existing).is_none());
        assert!(branch_name_problem("main", &existing).is_some());
        assert!(branch_name_problem("a..b", &existing).is_some());
        assert!(branch_name_problem("x.lock", &existing).is_some());
        assert!(branch_name_problem("has space", &existing).is_some());
        assert!(branch_name_problem("", &existing).is_some());
    }

    #[test]
    fn conflict_blocks() {
        let lines = ["a", "<<<<<<< HEAD", "ours", "||||||| base", "base", "=======", "theirs", ">>>>>>> branch", "z"];
        let blocks = ConflictBlock::find(&lines);
        assert_eq!(blocks, vec![ConflictBlock { start: 1, base: Some(3), middle: 5, end: 7 }]);
        assert_eq!(blocks[0].resolution(ConflictChoice::Both, &lines), vec!["ours", "theirs"]);
        assert!(has_conflict_markers(b"x\n<<<<<<< HEAD\n"));
        assert!(!has_conflict_markers(b"x <<<<<<< HEAD\n"));
    }

    #[test]
    fn overwritten_list() {
        let msg = "error: Your local changes to the following files would be overwritten by checkout:\n\ta.kt\n\tb.kt\nPlease commit";
        assert_eq!(overwritten_files(msg), vec!["a.kt", "b.kt"]);
    }

    use crate::working_tree::tests::{repo, sh};

    // MARK: Taking one side of a conflict whole

    /// The files both sides of a merge changed, with the sides that still have them. A name can hold what git's own
    /// lists are put together with.
    const CLASHING: [(&str, bool, bool); 4] =
        [("both.txt", true, true), ("new, in both.txt", true, true), ("gone here.txt", false, true), ("gone there.txt", true, false)];

    /// A merge that stopped at a conflict of each kind, with a file that merged by itself.
    fn clash() -> tempfile::TempDir {
        let work = repo();
        let root = work.path();
        let commit = |message: &str| {
            sh(root, &["add", "-A"]);
            sh(root, &["commit", "-q", "-m", message]);
        };
        let start = ["both.txt", "gone here.txt", "gone there.txt", "clean.txt"];
        start.iter().for_each(|path| std::fs::write(root.join(path), format!("{path} at the start\n")).unwrap());
        commit("Start");
        // One side's version of each file, or none.
        let write = |side: &str, has: fn(&(&str, bool, bool)) -> bool| {
            for file in &CLASHING {
                let path = root.join(file.0);
                if has(file) {
                    std::fs::write(path, format!("{side}\n")).unwrap();
                } else if path.exists() {
                    std::fs::remove_file(path).unwrap();
                }
            }
        };
        sh(root, &["checkout", "-q", "-b", "other"]);
        write("theirs", |file| file.2);
        std::fs::write(root.join("clean.txt"), "theirs\n").unwrap();
        commit("Theirs");
        sh(root, &["checkout", "-q", "main"]);
        write("ours", |file| file.1);
        commit("Ours");
        assert!(run(root, ["merge", "-q", "other"]).is_err(), "it stops at the conflicts");
        work
    }

    /// Checks each changed file: its kind, and the sides that have it when it is or was in conflict.
    #[track_caller]
    fn check_conflicts(root: &Path, expected: &[(&str, ChangeKind, Option<ConflictSides>)]) {
        let status = git::status(root, git_directory(root).as_deref()).unwrap();
        let mut found: Vec<_> = status.changes.iter().map(|c| (c.path.as_str(), c.kind, c.conflict)).collect();
        found.sort_by_key(|file| file.0);
        assert_eq!(found, expected);
    }

    /// Takes a side whole, and checks that the file is that side's, on disk and for git.
    #[track_caller]
    fn check_taking(side: ConflictSide, (path, ours, theirs): (&str, bool, bool), root: &Path) {
        take_side(side, path, root).unwrap();
        let (text, has) = if side == ConflictSide::Ours { ("ours\n", ours) } else { ("theirs\n", theirs) };
        assert_eq!(std::fs::read_to_string(root.join(path)).ok().as_deref(), has.then_some(text), "{path} on disk");
        assert_eq!(run_string(root, ["show", &format!(":0:{path}")]).ok().as_deref(), has.then_some(text), "{path} in the index");
        assert_eq!(sh(root, &["ls-files", "--unmerged", "--", path]), "");
    }

    #[test]
    fn either_side_can_be_taken_whole_until_the_merge_is_done() {
        if !git::is_available() {
            return;
        }
        use ChangeKind::*;
        use ConflictSide::{Ours, Theirs};
        // As the merge left them, and once each was added as it is.
        for added in [false, true] {
            let work = clash();
            let root = work.path();
            if added {
                sh(root, &["add", "-A"]);
                // The one gone there is as HEAD has it now, so it is no change at all.
                let (both, there) = (Some(ConflictSides { ours: true, theirs: true }), Some(ConflictSides { ours: false, theirs: true }));
                let list = [("both.txt", Modified, both), ("clean.txt", Modified, None), ("gone here.txt", Added, there), ("new, in both.txt", Modified, both)];
                check_conflicts(root, &list);
            } else {
                let mut list = CLASHING.map(|(path, ours, theirs)| (path, Conflicted, Some(ConflictSides { ours, theirs }))).to_vec();
                list.push(("clean.txt", Modified, None));
                list.sort_by_key(|file| file.0);
                check_conflicts(root, &list);
            }
            for file in CLASHING {
                for side in [Theirs, Ours, Theirs] {
                    check_taking(side, file, root);
                }
            }
            // A merge that is done is done, though git still remembers what clashed.
            sh(root, &["commit", "-q", "-m", "Merged"]);
            std::fs::write(root.join("both.txt"), "later\n").unwrap();
            check_conflicts(root, &[("both.txt", Modified, None)]);
            assert!(take_side(Ours, "both.txt", root).is_err());
            assert_eq!(std::fs::read_to_string(root.join("both.txt")).unwrap(), "later\n");
        }
    }

    // MARK: Updating a branch that is not checked out

    /// A work repository on main with a feature branch, both pushed to a bare origin (in the second folder) and
    /// followed from there.
    fn with_origin() -> (tempfile::TempDir, tempfile::TempDir) {
        let work = repo();
        let root = work.path();
        std::fs::write(root.join("f.txt"), "1\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "one"]);
        let server = tempfile::tempdir().unwrap();
        sh(server.path(), &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        let origin = server.path().join("origin.git").to_string_lossy().into_owned();
        sh(root, &["remote", "add", "origin", &origin]);
        sh(root, &["push", "-q", "-u", "origin", "main"]);
        sh(root, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(root.join("g.txt"), "feature\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "feature"]);
        sh(root, &["push", "-q", "-u", "origin", "feature"]);
        sh(root, &["checkout", "-q", "main"]);
        (work, server)
    }

    /// A colleague's clone (made the first time) pushes `n` more commits to feature.
    fn colleague_pushes(server: &Path, n: usize) {
        let other = server.join("colleague");
        if !other.exists() {
            sh(server, &["clone", "-q", "origin.git", "colleague"]);
            for (key, value) in [("user.email", "c@example.com"), ("user.name", "c"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
                sh(&other, &["config", key, value]);
            }
            sh(&other, &["checkout", "-q", "feature"]);
        }
        for _ in 0..n {
            let file = other.join("c.txt");
            let text = std::fs::read_to_string(&file).unwrap_or_default() + "more\n";
            std::fs::write(&file, text).unwrap();
            sh(&other, &["add", "."]);
            sh(&other, &["commit", "-q", "-m", "colleague"]);
        }
        sh(&other, &["push", "-q", "origin", "feature"]);
    }

    #[test]
    fn a_branch_not_checked_out_comes_up_to_its_upstream_and_nothing_else_moves() {
        if !git::is_available() {
            return;
        }
        let (work, server) = with_origin();
        let root = work.path();
        colleague_pushes(server.path(), 2);
        // Local work in progress, staged and not, on the branch that is checked out.
        std::fs::write(root.join("f.txt"), "staged\n").unwrap();
        sh(root, &["add", "f.txt"]);
        std::fs::write(root.join("f.txt"), "unstaged\n").unwrap();
        let head = sh(root, &["rev-parse", "HEAD"]);

        assert_eq!(update_branch("feature", root, None), Ok(BranchUpdate::Updated(2)));
        assert_eq!(sh(root, &["rev-parse", "feature"]), sh(root, &["rev-parse", "origin/feature"]));
        assert_eq!(sh(root, &["symbolic-ref", "HEAD"]).trim(), "refs/heads/main");
        assert_eq!(sh(root, &["rev-parse", "HEAD"]), head);
        assert_eq!(std::fs::read_to_string(root.join("f.txt")).unwrap(), "unstaged\n");
        assert_eq!(sh(root, &["diff", "--cached", "--name-only"]).trim(), "f.txt");
        assert!(!root.join("c.txt").exists(), "the colleague's file stays out of the work tree");

        assert_eq!(update_branch("feature", root, None), Ok(BranchUpdate::UpToDate { ahead: 0 }));
    }

    #[test]
    fn a_branch_ahead_of_its_upstream_is_told_from_one_that_parted_from_it() {
        if !git::is_available() {
            return;
        }
        let (work, server) = with_origin();
        let root = work.path();
        sh(root, &["checkout", "-q", "feature"]);
        std::fs::write(root.join("g.txt"), "mine\n").unwrap();
        sh(root, &["commit", "-q", "-am", "mine"]);
        sh(root, &["checkout", "-q", "main"]);
        let mine = sh(root, &["rev-parse", "feature"]);
        assert_eq!(update_branch("feature", root, None), Ok(BranchUpdate::UpToDate { ahead: 1 }));

        colleague_pushes(server.path(), 3);
        assert_eq!(update_branch("feature", root, None), Ok(BranchUpdate::Diverged { ahead: 1, behind: 3 }));
        assert_eq!(sh(root, &["rev-parse", "feature"]), mine, "the branch stays where it was");
        // What came in is there to pull once the branch is checked out.
        assert_eq!(sh(root, &["rev-list", "--count", "feature..origin/feature"]).trim(), "3");
    }

    #[test]
    fn a_branch_checked_out_elsewhere_or_following_nothing_is_refused() {
        if !git::is_available() {
            return;
        }
        let (work, server) = with_origin();
        let root = work.path();
        let linked = server.path().join("linked").to_string_lossy().into_owned();
        sh(root, &["worktree", "add", "-q", &linked, "feature"]);
        let checked_out = git::checked_out_branches(root);
        assert!(checked_out.contains("refs/heads/main") && checked_out.contains("refs/heads/feature"), "{checked_out:?}");
        colleague_pushes(server.path(), 1);
        let refused = update_branch("feature", root, None).unwrap_err();
        assert_eq!(refused.status(), Some(128));
        assert!(refused.message().contains("checked out"), "{}", refused.message());

        sh(root, &["branch", "solo"]);
        let alone = update_branch("solo", root, None).unwrap_err();
        assert!(alone.message().contains("solo"), "{}", alone.message());
    }

    #[test]
    fn a_branch_following_one_of_this_repository_comes_up_to_it() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        std::fs::write(root.join("f.txt"), "1\n").unwrap();
        sh(root, &["add", "."]);
        sh(root, &["commit", "-q", "-m", "one"]);
        sh(root, &["branch", "-q", "--track", "follower", "main"]);
        std::fs::write(root.join("f.txt"), "2\n").unwrap();
        sh(root, &["commit", "-q", "-am", "two"]);
        assert_eq!(fetch_source("follower", root), Some((".".to_string(), "refs/heads/main".to_string())));
        assert_eq!(update_branch("follower", root, None), Ok(BranchUpdate::Updated(1)));
        assert_eq!(sh(root, &["rev-parse", "follower"]), sh(root, &["rev-parse", "main"]));
    }

    #[test]
    fn only_a_plain_upstream_is_fetched_from() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        let set = |remote: &str, merge: &str| {
            sh(root, &["config", "branch.x.remote", remote]);
            sh(root, &["config", "branch.x.merge", merge]);
        };
        set("origin", "refs/heads/release/1.2");
        assert_eq!(fetch_source("x", root), Some(("origin".to_string(), "refs/heads/release/1.2".to_string())));
        set("origin", "refs/heads/a:refs/heads/b");
        assert_eq!(fetch_source("x", root), None);
        set("origin", "+refs/heads/a");
        assert_eq!(fetch_source("x", root), None);
        set("origin", "refs/heads/*");
        assert_eq!(fetch_source("x", root), None);
        // A value git config would take for an option, written as an editor would.
        set("origin", "refs/heads/a");
        sh(root, &["config", "--unset", "branch.x.remote"]);
        let config = root.join(".git").join("config");
        let text = std::fs::read_to_string(&config).unwrap() + "[branch \"x\"]\n\tremote = --upload-pack=x\n";
        std::fs::write(&config, text).unwrap();
        assert_eq!(sh(root, &["config", "--get", "branch.x.remote"]).trim(), "--upload-pack=x");
        assert_eq!(fetch_source("x", root), None);
        assert_eq!(fetch_source("nothing", root), None);
    }
}
