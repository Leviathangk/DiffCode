//! The few edits DiffCode makes itself: rolling changes back, moving new files to the Recycle Bin, and undoing either.

use std::collections::HashSet;
use std::path::PathBuf;

use super::change_tree::{self, ChangeRow};
use super::dialog::{DialogRequest, DialogStyle};
use super::project::{ProjectId, ProjectTab};
use super::{ids, App, UndoItem, UndoPart};
use crate::core::diff::Source;
use crate::core::git::{ChangeKind, FileChange};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::util::file_name;
use crate::core::working_tree::{self, Failure, HunkResult, Record};
use crate::icons::Icon;

pub const UNDO_LIMIT: usize = 20;

pub fn can_rollback(change: &FileChange) -> bool {
    change.kind != ChangeKind::Untracked && !change.is_submodule
}

pub fn can_delete(change: &FileChange) -> bool {
    matches!(change.kind, ChangeKind::Untracked | ChangeKind::Added)
}

/// What an operation did. `failure` is set when it stopped part of the way: the record covers the part that was done.
struct Outcome {
    record: Record,
    summary: String,
    failure: Option<Failure>,
}

/// An operation in one project, run away from the window.
type Work = Box<dyn FnOnce() -> working_tree::Result<Outcome> + Send>;

fn rollback_work(targets: Vec<FileChange>, root: PathBuf, staging: bool) -> Work {
    Box::new(move || {
        let (record, failure) = if staging {
            crate::core::staging::rollback_staging(&targets, &root)?
        } else {
            working_tree::rollback(&targets, &root)?
        };
        let summary = if targets.len() == 1 {
            let name = targets[0].name();
            lf!("Rolled back {name}", "已回滚 {name}")
        } else {
            let n = targets.len();
            lf!("Rolled back {n} files", "已回滚 {n} 个文件")
        };
        Ok(Outcome { record, summary, failure })
    })
}

fn delete_work(targets: Vec<FileChange>, root: PathBuf) -> Work {
    Box::new(move || {
        let (record, failed) = working_tree::trash(&targets, &root)?;
        if record.entries.is_empty() {
            if let Some(first) = failed.first() {
                let name = file_name(first);
                return Err(Failure::new(lf!("“{name}” could not be moved to the Recycle Bin.", "“{name}”无法移到回收站。")));
            }
        }
        let moved = record.entries.len();
        let mut summary = if moved == 1 {
            let name = file_name(&record.entries[0].path);
            lf!("Moved {name} to the Recycle Bin", "已把 {name} 移到回收站")
        } else {
            lf!("Moved {moved} files to the Recycle Bin", "已把 {moved} 个文件移到回收站")
        };
        if !failed.is_empty() {
            let n = failed.len();
            summary.push_str(&lf!(" · {n} could not be moved", " · {n} 个未能移动"));
        }
        Ok(Outcome { record, summary, failure: None })
    })
}

impl App {
    // MARK: What a command applies to

    /// The changes the list shows, i.e. with its filter applied.
    pub fn visible_changes(&self, id: ProjectId) -> Vec<FileChange> {
        let Some(p) = self.project(id) else { return Vec::new() };
        let needle = p.filter.text.trim().to_lowercase();
        if needle.is_empty() {
            return p.changes().to_vec();
        }
        p.changes().iter().filter(|c| c.path.to_lowercase().contains(&needle)).cloned().collect()
    }

    /// Every file selected in the Changes list; a selected folder or group stands for the files under it.
    pub fn selected_changes(&self, id: ProjectId) -> Vec<FileChange> {
        let Some(p) = self.project(id) else { return Vec::new() };
        let mut ids: HashSet<String> = p.selected_change_ids.clone();
        if let Some(primary) = &p.selected_change_id {
            ids.insert(primary.clone());
        }
        change_tree::files_for(&ids, &self.visible_changes(id))
    }

    /// Drags files of a project out of the window: those of `paths` (relative, with `/`) still on disk.
    pub fn drag_out(&mut self, id: ProjectId, paths: Vec<String>) {
        let Some(p) = self.project(id) else { return };
        let files: Vec<std::path::PathBuf> =
            paths.iter().map(|path| path.split('/').fold(p.url.clone(), |at, part| at.join(part))).filter(|f| f.exists()).collect();
        if !files.is_empty() {
            self.requests.push(super::PlatformRequest::DragFiles(files));
        }
    }

