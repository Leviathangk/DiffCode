//! What a diff shows of a submodule (#170). Git keeps no file for one, only the commit it is at, and words that as a line
//! of text: "Subproject commit 6f2a…", with "-dirty" behind it when something inside is changed and not committed.
//!
//! The Mac app does the same in `Submodule.swift`.

use crate::diff::{DiffRequest, Source};
use crate::git::{self, EMPTY_TREE, INDEX_REV};
use crate::remote::ConflictBase;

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
        Source::Folders { .. } => None,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{self, Content};
    use crate::git::ChangeKind;
    use std::path::{Path, PathBuf};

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
}
