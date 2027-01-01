//! A file's history and its lines' history (in the Log), Annotate, and comparing the working tree with another
//! commit or branch (in the Changes tab).

use std::collections::HashSet;

use super::change_tree::{self, ChangeRow};
use super::patch_actions::PatchSource;
use super::project::{CompareCounts, Comparison, ComparisonEnd, HistoryFilter, LogRange, ProjectId, ProjectTab};
use super::search::Compared;
use super::files_apart::FileList;
use super::{copy_path_items, App, MenuItem, PlatformRequest, Popup};
use crate::core::annotations::AnnotationEntry;
use crate::core::diff::{join_repo_path, DiffRequest, Side, Source};
use crate::core::git::{ChangeKind, Commit, FileChange, EMPTY_TREE, INDEX_REV};
use crate::core::history::{self, GitRef};
use crate::core::lang::l;
use crate::core::lf;

/// Lines on one side of a document, 0-based and inclusive.
pub type Lines = (Side, (usize, usize));

impl App {
    // MARK: History

    /// Lists in the Log the commits that changed a file, or some of its lines, and shows the file's diff in the first.
    /// `hash`: a commit to pick instead of the newest (one clicked in the Annotate column).
    pub fn show_history(&mut self, filter: HistoryFilter, id: ProjectId, hash: Option<String>) {
        self.selected_group = None;
        if self.selected != Some(id) {
            self.selected = Some(id);
            self.persist_projects();
        }
        let Some(p) = self.project_mut(id) else { return };
        p.history = Some(filter.clone());
        p.history_paths.clear();
        p.log_range = None;
        p.log_query.set_text("");
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.show_tab(ProjectTab::Log);
        p.commits.clear();
        p.pick_commit(hash.clone());
        p.selected_commit_file_id = None;
        self.list_visible = true;
        // A commit asked for by name may be far down a long history: load enough of it in one go.
        let at_least = if hash.is_none() { 0 } else { 2000 };
        let completion = Box::new(move |app: &mut App| {
            let Some(p) = app.project(id) else { return };
            if p.history.as_ref() != Some(&filter) {
                return;
            }
            let Some(hash) = hash.filter(|h| !p.commits.iter().any(|c| &c.hash == h)) else {
                app.commit_selection_changed(id);
                return;
            };
            // Not in the file's history as listed (a commit on another branch, say): shown at the top anyway.
            let url = p.url.clone();
            app.jobs.spawn(
                {
                    let hash = hash.clone();
                    move || history::commit(&hash, &url)
                },
                move |app: &mut App, commit: Option<Commit>| {
                    let Some(p) = app.project_mut(id) else { return };
                    if p.history.as_ref() != Some(&filter) {
                        return;
                    }
                    if let Some(commit) = commit {
                        p.commits.insert(0, commit);
                        p.pick_commit(Some(hash));
                    }
                    app.commit_selection_changed(id);
                },
            );
        });
        self.project_mut(id).expect("project").load_log(true, at_least, Some(completion));
        self.sync_viewer();
        self.focus_list();
    }

    /// Back from a file's history to the branch the Log listed before.
    pub fn end_history(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(p) = self.project_mut(id) else { return };
        if p.history.is_none() {
            return;
        }
        p.history = None;
        p.history_paths.clear();
        p.commits.clear();
        p.load_log(true, 0, Some(Box::new(move |app: &mut App| app.commit_selection_changed(id))));
    }

    /// The history of the file on screen.
    pub fn show_history_for_current_file(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(request) = self.viewer_request_in(id) else { return };
        match self.history_filter(&request, None, id) {
            Some(filter) => self.show_history(filter, id, None),
            None => self.show_toast(l("Not committed yet · no history", "这个文件还没有提交过 · 没有历史")),
        }
    }