    /// Dragging Local Changes rows out: the whole selection when the row is part of it, else the row's files.
    pub fn drag_changes(&mut self, row_id: &str, id: ProjectId) {
        let paths = self.edit_targets(row_id, id).into_iter().filter(|c| c.kind != ChangeKind::Deleted).map(|c| c.path).collect();
        self.drag_out(id, paths);
    }

    /// What a row's context menu acts on: the whole selection when the row is part of it, otherwise just that row.
    pub fn edit_targets(&self, row_id: &str, id: ProjectId) -> Vec<FileChange> {
        let Some(p) = self.project(id) else { return Vec::new() };
        if p.selected_change_ids.len() > 1 && p.selected_change_ids.contains(row_id) {
            return self.selected_changes(id);
        }
        change_tree::files_for(&[row_id.to_string()].into_iter().collect(), &self.visible_changes(id))
    }

    /// The files a keyboard command should act on, going by where the keyboard is.
    fn context_changes(&self, id: ProjectId) -> Vec<FileChange> {
        if self.focus == Some(ids::canvas()) {
            return self.viewer_change(id).into_iter().collect();
        }
        let Some(p) = self.project(id) else { return Vec::new() };
        if self.focus == Some(ids::tree()) {
            let Some(path) = p.tree_selected_id.as_deref().and_then(|s| s.strip_prefix("f:")) else { return Vec::new() };
            return p.changes().iter().filter(|c| c.path == path).cloned().collect();
        }
        // While comparing with another commit, the list holds that comparison, not what rollback and delete act on.
        if p.tab == ProjectTab::Changes && p.comparison.is_none() {
            self.selected_changes(id)
        } else {
            Vec::new()
        }
    }

    /// Whether a keyboard command acts on the group's list: it is on screen and neither the diff nor the tree has the
    /// keyboard.
    fn group_list_has_focus(&self) -> bool {
        self.group_in_view().is_some() && self.focus != Some(ids::canvas()) && self.focus != Some(ids::tree())
    }

    // MARK: Commands

    /// Ctrl+Alt+Z, as in the IDE: in the diff it rolls back the change under the highlight, elsewhere the selected files.
    pub fn rollback_in_context(&mut self) {
        let Some(id) = self.selected else { return };
        if self.terminal_has_focus() {
            return;
        }
        if self.focus == Some(ids::canvas()) && self.viewer.can_revert_hunks() {
            if let Some(hunk) = self.viewer.focused_hunk() {
                self.rollback_hunk(hunk);
                return;
            }
        }
        if self.group_list_has_focus() {
            let parts = self.group_selected_files();
            self.rollback_in_group(parts);
            return;
        }
        let targets: Vec<FileChange> = self.context_changes(id).into_iter().filter(can_rollback).collect();
        if targets.is_empty() {
            self.show_toast(l("Select changed files to roll back", "先选中要回滚的变更文件"));
        } else {
            self.rollback(targets, id, true);
        }
    }

    /// Delete in the Changes list or the tree.
    pub fn delete_in_context(&mut self) {
        let Some(id) = self.selected else { return };
        if self.terminal_has_focus() {
            return;
        }
        if self.group_list_has_focus() {
            let parts = self.group_selected_files();
            self.delete_in_group(parts);
            return;
        }
        let selected = self.context_changes(id);
        let targets: Vec<FileChange> = selected.iter().filter(|c| can_delete(c)).cloned().collect();
        if targets.is_empty() {
            self.show_toast(if selected.is_empty() {
                l("Select new files to delete", "先选中要删除的新文件")
            } else {
                l("Only new files can be deleted here · Ctrl+Alt+Z rolls changes back", "这里只能删除新增的文件 · 修改请用 Ctrl+Alt+Z 回滚")
            });
        } else {
            self.delete(targets, id, true);
        }
    }

    pub fn rollback_current_hunk(&mut self) {
        match self.viewer.focused_hunk() {
            Some(hunk) if self.viewer.can_revert_hunks() => self.rollback_hunk(hunk),
            _ => self.show_toast(l("No change is highlighted in the diff", "diff 里没有选中的变更")),
        }
    }

    // MARK: Rollback

