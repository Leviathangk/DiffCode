//! "Create Patch…" and "Copy as Patch" (#141): picked commits, or the local changes to picked files, as one patch file
//! that git on any computer applies.

use std::collections::HashSet;
use std::path::PathBuf;

use super::project::ProjectId;
use super::{App, MenuItem, PlatformRequest};
use crate::core::git::{Commit, FileChange};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::{patches, text_codec};
use crate::platform::FileKind;

/// What a patch is made of.
#[derive(Clone, Debug)]
pub enum PatchSource {
    /// Commits, newest first, as the lists run.
    Commits(Vec<Commit>),
    /// What the working tree changes in these files, against HEAD.
    Changes(Vec<FileChange>),
}

impl PatchSource {
    /// How many commits or files can be in it: not merges, nor files with conflicts. A file with a staged and an
    /// unstaged half (#35) is one.
    pub fn count(&self) -> usize {
        match self {
            PatchSource::Commits(commits) => commits.iter().filter(|c| !c.is_merge()).count(),
            PatchSource::Changes(changes) => changes.iter().filter(|c| patches::takes(c)).map(|c| &c.path).collect::<HashSet<_>>().len(),
        }
    }

    /// A commit's patch is named after it; several commits', and local changes', after the project.
    fn file_name(&self, project: &str) -> String {
        let count = self.count();
        match self {
            PatchSource::Commits(commits) if count == 1 => {
                patches::file_name(commits.iter().find(|c| !c.is_merge()).map_or(project, |c| &c.subject))
            }
            PatchSource::Commits(_) => patches::file_name(&format!("{project} {count} commits")),
            PatchSource::Changes(_) => patches::file_name(project),
        }
    }
}

/// The commits that are not in a patch, for the toast after it.
fn left_out_note(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => l(" · 1 commit has no patch (a merge, or empty)", " · 有 1 个提交没有补丁（合并或空提交）"),
        _ => lf!(" · {count} commits have no patch (merges, or empty)", " · 有 {count} 个提交没有补丁（合并或空提交）"),
    }
}

impl App {
    /// The two items, for a commit's right-click menu, greyed out for merges alone; and for a file's or folder's in the
    /// Changes list, which has none when there is nothing to put in.
    pub fn patch_items(&self, source: PatchSource, id: ProjectId) -> [MenuItem; 2] {
        let count = source.count();
        let title = match (&source, count) {
            (_, 0 | 1) => l("Create Patch…", "创建补丁…"),
            (PatchSource::Commits(_), _) => lf!("Create Patch from {count} Commits…", "为 {count} 个提交创建补丁…"),
            (PatchSource::Changes(_), _) => lf!("Create Patch from {count} Files…", "为 {count} 个文件创建补丁…"),
        };
        let copied = source.clone();
        [
            MenuItem::new(title, move |app| app.present_patch(source, id)).disabled(count == 0),
            MenuItem::new(l("Copy as Patch", "复制为补丁"), move |app| app.copy_patch(copied, id)).disabled(count == 0),
        ]
    }

    pub fn present_patch(&mut self, source: PatchSource, id: ProjectId) {
        let Some(name) = self.project(id).map(|p| source.file_name(&p.name)) else { return };
        self.requests.push(PlatformRequest::SaveFile {
            title: l("Create Patch", "创建补丁"),
            name,
            kind: FileKind { name: l("Patch file", "补丁文件"), extension: "patch".into() },
            then: Box::new(move |app, path| app.write_patch(source, path, id)),
        });
    }

    /// Writes the patch on this computer, wherever the repository is, byte for byte as git gives it.
    pub fn write_patch(&mut self, source: PatchSource, path: PathBuf, id: ProjectId) {
        let path = if path.extension().is_none() { path.with_extension("patch") } else { path };
        self.make_patch(source, id, move |app, data, left_out| {
            let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::write(&path, data) {
                Ok(()) => {
                    let text = lf!("Created {file}", "已创建 {file}") + &left_out_note(left_out);
                    app.show_toast_action(text, l("Reveal in File Explorer", "在资源管理器中显示"), move |app| {
                        app.requests.push(PlatformRequest::Reveal(path))
                    });
                }
                Err(e) => app.show_failure(lf!("Could not create {file}", "无法创建 {file}"), &e, None),
            }
        });
    }