    /// The history of the selected lines of the file on screen, or of the line with the caret.
    pub fn show_history_for_selection(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(request) = self.viewer_request_in(id) else { return };
        let Some((side, range)) = self.viewer.canvas.selected_lines() else {
            self.show_history_for_current_file();
            return;
        };
        let selected: Lines = (side, (range.start, range.end.saturating_sub(1).max(range.start)));
        let not_committed = l("These lines are not committed yet · no history", "这些行还没有提交过 · 没有历史");
        if counts_in_head(&request, selected.0) {
            // The screen does not show these lines next to HEAD's, so git matches them up from the file on disk.
            if self.is_new_since_head(&request.path, id) {
                self.show_toast(not_committed);
                return;
            }
            if !self.viewer.save_edits() {
                return;
            }
            let p = self.project(id).expect("project");
            let head_path = p.changes().iter().find(|c| c.path == request.path).and_then(|c| c.old_path.clone()).unwrap_or(request.path.clone());
            let url = p.url.clone();
            let path = request.path.clone();
            let hp = head_path.clone();
            self.jobs.spawn(
                move || history::head_lines(&path, &hp, selected.1, &url),
                move |app: &mut App, lines: Option<(usize, usize)>| match lines {
                    Some((a, b)) => app.show_history(HistoryFilter { path: head_path, lines: Some((a + 1, b + 1)), rev: "HEAD".into(), folder: false }, id, None),
                    None => app.show_toast(not_committed),
                },
            );
            return;
        }
        match self.history_filter(&request, Some(selected), id) {
            Some(filter) => self.show_history(filter, id, None),
            None => self.show_toast(not_committed),
        }
    }

    /// The viewer's request, when it shows a file of the project `id`.
    fn viewer_request_in(&self, id: ProjectId) -> Option<DiffRequest> {
        let url = &self.project(id)?.url;
        let request = self.viewer.request.clone().filter(|r| &r.root == url)?;
        // In three panes (#178) the result is beside HEAD's version, whichever one two panes would show.
        let source = if self.viewer.three_way().is_some() { Source::Worktree { base: "HEAD".into() } } else { request.source };
        Some(DiffRequest { source, ..request })
    }

    /// A file HEAD does not have.
    pub fn is_new_since_head(&self, path: &str, id: ProjectId) -> bool {
        self.project(id)
            .and_then(|p| p.changes().iter().find(|c| c.path == path))
            .is_some_and(|c| matches!(c.kind, ChangeKind::Untracked | ChangeKind::Added))
    }

    /// Whether the selected lines may have a history, without asking git.
    pub fn selection_may_have_history(&self, request: &DiffRequest, lines: Lines, id: ProjectId) -> bool {
        if counts_in_head(request, lines.0) {
            !self.is_new_since_head(&request.path, id)
        } else {
            self.history_filter(request, Some(lines), id).is_some()
        }
    }

    /// The history of a folder in the project: the commits that changed anything under it.
    pub fn show_folder_history(&mut self, path: &str, id: ProjectId) {
        self.show_history(HistoryFilter { path: path.to_string(), lines: None, rev: "HEAD".into(), folder: true }, id, None);
    }

    /// The history of a file in the project, by its path in the working tree.
    pub fn show_history_of_path(&mut self, path: &str, id: ProjectId) {
        if self.is_new_since_head(path, id) {
            self.show_toast(l("Not committed yet · no history", "这个文件还没有提交过 · 没有历史"));
            return;
        }
        let Some(p) = self.project(id) else { return };
        let head_path = p.changes().iter().find(|c| c.path == path).and_then(|c| c.old_path.clone()).unwrap_or(path.to_string());
        self.show_history(HistoryFilter { path: head_path, lines: None, rev: "HEAD".into(), folder: false }, id, None);
    }