    pub fn rollback(&mut self, changes: Vec<FileChange>, id: ProjectId, confirm: bool) {
        if self.refuses_remote_edit(id) {
            return;
        }
        let targets: Vec<FileChange> = changes.into_iter().filter(can_rollback).collect();
        if targets.is_empty() {
            return;
        }
        let run = {
            let targets = targets.clone();
            move |app: &mut App| app.rollback_now(vec![(id, targets)])
        };
        if !confirm {
            run(self);
            return;
        }
        let mut message = if targets.len() == 1 {
            l("Its local changes will be discarded. Ctrl+Z brings them back.", "本地修改会被丢弃，可以用 Ctrl+Z 撤销。")
        } else {
            l("Their local changes will be discarded. Ctrl+Z brings them back.", "这些文件的本地修改会被丢弃，可以用 Ctrl+Z 撤销。")
        };
        if targets.iter().any(|c| c.kind == ChangeKind::Added) {
            message.push(' ');
            message.push_str(&l("Newly added files stay on disk, unversioned.", "新增的文件会保留在磁盘上，变为未跟踪。"));
        }
        if self.project(id).is_some_and(|p| p.staging()) {
            // #35: an unstaged change goes back to what is staged; a staged one, and all of its file, to HEAD.
            let staged = targets.iter().any(|c| c.is_staged());
            let unstaged = targets.iter().any(|c| !c.is_staged());
            message = match (staged, unstaged) {
                (true, true) => l(
                    "Staged files go back to the last commit, the others to what is staged. Ctrl+Z brings it all back.",
                    "已暂存的文件回到上次提交的样子，其余的回到暂存区里的样子。可以用 Ctrl+Z 撤销。",
                ),
                (true, false) => l(
                    "Staged and unstaged changes are discarded: back to the last commit. Ctrl+Z brings them back.",
                    "已暂存和未暂存的修改都会丢弃，回到上次提交的样子。可以用 Ctrl+Z 撤销。",
                ),
                _ => l("Unstaged changes are discarded; what is staged stays. Ctrl+Z brings them back.", "未暂存的修改会被丢弃，暂存区里的保留。可以用 Ctrl+Z 撤销。"),
            };
        }
        let title = if targets.len() == 1 {
            let name = targets[0].name();
            lf!("Roll back “{name}”?", "回滚“{name}”？")
        } else {
            let n = targets.len();
            lf!("Roll back {n} files?", "回滚 {n} 个文件？")
        };
        self.ask(
            DialogRequest::new(DialogStyle::Destructive, Icon::ArrowUndo, title, l("Roll Back", "回滚"))
                .message(message)
                .with_files(&targets, 8)
                .confirm(run),
        );
    }

    /// Rolls back files, of one project or of several (a group's list), without asking: one Ctrl+Z takes all of it
    /// back.
    pub fn rollback_now(&mut self, parts: Vec<(ProjectId, Vec<FileChange>)>) {
        if parts.iter().any(|(id, _)| self.refuses_remote_edit(*id)) {
            return;
        }
        // Typing not yet written goes to the file first, so the backup Ctrl+Z restores from has it.
        if self.is_applying_edit || !self.viewer.save_edits() {
            return;
        }
        let (total, repos): (usize, usize) = (parts.iter().map(|(_, f)| f.len()).sum(), parts.len());
        let mut work = Vec::new();
        for (id, targets) in parts {
            let targets: Vec<FileChange> = targets.into_iter().filter(can_rollback).collect();
            let Some((root, staging)) = self.project(id).map(|p| (p.url.clone(), p.staging())).filter(|_| !targets.is_empty()) else { continue };
            let leaving: Vec<FileChange> = targets.iter().filter(|c| c.kind != ChangeKind::Added).cloned().collect();
            self.move_selection(&leaving, id);
            work.push((id, rollback_work(targets, root, staging)));
        }
        let summary = lf!("Rolled back {total} files in {repos} repositories", "已回滚 {repos} 个仓库里的 {total} 个文件");
        self.perform(l("Rollback failed", "回滚失败"), summary, work);
    }

