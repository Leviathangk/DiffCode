//! What a diff shows of a submodule (#170). Git keeps no file for one, only the commit it is at, and words that as a line
//! of text: "Subproject commit 6f2a…", with "-dirty" behind it when something inside is changed and not committed.
//!
//! The Mac app does the same in `Submodule.swift`.

use std::path::Path;

use crate::diff::{join_repo_path, DiffRequest, Source};
use crate::git::{self, ChangeKind, FileChange, Stage, EMPTY_TREE, INDEX_REV};
use crate::remote::{self, ConflictBase};
use crate::util::file_name;
use crate::working_tree::Failure;
use crate::{host, lf};

/// One side of a diff: git's line, None when the submodule is not there.
type Side = Option<Vec<u8>>;

/// The two sides of `request` in git's own words, or None when its path is no submodule.
pub fn sides(request: &DiffRequest) -> Option<(Side, Side)> {
    let ask = |revisions: &[&str]| {
        let options = [
            "--literal-pathspecs", "diff", "--no-ext-diff", "--no-color", "--no-renames", "--submodule=short", "--ignore-submodules=none",
        ];
        // Where it was moved from comes first.
        let paths = request.old_path.iter().chain([&request.path]).map(String::as_str);
        let diff = git::run(&request.root, options.iter().chain(revisions).copied().chain(["--"]).chain(paths)).ok()?;
        read(&String::from_utf8_lossy(&diff))
    };
    match &request.source {
        Source::Worktree { base } => {
            let differs = if base == INDEX_REV {
                ask(&[])
            } else if base == ConflictBase::Base.rev() {
                ask(&["--base"])
            } else if base == ConflictBase::Incoming.rev() {
                ask(&["--theirs"])
            } else {
                ask(&[base])
            };
            // Nothing differs, as when a merge stopped at it and it is still at HEAD's commit: that one, on both sides.
            differs.or_else(|| {
                let now = ask(&[EMPTY_TREE])?.1?;
                Some((Some(now.clone()), Some(now)))
            })
        }
        Source::Staged { base } => ask(&["--cached", base]),
        Source::Commit { hash, parent } => ask(&[parent.as_deref().unwrap_or(EMPTY_TREE), hash]),
        // On its own: all of it is new to the empty tree.
        Source::File => ask(&[EMPTY_TREE]),
        Source::Revision { hash } => ask(&[EMPTY_TREE, hash]),
        Source::Folders { .. } | Source::Turn(_) => None,
    }
}

/// The line a diff takes out for a submodule and the one it puts in, None when it has neither. Not those of a file, which
/// may hold such a line too: git names a file's mode, and for a submodule 160000, or none when only something inside it is
/// changed.
fn read(diff: &str) -> Option<(Side, Side)> {
    let (mut old, mut new) = (None, None);
    let mut is_submodule = false;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            is_submodule = true;
        } else if ["index ", "new file mode ", "deleted file mode ", "new mode "].iter().any(|start| line.starts_with(start)) {
            // "index 1c2d3e4..5f6a7b8 100644", or without the mode when another line has it.
            if line.rsplit(' ').next().is_some_and(|mode| mode.len() == 6 && mode != "160000") {
                is_submodule = false;
            }
        } else if is_submodule && line.starts_with("-Subproject commit ") {
            old = old.or_else(|| Some(format!("{}\n", &line[1..]).into_bytes()));
        } else if is_submodule && line.starts_with("+Subproject commit ") {
            new = new.or_else(|| Some(format!("{}\n", &line[1..]).into_bytes()));
        }
    }
    (old.is_some() || new.is_some()).then_some((old, new))
}

// MARK: - Rolling back

// Rolling a submodule back in the repository around it (#170) checks out the commit that repository has for it. What is
// changed inside and not committed is in no commit, so nothing is done then; everything else can be undone.

/// What is checked out in a submodule's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub commit: String,
    /// The branch checked out there, None for a commit on its own.
    pub branch: Option<String>,
    /// A file in it is changed and not committed, or git is in the middle of a merge or rebase there.
    pub has_changes: bool,
    /// The submodules inside it are at the commits it has for them: they go along with it.
    pub nested_follow: bool,
}

/// A submodule that was put at another commit: undoing puts it back where it was.
#[derive(Clone, Debug)]
pub struct Move {
    pub path: String,
    pub before: Place,
    pub after: String,
}

/// Why a submodule stays where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Obstacle {
    NotCheckedOut,
    ChangesInside,
    AlreadyThere,
}