    /// What to list for the history of the file a document shows, or of some of its lines (0-based, on one side).
    /// None when there is nothing committed to list, and for lines that `counts_in_head`, which need git to match up.
    pub fn history_filter(&self, request: &DiffRequest, lines: Option<Lines>, id: ProjectId) -> Option<HistoryFilter> {
        let p = self.project(id)?;
        let one_based = |(a, b): (usize, usize)| Some((a + 1, b + 1));
        match &request.source {
            Source::File | Source::Worktree { .. } => {
                let listed = p.changes().iter().any(|c| c.path == request.path);
                if self.is_new_since_head(&request.path, id) || (request.kind == Some(ChangeKind::Untracked) && !listed) {
                    return None;
                }
                let head_path = p.changes().iter().find(|c| c.path == request.path).and_then(|c| c.old_path.clone()).unwrap_or(request.path.clone());
                let Some((side, range)) = lines else {
                    // The whole file: its history up to HEAD, under the name HEAD knows it by.
                    return Some(HistoryFilter { path: head_path, lines: None, rev: "HEAD".into(), folder: false });
                };
                let Source::Worktree { base } = &request.source else { return None };
                // The index's lines (#35), and those of a conflict's versions in it, are in no commit to start a history from.
                if base == EMPTY_TREE || base.starts_with(':') {
                    return None;
                }
                if side == Side::Left {
                    // Lines of the version compared with, where their history starts.
                    return Some(HistoryFilter {
                        path: request.old_path.clone().unwrap_or(request.path.clone()),
                        lines: one_based(range),
                        rev: base.clone(),
                        folder: false,
                    });
                }
                if !request.is_against_head() {
                    return None;
                }
                let doc = self.viewer.document()?;
                let mapped = history::old_lines_for_new(range, doc.hunks(), doc.left.len())?;
                Some(HistoryFilter { path: head_path, lines: one_based(mapped), rev: "HEAD".into(), folder: false })
            }
            Source::Staged { base } => {
                if request.kind == Some(ChangeKind::Added) {
                    return None;
                }
                let path = request.old_path.clone().unwrap_or(request.path.clone());
                let Some((side, range)) = lines else {
                    return Some(HistoryFilter { path, lines: None, rev: "HEAD".into(), folder: false });
                };
                if side != Side::Left || base == EMPTY_TREE {
                    return None;
                }
                Some(HistoryFilter { path, lines: one_based(range), rev: base.clone(), folder: false })
            }
            Source::Commit { hash, parent } => {
                let Some((side, range)) = lines else {
                    if request.kind == Some(ChangeKind::Deleted) {
                        return parent.as_ref().map(|parent| HistoryFilter {
                            path: request.old_path.clone().unwrap_or(request.path.clone()),
                            lines: None,
                            rev: parent.clone(),
                            folder: false,
                        });
                    }
                    // From HEAD while the file is still there under that name, which shows what came after too.
                    // Not looked for on another computer (#13): from the commit, which is right either way.
                    let exists = !crate::core::ssh::is_remote(&p.url) && join_repo_path(&p.url, &request.path).exists();
                    return Some(HistoryFilter { path: request.path.clone(), lines: None, rev: if exists { "HEAD".into() } else { hash.clone() }, folder: false });
                };
                if side == Side::Left {
                    let parent = parent.as_ref()?;
                    return Some(HistoryFilter {
                        path: request.old_path.clone().unwrap_or(request.path.clone()),
                        lines: one_based(range),
                        rev: parent.clone(),
                        folder: false,
                    });
                }
                Some(HistoryFilter { path: request.path.clone(), lines: one_based(range), rev: hash.clone(), folder: false })
            }
            Source::Folders { .. } | Source::Turn(_) => None,
            Source::Revision { hash } => {
                // The file as a commit has it (#119): like the right side of that commit's diff.
                let Some((_, range)) = lines else {
                    let exists = !crate::core::ssh::is_remote(&p.url) && join_repo_path(&p.url, &request.path).exists();
                    return Some(HistoryFilter { path: request.path.clone(), lines: None, rev: if exists { "HEAD".into() } else { hash.clone() }, folder: false });
                };
                Some(HistoryFilter { path: request.path.clone(), lines: one_based(range), rev: hash.clone(), folder: false })
            }
        }
    }

    /// A line's commit was clicked in the Annotate column: the file's history, with that commit picked.
    pub fn open_annotation(&mut self, entry: AnnotationEntry) {
        let Some(id) = self.selected else { return };
        let Some(request) = self.viewer_request_in(id) else { return };
        let filter = self.history_filter(&request, None, id).unwrap_or(HistoryFilter { path: request.path.clone(), lines: None, rev: "HEAD".into(), folder: false });
        self.show_history(filter, id, Some(entry.hash.clone()));
    }

    // MARK: Comparison

