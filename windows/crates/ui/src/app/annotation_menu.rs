//! The Annotate column's own right-click menu (#119): what can be done with the commit of the line under the pointer,
//! as the JetBrains IDEs offer it in theirs.

use super::change_tree::ChangeRow;
use super::project::{ProjectId, ProjectTab};
use super::{App, MenuItem};
use crate::core::annotations::{AnnotationEntry, LineAnnotations};
use crate::core::diff::{DiffRequest, Source};
use crate::core::git::{self, Commit};
use crate::core::history;
use crate::core::lang::l;

impl App {
    /// The menu for `line` of the right side (0-based; None below the last line), as `annotations` has it. A line not
    /// committed yet leaves only the item that turns Annotate off.
    pub fn annotation_menu(&self, line: Option<usize>, annotations: Option<&LineAnnotations>) -> Vec<MenuItem> {
        let entry = line.and_then(|l| annotations?.entry_at_line(l).cloned());
        let origin = line.and_then(|l| annotations?.origin_at_line(l));
        let has = entry.is_some();
        let has_previous = entry.as_ref().is_some_and(|e| e.previous.is_some());
        let with = |entry: &Option<AnnotationEntry>, action: fn(&mut App, AnnotationEntry, Option<usize>)| {
            let entry = entry.clone();
            move |app: &mut App| {
                if let Some(entry) = entry {
                    action(app, entry, origin);
                }
            }
        };
        vec![
            MenuItem::new(l("Close Annotations", "关闭追溯"), |app| {
                if app.viewer.annotating {
                    app.viewer.toggle_annotate();
                }
            }),
            MenuItem::separator(),
            MenuItem::new(l("Show Diff", "查看这次提交的改动"), with(&entry, |app, e, _| app.show_annotation_diff(e))).disabled(!has),
            MenuItem::new(l("Copy Hash", "复制哈希"), with(&entry, |app, e, _| app.copy_text(e.hash))).disabled(!has),
            MenuItem::separator(),
            MenuItem::new(l("Annotate Revision", "追溯这个版本"), with(&entry, |app, e, origin| app.open_revision(e.hash, e.path, origin)))
                .disabled(!has),
            // Not for the commit that added the file: there is nothing before it.
            MenuItem::new(l("Annotate Previous Revision", "追溯上一版本"), with(&entry, |app, e, origin| app.annotate_previous_revision(e, origin)))
                .disabled(!has_previous),
            MenuItem::separator(),
            MenuItem::new(l("Show in File History", "在文件历史中显示"), with(&entry, |app, e, _| app.open_annotation(e))).disabled(!has),
        ]
    }

    /// The project the viewer's request belongs to, when it is the one selected.
    fn annotated_project(&self) -> Option<(ProjectId, DiffRequest)> {
        let id = self.selected?;
        let request = self.viewer.request.clone()?;
        (self.project(id)?.url == request.root).then_some((id, request))
    }

    /// Show Diff: the commit in the Log as the branch lists it (not the file's history), with this file's change in
    /// it on screen and the commit's other files beside it.
    pub fn show_annotation_diff(&mut self, entry: AnnotationEntry) {
        let Some((id, request)) = self.annotated_project() else { return };
        let hash = entry.hash.clone();
        let file = ChangeRow::file_id(if entry.path.is_empty() { &request.path } else { &entry.path });
        self.selected_group = None;
        let Some(p) = self.project_mut(id) else { return };
        p.history = None;
        p.history_paths.clear();
        p.log_range = None;
        p.log_query.set_text("");
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.show_tab(ProjectTab::Log);
        p.commits.clear();
        p.pick_commit(Some(hash.clone()));
        p.selected_commit_file_id = Some(file.clone());
        self.list_visible = true;
        self.mark_in_docked_graph(&hash);
        fn pick(app: &mut App, id: ProjectId, hash: String, file: String) {
            let Some(p) = app.project_mut(id) else { return };
            p.ask_for_commit_file(&hash, ChangeRow::path_of(&file));
            p.pick_commit(Some(hash));
            // Kept by the files' loading, as the commit has it.
            p.selected_commit_file_id = Some(file);
            app.commit_selection_changed(id);
        }
        // A commit far down a long history: enough of it in one go.
        let completion = Box::new(move |app: &mut App| {
            let Some(p) = app.project(id) else { return };
            if p.history.is_some() {
                return;
            }
            if p.commits.iter().any(|c| c.hash == hash) {
                pick(app, id, hash, file);
                return;
            }
            // Not on the branches the Log lists (or hidden by its filters): shown at the top anyway.
            let url = p.url.clone();
            app.jobs.spawn(
                {
                    let hash = hash.clone();
                    move || history::commit(&hash, &url)
                },
                move |app: &mut App, commit: Option<Commit>| {
                    let Some(p) = app.project_mut(id) else { return };
                    if p.history.is_some() {
                        return;
                    }
                    if let Some(commit) = commit {
                        p.commits.insert(0, commit);
                    }
                    pick(app, id, hash, file);
                },
            );
        });
        self.project_mut(id).expect("project").load_log(true, 2000, Some(completion));
        self.focus_list();
    }