impl Obstacle {
    pub fn message(self, name: &str) -> String {
        match self {
            Obstacle::NotCheckedOut => lf!("“{name}” is not checked out, so it cannot be rolled back.", "“{name}”还没有检出，无法回滚。"),
            Obstacle::ChangesInside => {
                lf!("“{name}” has changes inside that are not committed. Commit or discard them first.", "“{name}”里有没提交的改动，先提交或撤掉它们。")
            }
            Obstacle::AlreadyThere => {
                lf!("“{name}” is at its commit already. Only files git does not track are new inside.", "“{name}”的提交没有变，只是里面多了没跟踪的文件。")
            }
        }
    }
}

/// What there is to say before a submodule is rolled back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outlook {
    pub obstacle: Option<Obstacle>,
    /// The commit it goes back to is not on this computer yet: git fetches it.
    pub needs_fetch: bool,
    /// The commit it is at, when no branch or tag has it: only undoing, or its hash, finds it again.
    pub unnamed_commit: Option<String>,
}

/// What is checked out at `path`, None when nothing is.
pub fn place(path: &str, root: &Path) -> Option<Place> {
    let inside = join_repo_path(root, path);
    // In a folder with nothing checked out, git answers for the repository around it: with the folder's path there.
    let prefix = git::run_string(&inside, ["rev-parse", "--show-prefix"]).ok()?;
    if !prefix.trim().is_empty() {
        return None;
    }
    let status = git::run(&inside, ["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=no", "--ignore-submodules=none"]).ok()?;
    let mut place = parse_place(&status)?;
    place.has_changes = place.has_changes || remote::git_directory(&inside).is_some_and(|dir| remote::state(&dir).0.is_some());
    Some(place)
}

/// Reads `git status --porcelain=v2 --branch -z` of the submodule.
fn parse_place(status: &[u8]) -> Option<Place> {
    let (mut commit, mut branch) = (None, None);
    let (mut has_changes, mut nested_follow) = (false, true);
    for token in crate::util::split_nul(status) {
        let fields: Vec<&str> = token.splitn(4, ' ').collect();
        match fields[..] {
            ["#", "branch.oid", oid] => commit = (oid != "(initial)").then(|| oid.to_string()),
            ["#", "branch.head", head] => branch = (head != "(detached)").then(|| head.to_string()),
            // A submodule inside this one, at another commit ("SC..") or with new files ("S..U"), and nothing else.
            ["1", xy, sub, ..] if xy.starts_with('.') && sub.starts_with('S') && sub.as_bytes().get(2) == Some(&b'.') => {
                nested_follow = nested_follow && sub.as_bytes()[1] != b'C';
            }
            ["1" | "2" | "u", ..] => has_changes = true,
            _ => {}
        }
    }
    commit.map(|commit| Place { commit, branch, has_changes, nested_follow })
}

/// Looks at the submodule of `change` before anything is asked or done.
pub fn outlook(change: &FileChange, root: &Path) -> Outlook {
    let stuck = |obstacle| Outlook { obstacle: Some(obstacle), ..Outlook::default() };
    let Some(place) = place(&change.path, root) else { return stuck(Obstacle::NotCheckedOut) };
    if place.has_changes {
        return stuck(Obstacle::ChangesInside);
    }
    // An unstaged change goes back to what is staged (#35); a conflict has nothing staged.
    let conflicted = change.kind == ChangeKind::Conflicted;
    let rev = if change.stage == Some(Stage::Unstaged) && !conflicted { ":" } else { "HEAD:" };
    let Some(target) = object(&format!("{rev}{}", change.path), root) else { return stuck(Obstacle::NotCheckedOut) };
    if place.commit == target && !conflicted && change.index_hash.as_ref().is_none_or(|staged| *staged == target) {
        return stuck(Obstacle::AlreadyThere);
    }
    let inside = join_repo_path(root, &change.path);
    let unnamed = place.branch.is_none()
        && place.commit != target
        && git::run_string(&inside, ["rev-list", "--max-count=1", &place.commit, "--not", "--branches", "--tags", "--remotes"])
            .is_ok_and(|found| !found.trim().is_empty());
    Outlook { obstacle: None, needs_fetch: !has(&target, &inside), unnamed_commit: unnamed.then_some(place.commit) }
}