    /// The Changes tab lists everything that differs between `target` and the working tree, committed or not.
    /// `target`: a full ref name or a commit hash. `fork_point`: compare with where HEAD and `target` forked (for a
    /// branch), rather than with `target` itself.
    pub fn compare_in(&mut self, target: String, title: String, fork_point: bool, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let t = target.clone();
        self.jobs.spawn(
            move || if fork_point { history::merge_base("HEAD", &t, &url) } else { history::resolve_commit(&t, &url) },
            move |app: &mut App, base: Option<String>| {
                let Some(base) = base else {
                    app.show_toast(if fork_point {
                        lf!("{title} and HEAD have no commit in common", "{title} 和 HEAD 没有共同的提交")
                    } else {
                        lf!("No commit named “{title}”", "找不到“{title}”这个提交")
                    });
                    return;
                };
                app.start_comparison(Comparison { target, title, fork_point, base, other: None, stash: None }, id);
            },
        );
    }

    /// The Changes tab lists what differs between two commits, the older one on the left (as the IDE's Compare
    /// Versions).
    pub fn compare_commits(&mut self, older: Commit, newer: Commit, id: ProjectId) {
        let comparison = Comparison {
            target: older.hash.clone(),
            title: older.short_hash(),
            fork_point: false,
            base: older.hash.clone(),
            other: Some(ComparisonEnd { target: newer.hash.clone(), title: newer.short_hash(), hash: newer.hash.clone() }),
            stash: None,
        };
        self.start_comparison(comparison, id);
    }

    /// The Changes tab lists what differs between two branches or tags, whichever is checked out: `first` on the left,
    /// `second` on the right. `fork_point`: what `second` changed since it forked from `first`.
    pub fn compare_refs(&mut self, first: GitRef, second: GitRef, fork_point: bool, id: ProjectId) {
        self.compare_two(first.into(), second.into(), fork_point, false, id);
    }

    /// Compares `compared`, or the working tree where there is none, with what was picked for it, on the left. A branch is
    /// compared from where the two forked: what this side changed, not what the other did since.
    pub fn compare_with(&mut self, compared: Option<Compared>, picked: Compared) {
        let Some(id) = self.selected else { return };
        match compared {
            Some(compared) => {
                let fork_point = compared.is_branch && picked.is_branch;
                self.compare_two(picked, compared, fork_point, true, id);
            }
            None => self.compare_in(picked.name, picked.title, picked.is_branch, id),
        }
    }

    /// `older_first`: the other way round where `second`, all of it in `first`, has nothing of its own to show.
    fn compare_two(&mut self, first: Compared, second: Compared, fork_point: bool, older_first: bool, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let (a, b) = (first.name.clone(), second.name.clone());
        self.jobs.spawn(
            move || (history::merge_base(&a, &b, &url), history::resolve_commit(&a, &url), history::resolve_commit(&b, &url)),
            move |app: &mut App, (base, left, right): (Option<String>, Option<String>, Option<String>)| {
                let (left, right) = match (left, right) {
                    (Some(left), Some(right)) => (left, right),
                    (left, _) => {
                        let missing = if left.is_none() { first.title } else { second.title };
                        return app.show_toast(lf!("No commit named “{missing}”", "找不到“{missing}”这个提交"));
                    }
                };
                let turned = older_first && base.as_ref() == Some(&right) && left != right;
                let ((from, start), (to, hash)) = if turned { ((second, right), (first, left)) } else { ((first, left), (second, right)) };
                let (a, b) = (from.title, to.title);
                let Some(base) = (if fork_point { base } else { Some(start) }) else {
                    return app.show_toast(lf!("{a} and {b} have no commit in common", "{a} 和 {b} 没有共同的提交"));
                };
                let other = Some(ComparisonEnd { target: to.name, title: b, hash });
                app.start_comparison(Comparison { target: from.name, title: a, fork_point, base, other, stash: None }, id);
            },
        );
    }

    /// The other way round: what was on the left on the right. The file on screen stays on it.
    pub fn swap_comparison(&mut self, id: ProjectId) {
        let Some(swapped) = self.project(id).and_then(|p| p.comparison.as_ref()).and_then(Comparison::swapped) else { return };
        // The Log's commits of one side go by which side that is.
        self.end_comparison_commits(id);
        let Some(p) = self.project_mut(id) else { return };
        p.comparison = Some(swapped);
        p.compare_counts = p.compare_counts.map(|c| CompareCounts { newer: c.older, older: c.newer });
        p.clear_compared();
        p.compare_error = None;
        p.load_comparison();
    }