    /// Annotate Revision: the file as commit `hash` has it at `path`, on its own (read-only, no diff) and annotated, at
    /// `line` (0-based). It stays on screen until something else is picked.
    pub fn open_revision(&mut self, hash: String, path: String, line: Option<usize>) {
        let Some((id, current)) = self.annotated_project() else { return };
        let request = DiffRequest {
            root: current.root.clone(),
            path: if path.is_empty() { current.path.clone() } else { path },
            old_path: None,
            kind: None,
            source: Source::Revision { hash },
            ignore_whitespace: false,
            index_version: None,
        };
        let Some(p) = self.project_mut(id) else { return };
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.viewer_closed = None;
        // Into the preview tab (#120), or the tab kept open that has it.
        if self.kept_tab_takes(&request, id, line.map(|l| l + 1)) {
            return;
        }
        self.project_mut(id).expect("project").revision_view = Some(request.clone());
        self.viewer.open(request, line.map(|l| l + 1), false);
        self.note_preview(id);
    }

    /// Annotate Previous Revision: the file as it was just before the line's commit (the commit and path git blame
    /// names as `previous`, so a rename is followed), at the line where the commit's line was: an unchanged line where
    /// it stood, a changed one where its change starts.
    pub fn annotate_previous_revision(&mut self, entry: AnnotationEntry, line: Option<usize>) {
        let Some((previous, previous_path)) = entry.previous.clone() else { return };
        let Some((_, from)) = self.annotated_project() else { return };
        let path = if entry.path.is_empty() { from.path.clone() } else { entry.path.clone() };
        let root = from.root.clone();
        let hash = entry.hash.clone();
        let (old_hash, old_path) = (previous.clone(), previous_path.clone());
        self.jobs.spawn(
            move || {
                let line = line?;
                let new = git::blob(&hash, &path, &root)?;
                let old = git::blob(&old_hash, &old_path, &root)?;
                history::previous_line(line, &new, &old, &root)
            },
            move |app: &mut App, mapped: Option<usize>| {
                // Moved on meanwhile: what was picked stays.
                if app.viewer.request.as_ref() != Some(&from) {
                    return;
                }
                app.open_revision(previous, previous_path, mapped);
            },
        );
    }