    /// Puts one change of the diff on screen back the way the left side has it. No question asked: Ctrl+Z undoes it.
    pub fn rollback_hunk(&mut self, index: usize) {
        let Some(id) = self.selected else { return };
        if self.refuses_remote_edit(id) {
            return;
        }
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let Some(request) = self.viewer.request.clone().filter(|r| r.root == url) else { return };
        if !self.viewer.can_revert_hunks() || self.is_applying_edit {
            return;
        }
        let Some(document) = self.viewer.document() else { return };
        let Some(hunk) = document.hunks().get(index).cloned() else { return };
        let name = file_name(&request.path).to_string();
        if self.viewer.can_edit() {
            // In the text being edited: an edit like any other, written at once, and Ctrl+Z in the diff takes it back.
            if !self.viewer.revert_hunk_in_editor(index) {
                return;
            }
            let at_head = matches!(&request.source, Source::Worktree { base } if base == "HEAD");
            if self.viewer.text_matches_base() && request.old_path.is_none() && at_head {
                // With the last change gone the file is HEAD's again; drop anything still staged for it, so it leaves
                // the list.
                let (root, path) = (request.root.clone(), request.path.clone());
                self.jobs.spawn(
                    move || {
                        let _ = working_tree::git_paths(&["checkout", "HEAD"], &[path], &root, &[]);
                    },
                    move |app: &mut App, ()| {
                        if let Some(p) = app.project_mut(id) {
                            p.refresh();
                        }
                    },
                );
            } else if let Some(p) = self.project_mut(id) {
                p.refresh();
            }
            self.focus_viewer();
            self.show_toast_action(lf!("Rolled back a change in {name}", "已回滚 {name} 里的一处变更"), l("Undo", "撤销"), |app| {
                app.viewer.undo_in_editor()
            });
            return;
        }
        let left = document.left.lines().to_vec();
        let right = document.right.lines().to_vec();
        self.is_applying_edit = true;
        self.jobs.spawn(
            move || working_tree::revert_hunk(&request, &hunk, &left, &right),
            move |app: &mut App, result| {
                app.is_applying_edit = false;
                match result {
                    Ok(HunkResult::Reverted(record)) => {
                        let summary = lf!("Rolled back a change in {name}", "已回滚 {name} 里的一处变更");
                        app.push_undo(UndoItem { parts: vec![UndoPart { record, project: id }], summary });
                        app.viewer.reload();
                        if let Some(p) = app.project_mut(id) {
                            p.refresh();
                        }
                        app.show_undo_toast();
                    }
                    Ok(HunkResult::Stale) => {
                        app.viewer.reload();
                        app.show_toast(l("The file changed on disk · reloaded, nothing rolled back", "文件已在磁盘上变化 · 已重新加载，未做回滚"));
                    }
                    Err(e) => app.show_failure(l("Rollback failed", "回滚失败"), &e, None),
                }
            },
        );
    }

    // MARK: Delete

    pub fn delete(&mut self, changes: Vec<FileChange>, id: ProjectId, confirm: bool) {
        if self.refuses_remote_edit(id) {
            return;
        }
        let targets: Vec<FileChange> = changes.into_iter().filter(can_delete).collect();
        if targets.is_empty() {
            return;
        }
        let run = {
            let targets = targets.clone();
            move |app: &mut App| app.delete_now(vec![(id, targets)])
        };
        if !confirm {
            run(self);
            return;
        }
        let title = if targets.len() == 1 {
            let name = targets[0].name();
            lf!("Move “{name}” to the Recycle Bin?", "把“{name}”移到回收站？")
        } else {
            let n = targets.len();
            lf!("Move {n} files to the Recycle Bin?", "把 {n} 个文件移到回收站？")
        };
        self.ask(
            DialogRequest::new(DialogStyle::Destructive, Icon::Delete, title, l("Move to Recycle Bin", "移到回收站"))
                .message(l(
                    "New files only. They can be taken out of the Recycle Bin, or brought back with Ctrl+Z.",
                    "只会移动新增的文件。可以从回收站里找回，也可以用 Ctrl+Z 撤销。",
                ))
                .with_files(&targets, 8)
                .confirm(run),
        );
    }

    /// Moves new files, of one project or of several (a group's list), to the Recycle Bin without asking: one Ctrl+Z
    /// brings all of them back.
    pub fn delete_now(&mut self, parts: Vec<(ProjectId, Vec<FileChange>)>) {
        if parts.iter().any(|(id, _)| self.refuses_remote_edit(*id)) {
            return;
        }
        if self.is_applying_edit || !self.viewer.save_edits() {
            return;
        }
        let (total, repos): (usize, usize) = (parts.iter().map(|(_, f)| f.len()).sum(), parts.len());
        let mut work = Vec::new();
        for (id, targets) in parts {
            let targets: Vec<FileChange> = targets.into_iter().filter(can_delete).collect();
            let Some(root) = self.project(id).map(|p| p.url.clone()).filter(|_| !targets.is_empty()) else { continue };
            self.move_selection(&targets, id);
            work.push((id, delete_work(targets, root)));
        }
        let summary = lf!("Moved {total} files in {repos} repositories to the Recycle Bin", "已把 {repos} 个仓库里的 {total} 个文件移到回收站");
        self.perform(l("Could not delete", "删除失败"), summary, work);
    }