    /// Shows `comparison` in the project's Changes tab, from the top.
    pub fn start_comparison(&mut self, comparison: Comparison, id: ProjectId) {
        if matches!(self.popup, Some(Popup::GitGraph) | Some(Popup::QuickOpen)) {
            self.dismiss_popup(false);
        }
        if self.selected != Some(id) {
            self.select(id);
        }
        self.end_comparison_commits(id);
        let Some(p) = self.project_mut(id) else { return };
        p.comparison = Some(comparison);
        p.set_compared_author(None);
        p.compare_counts = None;
        p.clear_compared();
        p.compare_selected_id = None;
        p.compare_collapsed = change_tree::apart_headers();
        p.compare_error = None;
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.show_tab(ProjectTab::Changes);
        self.list_visible = true;
        self.project_mut(id).expect("project").load_comparison();
        self.focus_list();
    }

    /// The two commits picked together in a list, older first (lists run newest first), or None unless exactly two
    /// are.
    pub fn picked_pair(ids: &HashSet<String>, list: &[Commit]) -> Option<(Commit, Commit)> {
        if ids.len() != 2 {
            return None;
        }
        let picked: Vec<&Commit> = list.iter().filter(|c| ids.contains(&c.hash)).collect();
        if picked.len() != 2 {
            return None;
        }
        Some((picked[1].clone(), picked[0].clone()))
    }

    pub fn end_comparison(&mut self) {
        if let Some(id) = self.selected {
            self.end_comparison_in(id);
        }
    }

    /// Back to the local changes.
    pub fn end_comparison_in(&mut self, id: ProjectId) {
        if self.project(id).is_none_or(|p| p.comparison.is_none()) {
            return;
        }
        self.end_comparison_commits(id);
        let Some(p) = self.project_mut(id) else { return };
        p.comparison = None;
        p.set_compared_author(None);
        p.compare_counts = None;
        p.clear_compared();
        p.compare_selected_id = None;
        p.compare_error = None;
        p.load_comparison();
        self.sync_viewer();
    }

    /// The Log lists the commits only one side of the comparison has (#37): the newer side's (what HEAD is ahead by),
    /// or the side compared with (what HEAD is behind by). Its commits open as any in the Log do.
    pub fn show_comparison_commits(&mut self, newer_side: bool, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(c) = p.comparison.clone().filter(|c| c.stash.is_none()) else { return };
        let (newer, newer_title) = match &c.other {
            Some(o) => (o.hash.clone(), o.title.clone()),
            None => ("HEAD".to_string(), p.status.branch.clone().unwrap_or_else(|| "HEAD".into())),
        };
        let (older, older_title) = (c.target.clone(), c.title.clone());
        let range = if newer_side {
            LogRange { include: newer, exclude: older, include_title: newer_title, exclude_title: older_title, newer_side: true, heading: None, push: None }
        } else {
            LogRange { include: older, exclude: newer, include_title: older_title, exclude_title: newer_title, newer_side: false, heading: None, push: None }
        };
        self.selected_group = None;
        if self.selected != Some(id) {
            self.select(id);
        }
        let Some(p) = self.project_mut(id) else { return };
        p.history = None;
        p.history_paths.clear();
        p.log_range = Some(range);
        p.log_refs.clear();
        p.log_all_branches = false;
        p.log_query.set_text("");
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.show_tab(ProjectTab::Log);
        p.commits.clear();
        p.pick_commit(None);
        p.selected_commit_file_id = None;
        p.load_log(true, 0, Some(Box::new(move |app: &mut App| app.commit_selection_changed(id))));
        self.list_visible = true;
        self.sync_viewer();
        self.focus_list();
    }

    /// Back to HEAD's history from a comparison's commits.
    pub fn end_comparison_commits(&mut self, id: ProjectId) {
        let Some(p) = self.project_mut(id) else { return };
        if p.log_range.take().is_none() {
            return;
        }
        p.commits.clear();
        p.pick_commit(None);
        p.load_log(
            true,
            0,
            Some(Box::new(move |app: &mut App| {
                if app.project(id).is_some_and(|p| p.tab == ProjectTab::Log) {
                    app.commit_selection_changed(id);
                }
            })),
        );
    }

