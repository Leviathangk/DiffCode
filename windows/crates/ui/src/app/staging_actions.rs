//! The staging-area mode (#35) in the window: a tick in the list stages a file or takes it out of the index, a tick in
//! the diff does the same for one change, and selected lines go in or out on their own. Each of it is on the Ctrl+Z
//! list, since a staged version that is in no file would otherwise be lost by unstaging it.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::project::ProjectId;
use super::{App, UndoItem, UndoPart};
use crate::core::commit::ChangeLine;
use crate::core::git::{ChangeKind, FileChange, Stage};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::staging::{self, IndexSnapshot};
use crate::core::working_tree::{self, Record};

/// One repository's change of the index, run away from the window.
type StagingWork = Box<dyn FnOnce(&Path) -> working_tree::Result<IndexSnapshot> + Send>;

/// What to say when nothing would go into a commit.
pub fn nothing_to_commit_hint(staging: bool) -> String {
    if staging {
        l("Stage the files to commit first", "先暂存要提交的文件")
    } else {
        l("Tick the files to commit", "先勾选要提交的文件")
    }
}

impl App {
    /// A tick in the list, Space, or a folder's or group's tick: in the staging-area mode it stages the files or takes
    /// them out of the index; otherwise it picks what goes into the next commit. Several repositories (a group's list,
    /// #32) are staged in one step, which one Ctrl+Z takes back.
    pub fn set_ticked(&mut self, parts: Vec<(ProjectId, Vec<FileChange>)>, included: bool) {
        let mut staging = Vec::new();
        for (id, files) in parts {
            let Some(p) = self.project_mut(id) else { continue };
            if p.staging() {
                staging.push((id, files));
            } else {
                p.set_included(included, &files);
            }
        }
        if !staging.is_empty() {
            self.set_staged(staging, included);
        }
        self.update_commit_ticks();
    }

    /// Stages the files (their unstaged half), or takes them out of the index (their staged half).
    pub fn set_staged(&mut self, parts: Vec<(ProjectId, Vec<FileChange>)>, staged: bool) {
        let wanted = if staged { Stage::Unstaged } else { Stage::Staged };
        let conflicted = parts.iter().any(|(_, files)| files.iter().any(|c| c.kind == ChangeKind::Conflicted));
        let mut work: Vec<(ProjectId, Vec<FileChange>)> = Vec::new();
        for (id, changes) in parts {
            let mut seen = HashSet::new();
            let targets: Vec<FileChange> = changes
                .into_iter()
                .filter(|c| c.stage == Some(wanted) && c.kind != ChangeKind::Conflicted && seen.insert(c.path.clone()))
                .collect();
            if !targets.is_empty() {
                work.push((id, targets));
            }
        }
        let targets: Vec<&FileChange> = work.iter().flat_map(|(_, t)| t.iter()).collect();
        if targets.is_empty() {
            if conflicted {
                self.show_toast(l("Resolve the conflict, then Mark as Resolved", "先解决冲突，再“标记为已解决”"));
            }
            return;
        }
        if self.is_applying_edit {
            return;
        }
        // Staging takes the file from disk: what was just typed goes with it.
        if staged && !self.viewer.save_edits() {
            return;
        }
        let n = targets.len();
        let summary = match (staged, n) {
            (true, 1) => {
                let name = targets[0].name();
                lf!("Staged {name}", "已暂存 {name}")
            }
            (true, _) => lf!("Staged {n} files", "已暂存 {n} 个文件"),
            (false, 1) => {
                let name = targets[0].name();
                lf!("Unstaged {name}", "已取消暂存 {name}")
            }
            (false, _) => lf!("Unstaged {n} files", "已取消暂存 {n} 个文件"),
        };
        // Unstaging a file that was changed again after it was staged drops a version that is nowhere else: say how to
        // get it back. Everything else is plain to see in the list and needs no word.
        let loses_version = !staged && targets.iter().any(|c| c.worktree_state != ' ');
        let jobs: Vec<(ProjectId, StagingWork)> = work
            .into_iter()
            .map(|(id, targets)| {
                let job: StagingWork = Box::new(move |root: &Path| {
                    if staged {
                        staging::stage(&targets, root)
                    } else {
                        staging::unstage(&targets, root)
                    }
                });
                (id, job)
            })
            .collect();
        self.run_staging(jobs, summary, loses_version);
    }