    /// A row of a list was picked, the one already selected too: a file at a commit opened from the Annotate column
    /// (#119) makes way for what the list has picked.
    pub fn picked_in_list(&mut self, id: ProjectId) {
        let Some(p) = self.project_mut(id) else { return };
        let had_revision = p.revision_view.take().is_some();
        // A tab chosen on its own makes way for the pick too (#120), even the row already highlighted for it.
        let had_tab = !p.follows_list;
        if had_tab {
            p.follows_list = true;
            let picked = match p.tab {
                ProjectTab::Changes if p.comparison.is_some() => p.compare_selected_id.clone(),
                ProjectTab::Changes => p.selected_change_id.clone(),
                ProjectTab::Log => None,
            };
            let picked = picked.filter(|s| s.starts_with("f:")).map(|s| ChangeRow::path_of(&s).to_string());
            if picked.is_none() || p.browsed_path != picked {
                p.browsed_path = None;
            }
        }
        if had_revision || had_tab {
            self.sync_viewer();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::core::history::BlameEntry;

    fn git(root: &Path, args: &[&str]) {
        assert!(Command::new("git").args(args).current_dir(root).status().unwrap().success(), "git {args:?}");
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    /// A repository whose cart was added, changed, moved and changed again, with a note changed and not committed.
    fn repository(dir: &Path) -> PathBuf {
        let root = dir.join("shop");
        std::fs::create_dir_all(root.join("old")).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "Test Author"], &["config", "user.email", "test@example.com"],
                     &["config", "commit.gpgsign", "false"], &["config", "core.autocrlf", "false"]] {
            git(&root, args);
        }
        std::fs::write(root.join("old/Cart.kt"), "one\ntwo\nthree\nfour\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "Add the cart"]);
        std::fs::write(root.join("old/Cart.kt"), "one\nnew\ntwo\nTHREE\nfour\n").unwrap();
        git(&root, &["commit", "-q", "-am", "Change the cart"]);
        std::fs::create_dir_all(root.join("src")).unwrap();
        git(&root, &["mv", "old/Cart.kt", "src/Cart.kt"]);
        git(&root, &["commit", "-q", "-m", "Move the cart"]);
        std::fs::write(root.join("notes.txt"), "x\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "Notes"]);
        std::fs::write(root.join("notes.txt"), "changed\n").unwrap();
        root
    }

    fn app_with(dir: &Path, root: PathBuf) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        let mut p = Project::new(1, root);
        p.refresh();
        app.projects = vec![p];
        app.next_project_id = 2;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects[0].has_loaded && !app.projects[0].is_refreshing);
        app.sync_viewer();
        app
    }

    fn hash(root: &Path, rev: &str) -> String {
        crate::core::history::commit(rev, root).unwrap().hash
    }

    fn entry(hash: &str, path: &str, previous: Option<(String, String)>) -> AnnotationEntry {
        let blame = crate::core::history::Blame {
            entries: vec![BlameEntry { hash: hash.into(), author: "Test Author".into(), path: path.into(), previous, ..Default::default() }],
            lines: vec![Some(0)],
            origins: vec![Some(0)],
        };
        LineAnnotations::from_blame(&blame, 1).entries[0].clone()
    }

    #[test]
    fn the_menu_offers_only_closing_on_a_line_not_committed() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::new(Settings::load(&dir.path().join("settings.ini")));
        let blame = crate::core::history::Blame {
            entries: vec![
                BlameEntry { hash: "a".repeat(40), path: "src/Cart.kt".into(), ..Default::default() },
                BlameEntry { hash: "b".repeat(40), path: "src/Cart.kt".into(), previous: Some(("a".repeat(40), "src/Cart.kt".into())), ..Default::default() },
            ],
            lines: vec![Some(0), Some(1), None],
            origins: vec![Some(0), Some(3), None],
        };
        let annotations = LineAnnotations::from_blame(&blame, 3);
        let states = |line: Option<usize>| -> Vec<(String, bool)> {
            app.annotation_menu(line, Some(&annotations)).into_iter().filter(|i| !i.separator).map(|i| (i.title, i.enabled)).collect()
        };
        let uncommitted = states(Some(2));
        assert_eq!(uncommitted.len(), 6);
        assert_eq!(uncommitted.iter().filter(|(_, on)| *on).count(), 1, "only closing: {uncommitted:?}");
        let added = states(Some(0));
        assert_eq!(added.iter().filter(|(_, on)| !*on).count(), 1, "only the previous revision is off: {added:?}");
        assert!(states(Some(1)).iter().all(|(_, on)| *on));
        assert_eq!(states(None), uncommitted, "below the last line");
    }