/// Checks out in the submodule at `path` the commit the index has for it. Returns where it was, when it is somewhere else
/// now, also when git failed after that.
pub fn follow(path: &str, root: &Path) -> (Option<Move>, Option<Failure>) {
    let name = file_name(path);
    let stuck = |obstacle: Obstacle| (None, Some(Failure::new(obstacle.message(name))));
    let Some(before) = place(path, root) else { return stuck(Obstacle::NotCheckedOut) };
    if before.has_changes {
        return stuck(Obstacle::ChangesInside);
    }
    let Some(target) = object(&format!(":{path}"), root) else { return stuck(Obstacle::NotCheckedOut) };
    if target == before.commit {
        return (None, None);
    }
    let inside = join_repo_path(root, path);
    let done = if has(&target, &inside) {
        check_out(&["--detach", &target], before.nested_follow, &inside)
    } else {
        // Not here yet: git fetches it from where the submodule comes from, then checks it out the same way.
        let mut args = vec!["submodule", "--quiet", "update", "--checkout"];
        if before.nested_follow {
            args.push("--recursive");
        }
        args.extend(["--", path]);
        git::run(root, args).map(drop).map_err(Failure::from)
    };
    let mut failure = done.err();
    let now = place(path, root).map(|p| p.commit);
    if failure.is_none() && now.as_ref() != Some(&target) {
        let short = &target[..target.len().min(7)];
        failure = Some(Failure::new(lf!(
            "“{name}” does not have commit {short}, and git could not fetch it.",
            "“{name}”里没有提交 {short}，git 也没能获取到它。"
        )));
    }
    let moved = now.filter(|now| *now != before.commit).map(|after| Move { path: path.to_string(), before, after });
    (moved, failure)
}

/// Puts a submodule back where it was, unless something happened to it since. Returns whether it did.
pub fn undo(moved: &Move, root: &Path) -> bool {
    if !place(&moved.path, root).is_some_and(|now| now.commit == moved.after && !now.has_changes) {
        return false;
    }
    let inside = join_repo_path(root, &moved.path);
    let before = &moved.before;
    // Its branch again, if that is still at the commit.
    match before.branch.as_deref().filter(|b| object(&format!("refs/heads/{b}"), &inside).as_ref() == Some(&before.commit)) {
        Some(branch) => check_out(&[branch], before.nested_follow, &inside),
        None => check_out(&["--detach", &before.commit], before.nested_follow, &inside),
    }
    .is_ok()
}

fn check_out(target: &[&str], nested: bool, inside: &Path) -> Result<(), Failure> {
    git::run(inside, ["-c", "submodule.recurse=false", "checkout", "--quiet"].iter().chain(target).copied().chain(["--"]))?;
    if nested && host::info(&inside.join(".gitmodules")).is_some() {
        git::run(inside, ["submodule", "--quiet", "update", "--checkout", "--recursive"])?;
    }
    Ok(())
}

/// The object `rev` names, e.g. the commit HEAD or the index has for a submodule ("HEAD:lib", ":lib").
fn object(rev: &str, root: &Path) -> Option<String> {
    let out = git::run_string(root, ["rev-parse", "--verify", "--quiet", rev]).ok()?;
    Some(out.trim().to_string()).filter(|hash| !hash.is_empty())
}