    // MARK: Undo

    pub fn can_undo_edit(&self) -> bool {
        !self.undo_stack.is_empty() && !self.is_applying_edit
    }

    /// What Ctrl+Z would take back, for the menu.
    pub fn undo_edit_title(&self) -> Option<&str> {
        self.undo_stack.last().map(|i| i.summary.as_str())
    }

    pub fn undo_edit(&mut self) {
        if self.is_applying_edit || self.undo_stack.is_empty() {
            self.show_toast(l("Nothing to undo", "没有可撤销的操作"));
            return;
        }
        // The undo puts files back only if nothing changed them since; typing on screen counts once written.
        if !self.viewer.save_edits() {
            return;
        }
        let Some(item) = self.undo_stack.pop() else { return };
        self.is_applying_edit = true;
        let records: Vec<Record> = item.parts.iter().map(|p| p.record.clone()).collect();
        self.jobs.spawn(
            move || records.iter().map(working_tree::undo).collect::<Vec<_>>(),
            move |app: &mut App, results: Vec<(Vec<(String, Option<working_tree::Stamp>)>, usize)>| {
                let (mut restored_count, mut skipped) = (0, 0);
                for (part, (restored, missed)) in item.parts.iter().zip(results) {
                    // An earlier operation on the same file expects to find what it left behind; it is back, with a
                    // new timestamp.
                    let root = &part.record.root;
                    for (path, stamp) in &restored {
                        let holds = |o: &UndoPart| &o.record.root == root && o.record.entries.iter().any(|e| &e.path == path);
                        let found = app.undo_stack.iter().rposition(|other| other.parts.iter().any(holds));
                        if let Some(index) = found {
                            for o in app.undo_stack[index].parts.iter_mut().filter(|o| &o.record.root == root) {
                                for entry in o.record.entries.iter_mut().filter(|e| &e.path == path) {
                                    entry.after = *stamp;
                                }
                            }
                        }
                    }
                    restored_count += restored.len();
                    skipped += missed;
                    if let Some(p) = app.project_mut(part.project) {
                        p.invalidate_files();
                        p.refresh();
                    }
                }
                for part in &item.parts {
                    part.record.discard();
                }
                app.is_applying_edit = false;
                app.viewer.reload();
                let summary = &item.summary;
                if skipped == 0 {
                    app.show_toast(lf!("Undone · {summary}", "已撤销 · {summary}"));
                } else if restored_count == 0 {
                    app.show_toast(l("Not undone: the files have changed since", "未撤销：这些文件之后又被改过"));
                } else {
                    app.show_toast(lf!(
                        "Undone, except {skipped} files that have changed since",
                        "已撤销，但有 {skipped} 个文件之后又被改过，保持原样"
                    ));
                }
            },
        );
    }

    /// Ctrl+Z outside the editor: the last rollback or delete.
    pub fn undo_in_context(&mut self) {
        if self.terminal_has_focus() {
            return;
        }
        self.undo_edit();
    }

    pub(super) fn push_undo(&mut self, item: UndoItem) {
        self.undo_stack.push(item);
        while self.undo_stack.len() > UNDO_LIMIT {
            for part in self.undo_stack.remove(0).parts {
                part.record.discard();
            }
        }
    }

    pub(super) fn show_undo_toast(&mut self) {
        let Some(item) = self.undo_stack.last() else { return };
        let summary = item.summary.clone();
        self.show_toast_action(summary, l("Undo", "撤销"), |app| app.undo_edit());
    }

    // MARK: Plumbing