    pub fn compare_selection_changed(&mut self, id: ProjectId) {
        if self.selected != Some(id) {
            return;
        }
        let Some(p) = self.project(id) else { return };
        if p.tab != ProjectTab::Changes {
            return;
        }
        let Some(comparison) = p.comparison.clone() else { return };
        let Some(sel) = p.compare_selected_id.clone() else { return };
        let Some(change) = p.compare_changes.iter().find(|c| ChangeRow::change_id(c) == sel).cloned() else { return };
        let p = self.project_mut(id).expect("project");
        p.revision_view = None;
        // A pick: the viewer follows the list again, in the preview tab (#120).
        p.follows_list = true;
        let p = self.project(id).expect("project");
        if p.browsed_path.as_deref() != Some(change.path.as_str()) {
            self.project_mut(id).expect("project").browsed_path = None;
        }
        self.show_compared(&change, &comparison, id);
        self.note_recent(id, &change.path);
        self.follow(&change.path, id);
    }

    fn show_compared(&mut self, change: &FileChange, comparison: &Comparison, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let request = p.request_compared(change, comparison, self.settings.ignore_whitespace);
        if self.kept_tab_takes(&request, id, None) {
            return;
        }
        if Some(&request) == self.viewer.request.as_ref() {
            self.viewer.reload_if_stale(Some(comparison.base.clone()));
        } else {
            let same = self.viewer.request.as_ref().is_some_and(|r| r.path == request.path && r.root == request.root);
            self.viewer.open(request, None, same);
        }
        self.note_preview(id);
    }

    /// The comparison list's part of `sync_viewer`.
    pub(super) fn sync_comparison(&mut self, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(comparison) = p.comparison.clone() else { return };
        if let Some(sel) = p.compare_selected_id.clone() {
            if !sel.starts_with("f:") {
                return; // a folder or group row; leave the viewer alone
            }
            if let Some(change) = p.compare_changes.iter().find(|c| ChangeRow::change_id(c) == sel).cloned() {
                self.show_compared(&change, &comparison, id);
                return;
            }
            if self.viewer.is_editing(&p.url, &sel[2..]) {
                self.viewer.reload_if_stale(Some(comparison.base.clone()));
                return;
            }
        }
        let ordered = p.in_order(FileList::Compared, self.settings.flat_list);
        if let Some(first) = ordered.first().cloned() {
            self.project_mut(id).expect("project").compare_selected_id = Some(ChangeRow::change_id(&first));
            self.show_compared(&first, &comparison, id);
        } else if !p.is_loading_compare {
            self.project_mut(id).expect("project").compare_selected_id = None;
            self.clear_followed(id);
        }
    }

    // MARK: Menus

    /// A commit's right-click menu in the Log.
    pub fn log_commit_menu(&mut self, commit: &Commit, id: ProjectId) -> Vec<MenuItem> {
        let Some(p) = self.project(id) else { return Vec::new() };
        let mut items = Vec::new();
        if p.selected_commit_ids.contains(&commit.hash) {
            if let Some((older, newer)) = App::picked_pair(&p.selected_commit_ids, &p.commits) {
                let (a, b) = (older.short_hash(), newer.short_hash());
                items.push(MenuItem::new(lf!("Compare {a} with {b}", "比较 {a} 与 {b}"), move |app| app.compare_commits(older, newer, id)));
                items.push(MenuItem::separator());
            }
        }
        let (hash, short) = (commit.hash.clone(), commit.short_hash());
        {
            let (hash, short) = (hash.clone(), short.clone());
            items.push(MenuItem::new(l("Compare with Working Tree", "与工作区比较"), move |app| app.compare_in(hash, short, false, id)));
        }
        {
            let compared = commit.into();
            items.push(MenuItem::new(l("Compare with Branch…", "与分支比较…"), move |app| app.show_compare_picker(Some(compared))));
        }
        items.push(MenuItem::separator());
        {
            let (hash, short) = (hash.clone(), short.clone());
            items.push(MenuItem::new(l("New Branch Here…", "在此新建分支…"), move |app| app.new_branch_from(Some(hash), Some(short), None, id)));
        }
        {
            let c = commit.clone();
            items.push(MenuItem::new(l("New Tag Here…", "在此新建标签…"), move |app| app.new_tag(c, id)));
        }
        items.extend(App::tag_items(commit, p.remote_names.clone(), id));
        {
            let (hash, short) = (hash.clone(), short.clone());
            items.push(MenuItem::new(l("Checkout Revision…", "检出此版本…"), move |app| app.checkout_revision(hash, short, id)));
        }
        items.push(MenuItem::separator());
        let picked = self.menu_commits(commit, &p.selected_commit_ids, &p.commits);
        let list = p.commits.clone();
        self.add_history_edit_items(&mut items, commit, picked.clone(), &list, id);
        items.push(MenuItem::separator());
        items.extend(self.patch_items(PatchSource::Commits(picked), id));
        {
            let (hash, short) = (hash.clone(), short.clone());
            items.push(MenuItem::new(l("Export Archive…", "导出压缩包…"), move |app| app.export_archive(hash, short, id)));
        }
        items.extend(self.review_item(&hash, &short, id));
        items.push(MenuItem::separator());
        let subject = commit.subject.clone();
        items.push(MenuItem::new(l("Copy Hash", "复制哈希"), move |app| app.copy_text(hash)));
        items.push(MenuItem::new(l("Copy Message", "复制提交信息"), move |app| app.copy_text(subject)));
        items
    }