    /// Stages or unstages some lines of the change on screen: those of an unstaged change go into the index, those of a
    /// staged one come out of it.
    pub fn move_staging_lines(&mut self, id: ProjectId, lines: HashSet<ChangeLine>, change: FileChange, whole: bool) {
        if self.is_applying_edit || lines.is_empty() || !self.viewer.save_edits() {
            return;
        }
        let name = change.name().to_string();
        let staging = !change.is_staged();
        let summary = match (whole, staging) {
            (true, true) => lf!("Staged a change in {name}", "已暂存 {name} 里的一处变更"),
            (true, false) => lf!("Unstaged a change in {name}", "已取消暂存 {name} 里的一处变更"),
            (false, true) => lf!("Staged lines of {name}", "已暂存 {name} 的部分行"),
            (false, false) => lf!("Unstaged lines of {name}", "已取消暂存 {name} 的部分行"),
        };
        let job: StagingWork = Box::new(move |root: &Path| staging::move_lines(&lines, &change, root));
        self.run_staging(vec![(id, job)], summary, false);
    }

    /// Runs changes of the index away from the window, one repository after another, then puts them on the Ctrl+Z list
    /// as one step and reads the lists again.
    fn run_staging(&mut self, work: Vec<(ProjectId, StagingWork)>, summary: String, announce: bool) {
        let work: Vec<(ProjectId, PathBuf, StagingWork)> =
            work.into_iter().filter_map(|(id, job)| self.project(id).map(|p| (id, p.url.clone(), job))).collect();
        if work.is_empty() {
            return;
        }
        self.is_applying_edit = true;
        self.jobs.spawn(
            move || work.into_iter().map(|(id, root, job)| (id, job(&root).map(|s| (root, s)))).collect::<Vec<_>>(),
            move |app: &mut App, results: Vec<(ProjectId, working_tree::Result<(PathBuf, IndexSnapshot)>)>| {
                app.is_applying_edit = false;
                let mut parts = Vec::new();
                let mut failure = None;
                for (id, result) in results {
                    match result {
                        Ok((root, snapshot)) => {
                            let mut record = Record::new(&root);
                            record.index = Some(Box::new(snapshot));
                            parts.push(UndoPart { record, project: id });
                        }
                        Err(e) => {
                            failure.get_or_insert(e);
                        }
                    }
                    if let Some(p) = app.project_mut(id) {
                        p.refresh();
                    }
                }
                let done = !parts.is_empty();
                if done {
                    app.push_undo(UndoItem { parts, summary });
                }
                match failure {
                    Some(e) => {
                        let note = done.then(|| l("Part of it was done. Ctrl+Z takes that part back.", "有一部分已经完成，按 Ctrl+Z 可以撤销这一部分。"));
                        app.show_failure(l("Could not change the staging area", "无法修改暂存区"), &e, note);
                    }
                    None if announce => app.show_undo_toast(),
                    None => {}
                }
            },
        );
    }

    /// After a commit, what Ctrl+Z would put back into the index belongs to the commit before: those steps are dropped.
    pub fn drop_staging_undo(&mut self, id: ProjectId) {
        let stack = std::mem::take(&mut self.undo_stack);
        for item in stack {
            let index_only = item.parts.iter().any(|p| p.project == id && p.record.index.is_some() && p.record.entries.is_empty());
            if index_only {
                for part in &item.parts {
                    part.record.discard();
                }
            } else {
                self.undo_stack.push(item);
            }
        }
    }

    /// Turns the staging-area mode on or off (#35): every list reads its changes again, split or not.
    pub fn set_staging_area(&mut self, on: bool) {
        if self.settings.use_staging_area == on {
            return;
        }
        self.settings.use_staging_area = on;
        self.settings.save();
        for p in &mut self.projects {
            p.uses_staging_area = on;
            p.selected_change_ids.clear();
            p.refresh();
        }
        self.update_commit_ticks();
        self.show_toast(if on {
            l("Using the staging area: a tick stages, Commit takes what is staged", "使用暂存区：勾选即暂存，提交的是暂存区里的内容")
        } else {
            l("Not using the staging area: ticks pick what to commit", "不使用暂存区：勾选决定提交哪些内容")
        });
    }
}