    /// Runs one operation at a time, in one project or one after another in several, then refreshes them and offers to
    /// undo all of it at once. `summary`: what the toast says when it did something in more than one.
    fn perform(&mut self, failure: String, summary: String, work: Vec<(ProjectId, Work)>) {
        if self.is_applying_edit || work.is_empty() {
            return;
        }
        self.is_applying_edit = true;
        self.jobs.spawn(
            move || work.into_iter().map(|(id, work)| (id, work())).collect::<Vec<_>>(),
            move |app: &mut App, results: Vec<(ProjectId, working_tree::Result<Outcome>)>| {
                app.is_applying_edit = false;
                let mut parts = Vec::new();
                let mut summaries = Vec::new();
                let mut error: Option<Failure> = None;
                for (id, result) in results {
                    match result {
                        Ok(outcome) => {
                            if let Some(p) = app.project_mut(id) {
                                p.invalidate_files();
                                p.refresh();
                            }
                            parts.push(UndoPart { record: outcome.record, project: id });
                            summaries.push(outcome.summary);
                            if let Some(e) = outcome.failure {
                                error.get_or_insert(e);
                            }
                        }
                        Err(e) => {
                            if let Some(p) = app.project_mut(id) {
                                p.refresh();
                            }
                            error.get_or_insert(e);
                        }
                    }
                }
                let done = !parts.is_empty();
                if done {
                    let summary = if parts.len() == 1 { summaries.remove(0) } else { summary };
                    app.push_undo(UndoItem { parts, summary });
                }
                match error {
                    Some(e) => {
                        let note = done.then(|| l("Part of it was done. Ctrl+Z takes that part back.", "有一部分已经完成，按 Ctrl+Z 可以撤销这一部分。"));
                        app.show_failure(failure, &e, note);
                    }
                    None => app.show_undo_toast(),
                }
            },
        );
    }

    /// Before files leave the list, move its highlight to the nearest file that stays.
    fn move_selection(&mut self, leaving: &[FileChange], id: ProjectId) {
        let gone: HashSet<String> = leaving.iter().map(ChangeRow::change_id).collect();
        if gone.is_empty() {
            return;
        }
        let flat = self.settings.flat_list;
        let Some(p) = self.project(id) else { return };
        let ordered: Vec<String> =
            change_tree::ordered_files(p.changes(), flat, &p.filter.text, true).iter().map(ChangeRow::change_id).collect();
        let next = (|| {
            let current = p.selected_change_id.as_ref()?;
            if !(gone.contains(current) || !current.starts_with("f:")) {
                return None;
            }
            let last = ordered.iter().rposition(|i| gone.contains(i))?;
            let next = ordered[last + 1..].iter().find(|i| !gone.contains(*i)).or_else(|| ordered[..last].iter().rev().find(|i| !gone.contains(*i)));
            if p.browsed_path.is_some() {
                return None;
            }
            next.cloned()
        })();
        let (selected, tab) = (self.selected, p.tab);
        let p = self.project_mut(id).expect("project");
        if let Some(next) = next {
            p.selected_change_id = Some(next);
            p.selected_change_ids = p.selected_change_id.iter().cloned().collect();
            if selected == Some(id) && tab == ProjectTab::Changes {
                self.change_selection_changed(id);
            }
        } else {
            p.selected_change_ids = p.selected_change_id.iter().cloned().collect();
        }
    }
}

// MARK: Ignoring files git does not track

/// Where "Add to …" writes: the repository's `.gitignore`, shared with everyone who clones it, or `.git/info/exclude`,
/// this clone only and never committed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreFile {
    Gitignore,
    Exclude,
}

impl IgnoreFile {
    pub fn name(self) -> &'static str {
        match self {
            IgnoreFile::Gitignore => ".gitignore",
            IgnoreFile::Exclude => ".git/info/exclude",
        }
    }
}