    pub fn copy_patch(&mut self, source: PatchSource, id: ProjectId) {
        self.make_patch(source, id, |app, data, left_out| {
            let mut text = l("Copied the patch", "已复制补丁") + &left_out_note(left_out);
            if std::str::from_utf8(&data).is_err() {
                // Text is all a clipboard holds: files in another encoding apply from a file only.
                text += &l(
                    " · not all of it is UTF-8: to apply it, use Create Patch…",
                    " · 其中有非 UTF-8 的内容，要应用请用“创建补丁…”",
                );
            }
            app.requests.push(PlatformRequest::Copy(text_codec::decode(&data)));
            app.show_toast(text);
        });
    }

    /// Puts the patch together and hands it on with the number of commits left out; says so when there is nothing in it.
    fn make_patch(&mut self, source: PatchSource, id: ProjectId, done: impl FnOnce(&mut App, Vec<u8>, usize) + 'static) {
        // What was typed in the viewer goes to disk first: the patch has the files as they are there.
        if matches!(source, PatchSource::Changes(_)) && !self.viewer.save_edits() {
            return;
        }
        self.run_activity(
            l("Creating the patch…", "正在创建补丁…"),
            false,
            id,
            move |dir, _| match source {
                PatchSource::Commits(commits) => {
                    let hashes: Vec<String> = commits.into_iter().map(|c| c.hash).collect();
                    patches::of_commits(&hashes, dir).map(|made| (made.data, made.left_out))
                }
                PatchSource::Changes(changes) => patches::of_changes(&changes, dir).map(|data| (data, 0)),
            },
            move |app, result| match result {
                Ok((data, _)) if data.is_empty() => app.show_toast(l("Nothing in it to put in a patch", "没有可以写进补丁的改动")),
                Ok((data, left_out)) => done(app, data, left_out),
                Err(e) => app.show_failure(l("Could not create the patch", "无法创建补丁"), &e, None),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::app::change_tree::ChangeRow;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::core::git;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    /// A project "shop" with two commits and a merge, one changed file and one new one, and a clone from before them.
    fn shop(base: &Path) -> (App, PathBuf, PathBuf) {
        let root = base.join("shop");
        std::fs::create_dir(&root).unwrap();
        let configure = |dir: &Path| {
            for (key, value) in
                [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
            {
                sh(dir, &["config", key, value]);
            }
        };
        sh(&root, &["init", "-q", "-b", "main"]);
        configure(&root);
        std::fs::write(root.join("cart.py"), "one\n").unwrap();
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-q", "-m", "Start the shop"]);
        sh(base, &["clone", "-q", "shop", "clone"]);
        let clone = base.join("clone");
        configure(&clone);
        std::fs::write(root.join("cart.py"), "one\ntwo\n").unwrap();
        sh(&root, &["commit", "-qam", "Add two: the cart"]);
        sh(&root, &["switch", "-q", "-c", "side", "HEAD~1"]);
        std::fs::write(root.join("side.txt"), "side\n").unwrap();
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-q", "-m", "Beside it"]);
        sh(&root, &["switch", "-q", "main"]);
        sh(&root, &["merge", "-q", "--no-edit", "side"]);
        std::fs::write(root.join("cart.py"), "one\ntwo\nthree\n").unwrap();
        std::fs::write(root.join("fresh.txt"), "new\n").unwrap();
        let mut app = App::new(Settings::load(&base.join("settings.ini")));
        let mut p = Project::new(1, root.clone());
        p.refresh();
        app.projects = vec![p];
        app.next_project_id = 2;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects[0].has_loaded && !app.projects[0].is_refreshing);
        (app, root, clone)
    }

    /// What the last request puts on the clipboard, or asks to save.
    fn copied(app: &mut App) -> Option<String> {
        app.requests.drain(..).rev().find_map(|r| if let PlatformRequest::Copy(text) = r { Some(text) } else { None })
    }

    fn idle(app: &App) -> bool {
        app.projects[0].activity.is_none()
    }

    #[test]
    fn picked_commits_are_saved_as_one_patch_named_and_told_about() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root, clone) = shop(dir.path());
        let commits = git::log(&root, 0, 10, "", false, None).unwrap();
        assert_eq!(commits.len(), 4);
        let merge = commits.iter().find(|c| c.is_merge()).unwrap().clone();
        let cart = commits.iter().find(|c| c.subject.starts_with("Add two")).unwrap().clone();
        // A merge has no patch.
        let items = app.patch_items(PatchSource::Commits(vec![merge.clone()]), 1);
        assert!(items.iter().all(|i| !i.enabled));
        let items = app.patch_items(PatchSource::Commits(vec![cart.clone()]), 1);
        assert!(items.iter().all(|i| i.enabled) && !items[0].title.contains('1'), "{}", items[0].title);
        let newer: Vec<Commit> = commits[..3].to_vec();
        let source = PatchSource::Commits(newer);
        assert!(app.patch_items(source.clone(), 1)[0].title.contains('2'), "of three picked, two can be in it");
        // One is named after its subject, several after the project.
        assert_eq!(PatchSource::Commits(vec![cart]).file_name("shop"), "Add-two-the-cart.patch");
        assert_eq!(source.file_name("shop"), "shop-2-commits.patch");
        app.present_patch(source, 1);
        let Some(PlatformRequest::SaveFile { name, kind, then, .. }) = app.requests.pop() else { panic!("no save dialog") };
        assert_eq!((name.as_str(), kind.extension.as_str()), ("shop-2-commits.patch", "patch"));
        // Typed without an extension, the file gets one.
        then(&mut app, dir.path().join("two"));
        settle(&mut app, idle);
        let made = dir.path().join("two.patch");
        sh(&clone, &["am", "-q", &made.to_string_lossy()]);
        assert_eq!(sh(&clone, &["rev-parse", "HEAD^{tree}"]), sh(&root, &["rev-parse", "HEAD^{tree}"]));
        let toast = app.toast.as_ref().unwrap().text.clone();
        assert!(toast.contains("two.patch") && toast.contains('1'), "the merge left out is told: {toast}");
    }

    #[test]
    fn local_changes_are_copied_as_a_patch_that_applies() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root, clone) = shop(dir.path());
        sh(&clone, &["pull", "-q", "--ff-only"]);
        let changes = app.edit_targets(&ChangeRow::file_id("cart.py"), 1);
        assert_eq!(changes.len(), 1);
        let every = app.project(1).unwrap().changes().to_vec();
        assert!(app.patch_items(PatchSource::Changes(every.clone()), 1)[0].title.contains('2'));
        assert_eq!(PatchSource::Changes(every.clone()).file_name("shop"), "shop.patch");
        app.copy_patch(PatchSource::Changes(changes), 1);
        settle(&mut app, idle);
        let one = copied(&mut app).unwrap();
        assert!(one.contains("+three") && !one.contains("fresh.txt"), "{one}");
        app.copy_patch(PatchSource::Changes(every), 1);
        settle(&mut app, idle);
        let file = dir.path().join("all.patch");
        std::fs::write(&file, copied(&mut app).unwrap()).unwrap();
        sh(&clone, &["apply", &file.to_string_lossy()]);
        for name in ["cart.py", "fresh.txt"] {
            assert_eq!(std::fs::read(clone.join(name)).unwrap(), std::fs::read(root.join(name)).unwrap(), "{name}");
        }
    }

    #[test]
    fn with_nothing_left_to_put_in_no_file_is_made() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root, _) = shop(dir.path());
        let changes = app.edit_targets(&ChangeRow::file_id("cart.py"), 1);
        sh(&root, &["checkout", "-q", "--", "cart.py"]);
        app.write_patch(PatchSource::Changes(changes), dir.path().join("none.patch"), 1);
        settle(&mut app, idle);
        assert!(!dir.path().join("none.patch").exists());
        assert!(app.toast.is_some());
    }
}