    /// A file's right-click menu in a commit's file list.
    pub fn commit_file_menu(&mut self, change: &FileChange, commit: &Commit, id: ProjectId) -> Vec<MenuItem> {
        let Some(p) = self.project(id) else { return Vec::new() };
        let request = p.request_in_commit(change, commit, self.settings.ignore_whitespace);
        let filter = self.history_filter(&request, None, id);
        let enabled = filter.is_some();
        let copy = copy_path_items(vec![change.path.clone()], p.url.clone());
        let mut items = vec![
            MenuItem::new(l("Show History", "查看历史"), move |app| {
                if let Some(filter) = filter {
                    app.show_history(filter, id, None);
                }
            })
            .disabled(!enabled),
        ];
        self.add_codex_item(&mut items, &change.path, id);
        items.extend(self.mark_items(vec![(id, vec![change.path.clone()])]));
        items.push(MenuItem::separator());
        items.extend(copy);
        items
    }

    pub fn copy_text(&mut self, text: String) {
        self.requests.push(PlatformRequest::Copy(text));
        self.show_toast(l("Copied", "已复制"));
    }

    /// History, Annotate and comparison items for the viewer's right-click menu.
    pub fn add_history_items(&mut self, items: &mut Vec<MenuItem>, id: ProjectId) {
        let Some(request) = self.viewer_request_in(id) else { return };
        let annotating = self.viewer.annotating;
        items.push(
            MenuItem::new(l("Annotate with Git Blame", "逐行追溯 (Blame)"), |app| app.viewer.toggle_annotate())
                .checked(annotating)
                .disabled(!(annotating || self.viewer.can_annotate())),
        );
        let has_history = self.history_filter(&request, None, id).is_some();
        items.push(MenuItem::new(l("Show History", "查看历史"), |app| app.show_history_for_current_file()).disabled(!has_history));
        if let Some((side, range)) = self.viewer.canvas.selected_lines() {
            if self.viewer.canvas.selected_text().is_some() {
                let lines: Lines = (side, (range.start, range.end.saturating_sub(1).max(range.start)));
                let may = self.selection_may_have_history(&request, lines, id);
                items.push(MenuItem::new(l("Show History for Selection", "查看所选内容的历史"), |app| app.show_history_for_selection()).disabled(!may));
            }
        }
        items.push(MenuItem::separator());
    }
}

/// Lines of the working tree that the screen does not show next to HEAD's: in a plain file, or in the working tree
/// compared with another commit. Their history is counted from HEAD all the same, so that it lists the commits after
/// that one too.
pub fn counts_in_head(request: &DiffRequest, side: Side) -> bool {
    match &request.source {
        Source::File => true,
        // The working tree beside the index (#35) is still the working tree.
        Source::Worktree { base } => side == Side::Right && (!request.is_against_head() || base == INDEX_REV),
        Source::Commit { .. } | Source::Staged { .. } | Source::Revision { .. } | Source::Folders { .. } | Source::Turn(_) => false,
    }
}