fn has(commit: &str, inside: &Path) -> bool {
    git::run(inside, ["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{self, Content};
    use crate::remote::ConflictSide;
    use std::path::PathBuf;

    fn git(at: &Path, args: &[&str]) -> String {
        let identity = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"];
        match git::cmd(at, identity.iter().chain(args).copied()).run() {
            Ok(output) => String::from_utf8_lossy(&output).trim().to_string(),
            // A merge that stops at a conflict says so with its status.
            Err(_) if args[0] == "merge" => String::new(),
            Err(error) => panic!("git {}: {error}", args.join(" ")),
        }
    }

    /// The same cases as in the Mac app's `SubmoduleTests`: an app with a library in it, which has three commits.
    struct Fixture {
        _dir: tempfile::TempDir,
        app: PathBuf,
        /// The app as DiffCode has it: its folder, or the same on another computer, with a shell standing in for ssh.
        repo: PathBuf,
        library: PathBuf,
        /// The library's commits, the oldest first.
        steps: Vec<String>,
    }

    impl Fixture {
        /// One here, and one on another computer.
        fn both() -> Vec<Self> {
            let here = Self::new();
            #[cfg(unix)]
            {
                crate::ssh::tests::stand_in();
                let mut there = Self::new();
                let target = crate::ssh::Target::parse("test@stand-in-submodules").unwrap();
                there.repo = crate::ssh::Location { target, path: there.app.to_string_lossy().into_owned() }.to_path();
                vec![here, there]
            }
            #[cfg(not(unix))]
            vec![here]
        }

        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let (source, app) = (base.join("core"), base.join("app"));
            std::fs::create_dir_all(&source).unwrap();
            std::fs::create_dir_all(&app).unwrap();
            git(&source, &["init", "-q", "-b", "main"]);
            let steps: Vec<String> = (1..=3)
                .map(|step| {
                    std::fs::write(source.join("core.txt"), format!("step {step}\n")).unwrap();
                    git(&source, &["add", "-A"]);
                    git(&source, &["commit", "-q", "-m", &format!("Step {step}")]);
                    git(&source, &["rev-parse", "HEAD"])
                })
                .collect();
            // The app: without the library, with its first step, with its second. What the user set does not matter.
            git(&app, &["init", "-q", "-b", "main"]);
            git(&app, &["config", "diff.submodule", "log"]);
            git(&app, &["config", "diff.ignoreSubmodules", "all"]);
            git(&app, &["commit", "-q", "--allow-empty", "-m", "Start"]);
            git(&app, &["submodule", "add", "-q", "../core", "libs/core"]);
            let library = app.join("libs").join("core");
            for step in &steps[..2] {
                git(&library, &["checkout", "-q", "--detach", step]);
                git(&app, &["add", "-f", "libs/core"]);
                git(&app, &["commit", "-q", "-m", "The library's next step"]);
            }
            Self { _dir: dir, repo: app.clone(), app, library, steps }
        }

        fn request(&self, source: Source, kind: Option<ChangeKind>, path: &str) -> DiffRequest {
            let (root, path) = (self.repo.clone(), path.to_string());
            DiffRequest { root, path, old_path: None, kind, source, ignore_whitespace: false, index_version: None }
        }

        /// Checks both sides of a diff: a step of the library as `1`, with what is behind its commit, or None for nothing.
        #[track_caller]
        fn check(&self, request: DiffRequest, old: Option<&str>, new: Option<&str>) {
            let doc = diff::load(&request);
            let named = |lines: &[String]| {
                let mut text = lines.first().filter(|line| !line.is_empty())?.replace("Subproject commit ", "");
                for (index, step) in self.steps.iter().enumerate() {
                    text = text.replace(step, &(index + 1).to_string());
                }
                Some(text)
            };
            assert_eq!((named(doc.left.lines()).as_deref(), named(doc.right.lines()).as_deref()), (old, new));
            assert!(doc.is_submodule);
            let in_worktree = matches!(request.source, Source::Worktree { .. } | Source::File);
            let reason = doc.editing.as_ref().and_then(|e| e.read_only_reason.as_ref());
            assert_eq!(reason.is_some(), in_worktree && new.is_some(), "why it cannot be typed in");
            assert_eq!(doc.hunks().len(), if old == new || doc.is_plain_file { 0 } else { 1 });
        }

        #[track_caller]
        fn changed(&self, base: &str, old: Option<&str>, new: Option<&str>) {
            let kind = if new.is_some() { ChangeKind::Modified } else { ChangeKind::Deleted };
            self.check(self.request(Source::Worktree { base: base.to_string() }, Some(kind), "libs/core"), old, new);
        }
    }

    #[test]
    fn both_sides_are_the_commits_it_is_at() {
        if !git::is_available() {
            return;
        }
        Fixture::both().iter().for_each(check_the_commits);
    }

    fn check_the_commits(f: &Fixture) {
        let (app, library) = (f.app.as_path(), f.library.as_path());
        // Another commit checked out inside; then changes there that are not committed, which git calls dirty.
        git(library, &["checkout", "-q", "--detach", &f.steps[2]]);
        f.changed("HEAD", Some("2"), Some("3"));
        f.changed(INDEX_REV, Some("2"), Some("3"));
        std::fs::write(library.join("core.txt"), "mine\n").unwrap();
        f.changed("HEAD", Some("2"), Some("3-dirty"));
        git(library, &["checkout", "-q", "--force", "--detach", &f.steps[1]]);
        std::fs::write(library.join("new.txt"), "new\n").unwrap();
        f.changed("HEAD", Some("2"), Some("2-dirty"));
        std::fs::remove_file(library.join("new.txt")).unwrap();

        // Staged, and put back in the work tree since.
        git(library, &["checkout", "-q", "--detach", &f.steps[2]]);
        git(app, &["add", "-f", "libs/core"]);
        let staged = |kind| f.request(Source::Staged { base: "HEAD".into() }, Some(kind), "libs/core");
        f.check(staged(ChangeKind::Modified), Some("2"), Some("3"));
        git(library, &["checkout", "-q", "--detach", &f.steps[1]]);
        f.changed(INDEX_REV, Some("3"), Some("2"));
        f.changed("HEAD", Some("2"), Some("2"));
        git(app, &["reset", "-q"]);

        // In commits: changed there, and added.
        let commit = |rev: &str| git(app, &["rev-parse", rev]);
        let (head, before, start) = (commit("HEAD"), commit("HEAD~1"), commit("HEAD~2"));
        let in_commit = |hash: &str, parent: Option<&str>, kind| {
            f.request(Source::Commit { hash: hash.into(), parent: parent.map(Into::into) }, Some(kind), "libs/core")
        };
        f.check(in_commit(&head, Some(&before), ChangeKind::Modified), Some("1"), Some("2"));
        f.check(in_commit(&before, Some(&start), ChangeKind::Added), None, Some("1"));
        f.check(in_commit(&before, None, ChangeKind::Added), None, Some("1"));

        // On its own, from the file tree, and as a commit has it.
        f.check(f.request(Source::File, None, "libs/core"), None, Some("2"));
        f.check(f.request(Source::Revision { hash: before.clone() }, None, "libs/core"), None, Some("1"));

        // Moved, then removed.
        git(app, &["mv", "libs/core", "core"]);
        let mut moved = f.request(Source::Worktree { base: "HEAD".into() }, Some(ChangeKind::Renamed), "core");
        moved.old_path = Some("libs/core".into());
        f.check(moved, Some("2"), Some("2"));
        git(app, &["rm", "-q", "-f", "core"]);
        f.changed("HEAD", Some("2"), None);
        f.check(staged(ChangeKind::Deleted), Some("2"), None);
    }

    #[test]
    fn a_conflict_shows_the_three_commits() {
        if !git::is_available() {
            return;
        }
        Fixture::both().iter_mut().for_each(check_a_conflict);
    }

    fn check_a_conflict(f: &mut Fixture) {
        git(&f.app, &["switch", "-q", "-c", "other", "HEAD~1"]);
        // A commit of their own, so that neither side is ahead of the other.
        git(&f.library, &["checkout", "-q", "--detach", &f.steps[0]]);
        git(&f.library, &["commit", "-q", "--allow-empty", "-m", "Our own step"]);
        f.steps.push(git(&f.library, &["rev-parse", "HEAD"]));
        git(&f.app, &["add", "-f", "libs/core"]);
        git(&f.app, &["commit", "-q", "-m", "Our own step"]);
        git(&f.app, &["merge", "-q", "main"]);
        let changes = git::status(&f.repo, None).unwrap().changes;
        assert_eq!(changes.iter().map(|c| c.kind).collect::<Vec<_>>(), [ChangeKind::Conflicted]);
        for (base, old) in [(ConflictBase::Head, "4"), (ConflictBase::Base, "1"), (ConflictBase::Incoming, "2")] {
            let source = Source::Worktree { base: base.rev().to_string() };
            f.check(f.request(source, Some(ChangeKind::Conflicted), "libs/core"), Some(old), Some("4"));
        }
        // Taking a side whole (discussion 156) checks out its commit, and can be changed until the merge is done.
        let take = |side| crate::remote::take_side(side, "libs/core", &f.repo);
        assert_eq!(take(ConflictSide::Theirs), Ok(()));
        assert_eq!(f.places(), "2 HEAD, index 2, HEAD 4");
        assert_eq!(take(ConflictSide::Ours), Ok(()));
        assert_eq!(f.places(), "4 HEAD, index 4, HEAD 4");
        // What is changed inside and not committed stays, and so does the commit.
        std::fs::write(f.library.join("core.txt"), "mine\n").unwrap();
        assert_eq!(take(ConflictSide::Theirs), Err(Failure::new(Obstacle::ChangesInside.message("core"))));
        assert_eq!(f.places(), "4 HEAD, index 4, HEAD 4");
        assert_eq!(take(ConflictSide::Ours), Ok(()), "it is there already");
        assert_eq!(std::fs::read_to_string(f.library.join("core.txt")).unwrap(), "mine\n");
    }

    /// Only what git gives a submodule's mode counts, and what is nowhere still says so.
    #[test]
    fn a_file_is_no_submodule() {
        let line = "Subproject commit 1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";
        let read = |header: &str| {
            let sides = super::read(&format!("diff --git a/x b/x\n{header}--- a/x\n+++ b/x\n@@ -1 +1 @@\n-{line}\n+{line}-dirty\n"))?;
            let text = |side: Side| String::from_utf8(side.unwrap()).unwrap();
            Some((text(sides.0), text(sides.1)))
        };
        let sides = Some((format!("{line}\n"), format!("{line}-dirty\n")));
        assert_eq!(read("index 1c2d3e4..5f6a7b8 160000\n"), sides);
        assert_eq!(read(""), sides, "only something inside is changed: git names neither commit nor mode");
        assert_eq!(read("index 1c2d3e4..5f6a7b8 100644\n"), None);
        assert_eq!(read("old mode 100644\nnew mode 100755\nindex 1c2d3e4..5f6a7b8\n"), None);
        assert_eq!(read("new file mode 120000\nindex 0000000..5f6a7b8\n"), None);
        assert_eq!(super::read(""), None);

        if !git::is_available() {
            return;
        }
        Fixture::both().iter().for_each(check_the_messages);
    }

    fn check_the_messages(f: &Fixture) {
        let message = |path: &str, kind| {
            let doc = diff::load(&f.request(Source::Worktree { base: "HEAD".into() }, Some(kind), path));
            assert!(!doc.is_submodule);
            match doc.content {
                Content::Message { title, .. } => title,
                _ => panic!("a message"),
            }
        };
        assert_eq!(message("gone.txt", ChangeKind::Modified), crate::lang::l("Nothing to show", "没有可显示的内容"));

        // A repository inside that was never added as a submodule: git lists its folder, and nothing in it.
        let tools = f.app.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        git(&tools, &["init", "-q", "-b", "main"]);
        std::fs::write(tools.join("tool.txt"), "tool\n").unwrap();
        let listed: Vec<String> = git::status(&f.repo, None).unwrap().changes.into_iter().map(|c| c.path).collect();
        assert_eq!(listed, ["tools/"]);
        assert_eq!(message("tools/", ChangeKind::Untracked), crate::lang::l("A repository of its own", "独立的仓库"));
    }

    // Rolling back. The same cases as in the Mac app's `SubmoduleTests`.

    impl Fixture {
        /// The app's changes as its list has them.
        fn changes(&self, staging: bool) -> Vec<FileChange> {
            git(&self.app, &["config", "diff.ignoreSubmodules", "none"]);
            let status = git::status_with(&self.repo, None, staging).unwrap();
            if staging { status.split } else { status.changes }
        }

        /// Where the library is: its step, what is checked out, and the step the index and HEAD have for it.
        fn places(&self) -> String {
            let step = |hash: String| self.steps.iter().position(|s| *s == hash).map_or(hash, |i| (i + 1).to_string());
            let at = |place: &Path, rev: &str| step(git(place, &["rev-parse", rev]));
            let branch = git(&self.library, &["rev-parse", "--abbrev-ref", "HEAD"]);
            let (now, index, head) = (at(&self.library, "HEAD"), at(&self.app, ":libs/core"), at(&self.app, "HEAD:libs/core"));
            format!("{now} {branch}, index {index}, HEAD {head}")
        }

        fn write(&self, path: &str, text: &str) {
            std::fs::write(self.app.join(path), text).unwrap();
        }

        /// A commit of the library's that no branch or tag has.
        fn step_of_its_own(&mut self) {
            git(&self.library, &["commit", "-q", "--allow-empty", "-m", "On its own"]);
            self.steps.push(git(&self.library, &["rev-parse", "HEAD"]));
        }

        #[track_caller]
        fn roll_back(&self, changes: &[FileChange]) -> Record {
            let (record, failure) = working_tree::rollback(changes, &self.repo).unwrap();
            assert_eq!(failure, None);
            record
        }
    }

    use crate::working_tree::{self, Record};

    #[test]
    fn rolling_back_checks_out_the_commit_of_the_repository_around_it() {
        if !git::is_available() {
            return;
        }
        for f in Fixture::both() {
            // On its branch, which is at the last step, and staged that way. A file goes back with it.
            f.write("note.txt", "note\n");
            git(&f.app, &["add", "note.txt"]);
            git(&f.app, &["commit", "-q", "-m", "A note"]);
            f.write("note.txt", "changed\n");
            git(&f.library, &["checkout", "-q", "main"]);
            git(&f.app, &["add", "-f", "libs/core"]);
            assert_eq!(f.places(), "3 main, index 3, HEAD 2");
            let listed = f.changes(false);
            assert_eq!(listed.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["libs/core", "note.txt"]);
            assert!(listed.iter().all(working_tree::can_roll_back));
            assert_eq!(outlook(&listed[0], &f.repo), Outlook::default());

            let record = f.roll_back(&listed);
            assert_eq!(f.places(), "2 HEAD, index 2, HEAD 2");
            assert!(f.changes(false).is_empty());

            // Undone, it is on its branch again.
            let (mut restored, skipped) = working_tree::undo(&record);
            restored.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!((restored.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), skipped), (vec!["libs/core", "note.txt"], 0));
            assert_eq!(f.places(), "3 main, index 2, HEAD 2");
            assert_eq!(f.changes(false).len(), 2);
        }
    }

    #[test]
    fn what_is_not_committed_inside_keeps_it_where_it_is() {
        if !git::is_available() {
            return;
        }
        for f in Fixture::both() {
            let stuck = |change: &FileChange| outlook(change, &f.repo).obstacle;
            git(&f.library, &["checkout", "-q", "--detach", &f.steps[2]]);
            f.write("libs/core/core.txt", "mine\n");
            let change = f.changes(false).remove(0);
            assert_eq!(stuck(&change), Some(Obstacle::ChangesInside));
            let refused = working_tree::rollback(std::slice::from_ref(&change), &f.repo).unwrap_err();
            assert_eq!(refused.message, Obstacle::ChangesInside.message("core"));
            assert_eq!(f.places(), "3 HEAD, index 2, HEAD 2");
            assert_eq!(std::fs::read_to_string(f.library.join("core.txt")).unwrap(), "mine\n");

            // Staged inside counts as well; a cherry-pick going on there too, with nothing changed.
            git(&f.library, &["add", "core.txt"]);
            assert_eq!(stuck(&change), Some(Obstacle::ChangesInside));
            git(&f.library, &["reset", "-q", "--hard"]);
            assert_eq!(stuck(&change), None);
            git(&f.library, &["update-ref", "CHERRY_PICK_HEAD", &f.steps[0]]);
            assert_eq!(stuck(&change), Some(Obstacle::ChangesInside));
            git(&f.library, &["update-ref", "-d", "CHERRY_PICK_HEAD"]);

            // Files git does not track there stay, and keep it in the list: with nothing else, there is nothing to do.
            f.write("libs/core/new.txt", "new\n");
            let record = f.roll_back(&[change]);
            assert_eq!(record.submodules.len(), 1);
            assert_eq!(f.places(), "2 HEAD, index 2, HEAD 2");
            assert!(f.library.join("new.txt").exists());
            assert_eq!(stuck(&f.changes(false)[0]), Some(Obstacle::AlreadyThere));

            // Something happened inside since: undoing leaves it alone.
            f.write("libs/core/core.txt", "mine\n");
            assert_eq!(working_tree::undo(&record).1, 1);
            assert_eq!(f.places(), "2 HEAD, index 2, HEAD 2");
            git(&f.library, &["checkout", "-q", "--", "core.txt"]);
            assert_eq!(working_tree::undo(&record).1, 0);
            assert_eq!(f.places(), "3 HEAD, index 2, HEAD 2");
        }
    }

    /// A commit made on no branch is told about; one that is not here yet is fetched.
    #[test]
    fn a_commit_of_its_own_and_one_that_is_not_here() {
        if !git::is_available() {
            return;
        }
        for mut f in Fixture::both() {
            f.step_of_its_own();
            let change = f.changes(false).remove(0);
            assert_eq!(outlook(&change, &f.repo).unnamed_commit.as_ref(), Some(&f.steps[3]));
            git(&f.library, &["branch", "mine"]);
            assert_eq!(outlook(&change, &f.repo), Outlook::default());

            // The library got a step more, and the app takes it, as a pull brings it in.
            let source = f.app.with_file_name("core");
            git(&source, &["commit", "-q", "--allow-empty", "-m", "Step 5"]);
            f.steps.push(git(&source, &["rev-parse", "HEAD"]));
            let take = |hash: &str| {
                git(&f.app, &["update-index", "--cacheinfo", &format!("160000,{hash},libs/core")]);
                git(&f.app, &["commit", "-q", "-m", "Another step"]);
            };
            take(&f.steps[4]);
            for place in [&f.app, &f.library] {
                git(place, &["config", "protocol.file.allow", "always"]);
            }
            assert_eq!(f.places(), "4 HEAD, index 5, HEAD 5");
            let moved = f.changes(false).remove(0);
            assert_eq!(outlook(&moved, &f.repo), Outlook { needs_fetch: true, ..Outlook::default() });
            let record = f.roll_back(&[moved]);
            assert_eq!(f.places(), "5 HEAD, index 5, HEAD 5");
            working_tree::undo(&record);
            assert_eq!(f.places(), "4 HEAD, index 5, HEAD 5");

            // One that is nowhere: git's own words, and it stays where it is.
            take(&"5".repeat(40));
            let (record, failure) = working_tree::rollback(&f.changes(false), &f.repo).unwrap();
            assert!(failure.is_some() && record.submodules.is_empty());
            assert!(f.places().starts_with("4 HEAD"));
        }
    }

    /// With the staging area (#35), the unstaged half goes back to what is staged, the staged one to HEAD.
    #[test]
    fn the_staging_area_has_a_commit_of_its_own() {
        if !git::is_available() {
            return;
        }
        for f in Fixture::both() {
            git(&f.library, &["checkout", "-q", "--detach", &f.steps[0]]);
            git(&f.app, &["add", "-f", "libs/core"]);
            git(&f.library, &["checkout", "-q", "--detach", &f.steps[2]]);
            assert_eq!(f.places(), "3 HEAD, index 1, HEAD 2");
            for (stage, there) in [(Stage::Unstaged, "1 HEAD, index 1, HEAD 2"), (Stage::Staged, "2 HEAD, index 2, HEAD 2")] {
                let half: Vec<FileChange> = f.changes(true).into_iter().filter(|c| c.stage == Some(stage)).collect();
                assert_eq!(half.len(), 1);
                let (record, failure) = crate::staging::rollback_staging(&half, &f.repo).unwrap();
                assert_eq!((failure, f.places().as_str()), (None, there));
                assert_eq!(working_tree::undo(&record).1, 0);
                assert_eq!(f.places(), "3 HEAD, index 1, HEAD 2");
            }
        }
    }

    /// A submodule inside the submodule goes along when it was at its own commit, and stays when it was not. In a merge
    /// that stopped at the submodule, HEAD's commit is what it goes back to.
    #[test]
    fn one_inside_goes_along_and_a_conflict_goes_to_head() {
        if !git::is_available() {
            return;
        }
        for mut f in Fixture::both() {
            let tool = f.app.with_file_name("tool");
            std::fs::create_dir_all(&tool).unwrap();
            git(&tool, &["init", "-q", "-b", "main"]);
            let tools: Vec<String> = (0..2)
                .map(|_| {
                    git(&tool, &["commit", "-q", "--allow-empty", "-m", "A tool"]);
                    git(&tool, &["rev-parse", "HEAD"])
                })
                .collect();
            // Beside where the library comes from: a full path here starts with `\\?\` on Windows, a computer's name to git.
            git(&f.library, &["submodule", "--quiet", "add", "../tool", "tool"]);
            let inside = f.library.join("tool");
            for hash in &tools {
                git(&inside, &["checkout", "-q", "--detach", hash]);
                git(&f.library, &["add", "-A"]);
                git(&f.library, &["commit", "-q", "-m", "With a tool"]);
                f.steps.push(git(&f.library, &["rev-parse", "HEAD"]));
            }
            // The app takes the one with the first tool; the second is checked out.
            git(&f.app, &["update-index", "--cacheinfo", &format!("160000,{},libs/core", f.steps[3])]);
            git(&f.app, &["commit", "-q", "-m", "The library with a tool"]);
            for place in [&f.app, &f.library, &inside] {
                git(place, &["config", "protocol.file.allow", "always"]);
            }
            assert_eq!(f.places(), "5 HEAD, index 4, HEAD 4");
            let at = |hash: &str| git(&inside, &["rev-parse", "HEAD"]) == hash;
            let record = f.roll_back(&f.changes(false));
            assert_eq!(f.places(), "4 HEAD, index 4, HEAD 4");
            assert!(at(&tools[0]));
            working_tree::undo(&record);
            assert_eq!(f.places(), "5 HEAD, index 4, HEAD 4");
            assert!(at(&tools[1]));

            // Not where the library has it: left alone, there and back.
            git(&inside, &["checkout", "-q", "--detach", &tools[0]]);
            let record = f.roll_back(&f.changes(false));
            assert_eq!(f.places(), "4 HEAD, index 4, HEAD 4");
            working_tree::undo(&record);
            assert_eq!(f.places(), "5 HEAD, index 4, HEAD 4");
            assert!(at(&tools[0]));

            // Each side of the merge has a commit the other has not.
            git(&f.library, &["checkout", "-q", "--force", "--detach", &f.steps[1]]);
            git(&f.app, &["switch", "-q", "-c", "other", "HEAD~1"]);
            f.step_of_its_own();
            git(&f.app, &["commit", "-q", "-a", "-m", "Theirs"]);
            git(&f.app, &["merge", "-q", "main"]);
            let conflict = f.changes(false);
            assert_eq!(conflict.iter().map(|c| (c.kind, c.is_submodule)).collect::<Vec<_>>(), [(ChangeKind::Conflicted, true)]);
            git(&f.library, &["checkout", "-q", "--detach", &f.steps[0]]);
            f.roll_back(&conflict);
            assert_eq!(f.places(), "6 HEAD, index 6, HEAD 6");
        }
    }

    #[test]
    fn only_one_that_is_where_it_was_rolls_back() {
        let change = |kind| {
            let mut change = FileChange::new("libs/core", None, kind);
            change.is_submodule = true;
            change
        };
        assert!([ChangeKind::Modified, ChangeKind::Added, ChangeKind::Conflicted].map(change).iter().all(working_tree::can_roll_back));
        assert!(![ChangeKind::Deleted, ChangeKind::Renamed, ChangeKind::Untracked].map(change).iter().any(working_tree::can_roll_back));
    }
}