    /// Annotate Revision: the file as a commit had it, on its own and read-only, kept through refreshes until something
    /// else is picked.
    #[test]
    fn the_file_at_a_commit_stays_on_screen_until_something_else_is_picked() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path());
        let mut app = app_with(dir.path(), root.clone());
        assert_eq!(app.viewer.request.as_ref().map(|r| r.path.as_str()), Some("notes.txt"));

        let change = hash(&root, "HEAD~2");
        app.open_revision(change.clone(), "old/Cart.kt".into(), Some(3));
        let request = app.projects[0].revision_view.clone().expect("kept");
        assert_eq!(request.source, Source::Revision { hash: change.clone() });
        assert_eq!(app.viewer.request.as_ref(), Some(&request));
        settle(&mut app, |app| app.viewer.document().is_some() && !app.viewer.is_loading);
        let doc = app.viewer.document().unwrap();
        assert!(doc.is_plain_file, "on its own, no diff");
        assert_eq!(doc.right.lines(), ["one", "new", "two", "THREE", "four"], "as that commit has it");
        assert_eq!(doc.right_title, change[..7]);
        assert!(app.viewer.canvas.editor.is_none(), "never edited");
        assert!(app.viewer.can_annotate());

        // Refreshes and the file's own events leave it on screen.
        app.projects[0].refresh();
        settle(&mut app, |app| !app.projects[0].is_refreshing);
        app.sync_viewer();
        assert_eq!(app.viewer.request.as_ref(), Some(&request));

        // A click on the row already selected brings its diff back.
        app.picked_in_list(1);
        assert!(app.projects[0].revision_view.is_none());
        assert_eq!(app.viewer.request.as_ref().map(|r| r.path.as_str()), Some("notes.txt"));
        assert!(matches!(app.viewer.request.as_ref().map(|r| &r.source), Some(Source::Worktree { .. })));

        // Another tab lets go of it too.
        app.open_revision(change, "old/Cart.kt".into(), None);
        assert!(app.projects[0].revision_view.is_some());
        app.set_tab(ProjectTab::Log);
        assert!(app.projects[0].revision_view.is_none());
    }

    /// Show Diff: the commit in the branch's Log, not the file's history, with the file picked among its files; and
    /// from there Annotate Previous Revision, the file as the commit before had it.
    #[test]
    fn show_diff_opens_the_commit_in_the_log_with_the_file_picked() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path());
        let mut app = app_with(dir.path(), root.clone());
        app.projects[0].history = Some(crate::app::project::HistoryFilter { path: "src/Cart.kt".into(), lines: None, rev: "HEAD".into(), folder: false });

        let (add, change) = (hash(&root, "HEAD~3"), hash(&root, "HEAD~2"));
        let picked = entry(&change, "old/Cart.kt", Some((add.clone(), "old/Cart.kt".into())));
        app.show_annotation_diff(picked.clone());
        assert_eq!(app.projects[0].tab, ProjectTab::Log);
        assert!(app.projects[0].history.is_none(), "the branch's history, not the file's");
        let shows_commit = |app: &App| matches!(app.viewer.request.as_ref().map(|r| &r.source), Some(Source::Commit { hash, .. }) if *hash == change);
        settle(&mut app, shows_commit);
        assert_eq!(app.projects[0].selected_commit_id.as_deref(), Some(change.as_str()));
        assert_eq!(app.projects[0].selected_commit_file_id.as_deref(), Some(ChangeRow::file_id("old/Cart.kt").as_str()));
        assert_eq!(app.viewer.request.as_ref().map(|r| r.path.as_str()), Some("old/Cart.kt"));
        assert!(app.projects[0].commits.len() > 1, "the commit among the branch's others");

        app.annotate_previous_revision(picked, Some(3));
        let previous = Source::Revision { hash: add };
        settle(&mut app, |app| app.viewer.request.as_ref().map(|r| &r.source) == Some(&previous) && app.viewer.document().is_some() && !app.viewer.is_loading);
        assert_eq!(app.viewer.request.as_ref().map(|r| r.path.as_str()), Some("old/Cart.kt"));
        assert!(app.projects[0].revision_view.is_some());
        assert_eq!(app.viewer.document().unwrap().right.lines(), ["one", "two", "three", "four"]);
    }
}