impl App {
    /// Adds files and folders git does not track (`(path, is_directory)`) to the repository's `.gitignore` or to
    /// `.git/info/exclude`, each as a line that leaves out exactly it; Ctrl+Z or the toast's Undo gives the file back
    /// as it was.
    pub fn add_to_ignore(&mut self, items: Vec<(String, bool)>, file: IgnoreFile, id: ProjectId) {
        if self.refuses_remote_edit(id) {
            return;
        }
        let patterns: Vec<String> = items.iter().map(|(path, dir)| crate::core::gitignore::pattern(path, *dir)).collect();
        let Some(root) = self.project(id).map(|p| p.url.clone()) else { return };
        if patterns.is_empty() || self.is_applying_edit || !self.viewer.save_edits() {
            return;
        }
        let name = file.name();
        let summary = if patterns.len() == 1 {
            let p = &patterns[0];
            lf!("Added {p} to {name}", "已把 {p} 添加到 {name}")
        } else {
            let n = patterns.len();
            lf!("Added {n} paths to {name}", "已把 {n} 个路径添加到 {name}")
        };
        self.is_applying_edit = true;
        self.jobs.spawn(
            move || {
                let target = match file {
                    IgnoreFile::Gitignore => root.join(".gitignore"),
                    IgnoreFile::Exclude => crate::core::gitignore::exclude_file(&root)?,
                };
                crate::core::gitignore::add_patterns(&patterns, &target)
            },
            move |app: &mut App, result: Result<Option<Record>, Failure>| {
                app.is_applying_edit = false;
                match result {
                    Ok(Some(record)) => {
                        app.push_undo(UndoItem { parts: vec![UndoPart { record, project: id }], summary });
                        if let Some(p) = app.project_mut(id) {
                            p.invalidate_files();
                            p.refresh();
                        }
                        app.viewer.reload();
                        app.show_undo_toast();
                    }
                    Ok(None) => app.show_toast(lf!("Already in {name}", "已经在 {name} 里了")),
                    Err(e) => app.show_failure(lf!("Could not add to {name}", "无法添加到 {name}"), &e, None),
                }
            },
        );
    }

    /// Changing files on another computer comes later (#13): says so, and true when project `id` is such a repository.
    pub fn refuses_remote_edit(&mut self, id: ProjectId) -> bool {
        if !self.is_remote(id) {
            return false;
        }
        self.show_toast(l("Not available for repositories over SSH yet", "通过 SSH 添加的仓库暂时还不支持这个操作"));
        true
    }

    /// The menu items that add `items` to `.gitignore` or to `.git/info/exclude`; nothing when there are none, or the
    /// repository is on another computer (#13).
    pub fn ignore_menu_items(&self, items: Vec<(String, bool)>, id: ProjectId) -> Vec<super::MenuItem> {
        if items.is_empty() || self.is_remote(id) {
            return Vec::new();
        }
        let n = items.len();
        let what = if n == 1 { String::new() } else { lf!(" ({n})", "（{n} 项）") };
        let again = items.clone();
        vec![
            super::MenuItem::new(l("Add to .gitignore", "添加到 .gitignore") + &what, move |app| app.add_to_ignore(items, IgnoreFile::Gitignore, id)),
            super::MenuItem::new(l("Add to .git/info/exclude (This Clone Only)", "添加到 .git/info/exclude（仅本机）") + &what, move |app| {
                app.add_to_ignore(again, IgnoreFile::Exclude, id)
            }),
        ]
    }

    /// What a right-click in the Changes list would ignore: untracked files, and folders under Unversioned Files — the
    /// selection if the row is in it, else the row. A file inside a folder that is ignored too is left to the folder.
    pub fn ignore_targets(&self, row_id: &str, id: ProjectId) -> Vec<(String, bool)> {
        let Some(p) = self.project(id) else { return Vec::new() };
        let ids: Vec<&str> = if p.selected_change_ids.len() > 1 && p.selected_change_ids.contains(row_id) {
            p.selected_change_ids.iter().map(String::as_str).collect()
        } else {
            vec![row_id]
        };
        let untracked: HashSet<String> = p.changes().iter().filter(|c| c.kind == ChangeKind::Untracked).map(ChangeRow::change_id).collect();
        let mut folders: Vec<String> = Vec::new();
        let mut files: Vec<String> = Vec::new();
        for row in ids {
            if untracked.contains(row) {
                files.push(ChangeRow::path_of(row).to_string());
            } else if let Some(folder) = row.strip_prefix("d:unversioned:") {
                folders.push(folder.to_string());
            }
        }
        let inside = |path: &str, folder: &str| path.len() > folder.len() + 1 && path.starts_with(folder) && path.as_bytes()[folder.len()] == b'/';
        let kept: Vec<String> = folders.iter().filter(|f| !folders.iter().any(|o| inside(f, o))).cloned().collect();
        files.retain(|file| !kept.iter().any(|f| inside(file, f)));
        let (mut kept, mut files) = (kept, files);
        kept.sort();
        files.sort();
        kept.into_iter().map(|f| (f, true)).chain(files.into_iter().map(|f| (f, false))).collect()
    }
}
