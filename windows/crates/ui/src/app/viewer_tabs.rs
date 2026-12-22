//! Files kept open above the viewer (#120), as an editor's tabs: each project has its own. One of them, the preview
//! tab, shows what is picked in a list and is replaced by the next pick; a double-click, or typing in it, keeps it open.

use std::sync::atomic::{AtomicU64, Ordering};

use super::project::{Project, ProjectId};
use super::App;
use crate::core::diff::{DiffRequest, Source};
use crate::core::lang::l;
use crate::geom::Point;

/// What a tab follows.
#[derive(Clone, Debug, PartialEq)]
pub enum TabContent {
    /// The working tree's file: a diff while it has local changes, the file itself once it has none, as a file opened
    /// from the tree is followed. A file in conflict too, its left side as the conflict bar picks.
    Live(String),
    /// A staged change (#35), HEAD against what the index has now.
    Staged(String),
    /// Exactly this: a commit's change to the file, a comparison's, the file as a commit has it (#119).
    Fixed(DiffRequest),
}

impl TabContent {
    pub fn of(request: &DiffRequest) -> TabContent {
        match &request.source {
            Source::File => TabContent::Live(request.path.clone()),
            Source::Worktree { .. } if request.is_against_head() || request.kind == Some(crate::core::git::ChangeKind::Conflicted) => {
                TabContent::Live(request.path.clone())
            }
            Source::Staged { .. } => TabContent::Staged(request.path.clone()),
            Source::Worktree { .. } | Source::Commit { .. } | Source::Revision { .. } | Source::Folders { .. } => TabContent::Fixed(request.clone()),
        }
    }

    /// The same thing as `request` shows, whitespace and the index's state aside.
    pub fn matches(&self, request: &DiffRequest) -> bool {
        match (self, TabContent::of(request)) {
            (TabContent::Fixed(a), TabContent::Fixed(b)) => a.root == b.root && a.path == b.path && a.old_path == b.old_path && a.source == b.source,
            (a, b) => *a == b,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ViewerTab {
    pub id: u64,
    pub content: TabContent,
    /// What it showed last, for its name while it is not on screen.
    pub request: DiffRequest,
    /// Kept open: a pick in a list goes to the preview tab rather than this one.
    pub pinned: bool,
    /// Where it was scrolled to when it was left.
    pub origin: Option<Point>,
}

static NEXT_TAB: AtomicU64 = AtomicU64::new(1);

/// The row of tabs over the viewer, as it is drawn.
#[derive(Default)]
pub struct StripState {
    /// How far the row is scrolled when the tabs do not fit.
    pub scroll: f32,
    /// The tab last brought into sight: another one coming on screen scrolls the row to it.
    pub revealed: Option<u64>,
}

impl ViewerTab {
    pub fn new(request: DiffRequest, pinned: bool) -> ViewerTab {
        ViewerTab { id: NEXT_TAB.fetch_add(1, Ordering::Relaxed), content: TabContent::of(&request), request, pinned, origin: None }
    }

    /// The commit whose version it shows, for the "@ 2e76078" after its name.
    pub fn commit(&self) -> Option<&str> {
        match &self.request.source {
            Source::Commit { hash, .. } | Source::Revision { hash } => Some(hash),
            _ => None,
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folders(path: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts.pop();
    parts
}

/// What the tabs are called, in their order: their file's name, and where two of them share a name, the folder each is
/// in ("Cart.kt · cart"), as an editor tells them apart.
pub fn tab_names(tabs: &[ViewerTab]) -> Vec<(String, Option<String>)> {
    let names: Vec<&str> = tabs.iter().map(|t| file_name(&t.request.path)).collect();
    tabs.iter()
        .enumerate()
        .map(|(index, tab)| {
            let path = tab.request.path.as_str();
            let clashing: Vec<usize> = (0..tabs.len()).filter(|&i| i != index && names[i] == names[index] && tabs[i].request.path != path).collect();
            if clashing.is_empty() {
                return (names[index].to_string(), None);
            }
            // The nearest folder that tells it from the others; the whole of its folder when none does.
            let mine = folders(path);
            let others: Vec<Vec<&str>> = clashing.iter().map(|&i| folders(&tabs[i].request.path)).collect();
            let tail = |parts: &[&str], depth: usize| parts[parts.len().saturating_sub(depth)..].join("/");
            let mut folder = mine.join("/");
            for depth in 1..=mine.len() {
                let candidate = tail(&mine, depth);
                if others.iter().all(|o| tail(o, depth) != candidate) {
                    folder = candidate;
                    break;
                }
            }
            (names[index].to_string(), Some(if folder.is_empty() { "/".to_string() } else { folder }))
        })
        .collect()
}

impl Project {
    pub fn active_tab_index(&self) -> Option<usize> {
        self.active_tab.and_then(|id| self.viewer_tabs.iter().position(|t| t.id == id))
    }

    pub fn active_viewer_tab(&self) -> Option<&ViewerTab> {
        self.active_tab_index().map(|i| &self.viewer_tabs[i])
    }

    pub fn preview_is_active(&self) -> bool {
        self.active_viewer_tab().is_some_and(|t| !t.pinned)
    }

    /// What the lists picked is on screen: the preview tab has it, made after the tab on screen when there was none.
    pub fn note_preview(&mut self, request: &DiffRequest) {
        if let Some(index) = self.viewer_tabs.iter().position(|t| !t.pinned) {
            let tab = &mut self.viewer_tabs[index];
            if tab.request != *request {
                tab.content = TabContent::of(request);
                tab.request = request.clone();
                tab.origin = None;
            }
            self.active_tab = Some(tab.id);
        } else {
            let tab = ViewerTab::new(request.clone(), false);
            let at = self.active_tab_index().map_or(self.viewer_tabs.len(), |i| i + 1);
            self.active_tab = Some(tab.id);
            self.viewer_tabs.insert(at, tab);
        }
    }

    /// The lists picked nothing to show: the preview tab goes.
    pub fn drop_preview(&mut self) {
        let Some(index) = self.viewer_tabs.iter().position(|t| !t.pinned) else { return };
        if self.active_tab == Some(self.viewer_tabs[index].id) {
            self.active_tab = None;
        }
        self.viewer_tabs.remove(index);
    }

    /// A tab kept open that shows what `request` does.
    pub fn kept_tab(&self, request: &DiffRequest) -> Option<u64> {
        if request.root != self.url {
            return None;
        }
        self.viewer_tabs.iter().find(|t| t.pinned && t.content.matches(request)).map(|t| t.id)
    }

    /// Keeps `id` open: picks go to a preview tab of their own from now on.
    pub fn pin_tab(&mut self, id: u64) {
        let Some(tab) = self.viewer_tabs.iter_mut().find(|t| t.id == id && !t.pinned) else { return };
        tab.pinned = true;
        // What it shows stays, the lists' next pick aside.
        if self.active_tab == Some(id) {
            self.follows_list = false;
        }
    }

    /// Makes `id` the preview tab again: the preview tab it had goes.
    pub fn unpin_tab(&mut self, id: u64) {
        if !self.viewer_tabs.iter().any(|t| t.id == id && t.pinned) {
            return;
        }
        if let Some(other) = self.viewer_tabs.iter().position(|t| !t.pinned) {
            if self.active_tab == Some(self.viewer_tabs[other].id) {
                self.active_tab = Some(id);
                self.follows_list = false;
            }
            self.viewer_tabs.remove(other);
        }
        if let Some(tab) = self.viewer_tabs.iter_mut().find(|t| t.id == id) {
            tab.pinned = false;
        }
    }

    /// Takes the tab away from the row. When it was on screen, the one after it (or else before it) is, as an editor
    /// does; none when it was the last one.
    pub fn remove_tab(&mut self, id: u64) {
        let Some(index) = self.viewer_tabs.iter().position(|t| t.id == id) else { return };
        self.viewer_tabs.remove(index);
        if self.active_tab != Some(id) {
            return;
        }
        self.active_tab = (!self.viewer_tabs.is_empty()).then(|| self.viewer_tabs[index.min(self.viewer_tabs.len() - 1)].id);
        if self.active_tab.is_some() {
            self.follows_list = false;
        }
    }

    /// A file of the working tree moved or was renamed (#81): its tabs follow it.
    pub fn move_tabs(&mut self, moved: impl Fn(&str) -> Option<String>) {
        for tab in &mut self.viewer_tabs {
            let path = match &tab.content {
                TabContent::Live(path) | TabContent::Staged(path) => path.clone(),
                TabContent::Fixed(_) => continue,
            };
            if let Some(now) = moved(&path) {
                tab.content = TabContent::Live(now.clone());
                tab.request.path = now;
                tab.request.old_path = None;
            }
        }
    }

    /// Lets go of every tab, as the viewer closing its last does.
    pub fn drop_tabs(&mut self) {
        self.viewer_tabs.clear();
        self.active_tab = None;
        self.follows_list = true;
    }
}

impl App {
    /// How the file a tab follows shows now; None when it is gone from the working tree.
    fn tab_request(&self, tab: &ViewerTab, p: &Project) -> Option<DiffRequest> {
        let ignore_ws = self.settings.ignore_whitespace;
        match &tab.content {
            TabContent::Live(path) => {
                // The half in the working tree, in the staging-area mode (#35).
                if !(p.tab == super::project::ProjectTab::Changes && p.comparison.is_some()) {
                    if let Some(change) = p.changes().iter().find(|c| c.path == *path && !c.is_staged()) {
                        return Some(p.request_for(change, ignore_ws));
                    }
                }
                let request = self.worktree_request(path, p);
                let remote = crate::core::ssh::is_remote(&p.url);
                if request.source == Source::File && !remote && !crate::core::diff::join_repo_path(&p.url, path).exists() {
                    return None;
                }
                Some(request)
            }
            TabContent::Staged(path) => {
                if let Some(change) = p.changes().iter().find(|c| c.path == *path && c.is_staged()) {
                    return Some(p.request_for(change, ignore_ws));
                }
                // Committed, or taken out of the index: what the working tree has.
                self.tab_request(&ViewerTab::new(p.file_request(path), true), p)
            }
            TabContent::Fixed(request) => {
                let mut request = request.clone();
                if matches!(request.source, Source::Worktree { .. } | Source::Staged { .. } | Source::Commit { .. }) {
                    request.ignore_whitespace = ignore_ws;
                }
                Some(request)
            }
        }
    }

    /// Shows the tab chosen on its own (not the lists' pick): kept open, or the preview tab clicked.
    pub(super) fn show_active_tab(&mut self, id: ProjectId, line: Option<usize>) {
        let Some(p) = self.project(id) else { return };
        let Some(index) = p.active_tab_index() else {
            self.viewer.clear();
            return;
        };
        let tab = p.viewer_tabs[index].clone();
        let Some(request) = self.tab_request(&tab, p) else {
            // Deleted and committed, or gone with a checkout: nothing left to show.
            self.close_viewer_tab(id, tab.id);
            return;
        };
        let base = match &request.source {
            Source::Worktree { base } if !request.is_against_head() && request.kind != Some(crate::core::git::ChangeKind::Conflicted) => Some(base.clone()),
            _ => p.status.head_oid.clone(),
        };
        self.viewer.set_base_stamp(base.clone());
        if self.viewer.request.as_ref() == Some(&request) {
            if line.is_some() {
                self.viewer.open(request.clone(), line, false);
            }
            self.viewer.reload_if_stale(base);
        } else {
            // Back where it was left; the same file again (its changes went, or came) where it is now.
            let same = self.viewer.request.as_ref().is_some_and(|r| r.root == request.root && r.path == request.path);
            let origin = tab.origin.filter(|_| line.is_none());
            self.viewer.open_at(request.clone(), line, same && origin.is_none() && line.is_none(), origin);
        }
        if let Some(p) = self.project_mut(id) {
            if let Some(t) = p.viewer_tabs.iter_mut().find(|t| t.id == tab.id) {
                t.request = request.clone();
                t.origin = None;
            }
        }
        // The lists' highlight follows the file on screen, quietly: not the Log's, which would load another commit.
        if matches!(request.source, Source::Worktree { .. } | Source::Staged { .. } | Source::File) {
            self.mark_in_changes(&request.path, id);
        }
        self.follow(&request.path, id);
    }

    /// In the lists' part of the viewer's sync: a tab kept open that shows the same takes it, rather than the preview
    /// tab showing it twice. True when one did.
    pub(super) fn kept_tab_takes(&mut self, request: &DiffRequest, id: ProjectId, line: Option<usize>) -> bool {
        let Some(p) = self.project_mut(id) else { return false };
        if !p.follows_list {
            return false;
        }
        let Some(tab) = p.kept_tab(request) else { return false };
        p.follows_list = false;
        p.active_tab = Some(tab);
        self.show_active_tab(id, line);
        true
    }

    /// What the lists picked went on screen: into the preview tab.
    pub(super) fn note_preview(&mut self, id: ProjectId) {
        if self.viewer.loose {
            return;
        }
        let Some(request) = self.viewer.request.clone() else { return };
        if let Some(p) = self.project_mut(id).filter(|p| p.follows_list && p.url == request.root) {
            p.note_preview(&request);
        }
    }

    /// The lists picked nothing to show.
    pub(super) fn clear_followed(&mut self, id: ProjectId) {
        self.viewer.clear();
        if let Some(p) = self.project_mut(id).filter(|p| p.follows_list) {
            p.drop_preview();
        }
    }

    // MARK: Using the tabs

    /// A tab clicked: it goes on screen as it is, whatever the lists have picked.
    pub fn activate_viewer_tab(&mut self, id: ProjectId, tab: u64) {
        let Some(p) = self.project(id) else { return };
        if !p.viewer_tabs.iter().any(|t| t.id == tab) || (p.active_tab == Some(tab) && (!p.follows_list || p.preview_is_active())) {
            return;
        }
        if !self.viewer.save_edits() {
            return;
        }
        let p = self.project_mut(id).expect("project");
        p.follows_list = false;
        p.active_tab = Some(tab);
        p.viewer_closed = None;
        if self.selected == Some(id) {
            self.sync_viewer();
        }
    }

    pub fn pin_viewer_tab(&mut self, id: ProjectId, tab: u64) {
        if let Some(p) = self.project_mut(id) {
            p.pin_tab(tab);
        }
    }

    pub fn unpin_viewer_tab(&mut self, id: ProjectId, tab: u64) {
        let Some(p) = self.project_mut(id) else { return };
        p.unpin_tab(tab);
        let follows = p.follows_list;
        if self.selected == Some(id) && !follows {
            self.sync_viewer();
        }
    }

    /// The preview tab on screen is kept open: a double-click on a file's row, or typing in it.
    pub fn pin_preview(&mut self) {
        if self.viewer.loose {
            return;
        }
        let (Some(id), Some(root)) = (self.selected, self.viewer.request.as_ref().map(|r| r.root.clone())) else { return };
        let Some(p) = self.project_mut(id).filter(|p| p.url == root) else { return };
        if let Some(tab) = p.active_viewer_tab().filter(|t| !t.pinned).map(|t| t.id) {
            p.pin_tab(tab);
        }
    }

    /// Closes a tab. The one on screen gives way to its neighbour; the last one leaves the viewer empty until a file is
    /// picked again (#87).
    pub fn close_viewer_tab(&mut self, id: ProjectId, tab: u64) {
        let Some(p) = self.project(id) else { return };
        if !p.viewer_tabs.iter().any(|t| t.id == tab) {
            return;
        }
        let on_screen = p.active_tab == Some(tab) && self.selected == Some(id);
        if on_screen && !self.viewer.save_edits() {
            return;
        }
        let p = self.project_mut(id).expect("project");
        if p.viewer_tabs.len() == 1 {
            p.drop_tabs();
            if on_screen {
                self.close_shown_file(id);
            }
            return;
        }
        let was_active = p.active_tab == Some(tab);
        p.remove_tab(tab);
        if was_active && self.selected == Some(id) {
            self.sync_viewer();
        }
    }

    pub fn close_other_viewer_tabs(&mut self, id: ProjectId, tab: u64) {
        let Some(p) = self.project(id) else { return };
        if !p.viewer_tabs.iter().any(|t| t.id == tab) {
            return;
        }
        let was_active = p.active_tab == Some(tab);
        if !was_active && self.selected == Some(id) && !self.viewer.save_edits() {
            return;
        }
        let p = self.project_mut(id).expect("project");
        p.viewer_tabs.retain(|t| t.id == tab);
        if !was_active {
            p.active_tab = Some(tab);
            p.follows_list = false;
            if self.selected == Some(id) {
                self.sync_viewer();
            }
        }
    }

    pub fn close_viewer_tabs_to_the_right(&mut self, id: ProjectId, tab: u64) {
        let Some(p) = self.project(id) else { return };
        let Some(index) = p.viewer_tabs.iter().position(|t| t.id == tab) else { return };
        let right: Vec<u64> = p.viewer_tabs[index + 1..].iter().map(|t| t.id).collect();
        if right.is_empty() {
            return;
        }
        let active_goes = p.active_tab.is_some_and(|a| right.contains(&a));
        if active_goes && self.selected == Some(id) && !self.viewer.save_edits() {
            return;
        }
        let p = self.project_mut(id).expect("project");
        p.viewer_tabs.retain(|t| !right.contains(&t.id));
        if active_goes {
            p.active_tab = Some(tab);
            p.follows_list = false;
            if self.selected == Some(id) {
                self.sync_viewer();
            }
        }
    }

    pub fn close_all_viewer_tabs(&mut self, id: ProjectId) {
        if self.project(id).is_none_or(|p| p.viewer_tabs.is_empty()) {
            return;
        }
        let on_screen = self.selected == Some(id);
        if on_screen && !self.viewer.save_edits() {
            return;
        }
        self.project_mut(id).expect("project").drop_tabs();
        if on_screen && self.viewer.request.is_some() {
            self.close_shown_file(id);
        }
    }

    /// The project whose tabs the viewer's header shows as a row (#120): two or more open, or one kept open that is not
    /// on screen (the lists picked nothing), to come back to. With one on screen the header is as it always was.
    pub fn tabbed_project(&self) -> Option<ProjectId> {
        if self.viewer.loose {
            return None;
        }
        let p = self.current_project()?;
        let shows = p.viewer_tabs.len() > 1 || (p.viewer_tabs.len() == 1 && p.active_tab.is_none());
        shows.then_some(p.id)
    }

    /// Ctrl+Tab means something now: there are tabs to step through (a terminal with the keyboard takes it first).
    pub fn can_step_viewer_tabs(&self) -> bool {
        !self.viewer.loose && self.current_project().is_some_and(|p| p.viewer_tabs.len() > 1)
    }

    /// Next Tab (1) or Previous Tab (-1): round the row, from the last to the first.
    pub fn step_viewer_tab(&mut self, delta: i32) {
        if !self.can_step_viewer_tabs() {
            return;
        }
        let Some(id) = self.selected else { return };
        let p = self.project(id).expect("project");
        let count = p.viewer_tabs.len() as i64;
        let index = p.active_tab_index().map_or(if delta > 0 { 0 } else { count - 1 }, |i| (i as i64 + delta as i64).rem_euclid(count));
        let tab = p.viewer_tabs[index as usize].id;
        self.activate_viewer_tab(id, tab);
    }

    /// Where the viewer was scrolled in what it is leaving: kept in that file's tab, for when it comes back.
    pub(super) fn note_tab_origin(&mut self, request: &DiffRequest, origin: Point) {
        let Some(p) = self.projects.iter_mut().find(|p| p.url == request.root) else { return };
        if let Some(tab) = p.viewer_tabs.iter_mut().find(|t| t.request == *request) {
            tab.origin = Some(origin);
        }
    }

    /// The tab's file, picked in the tree with its folders opened.
    pub fn reveal_viewer_tab_in_tree(&mut self, id: ProjectId, path: &str) {
        self.sidebar_visible = true;
        if self.project_mut(id).is_some_and(|p| p.reveal_in_tree(path, true)) {
            self.focus_tree();
        } else {
            self.show_toast(l("This file is not in the working tree", "这个文件不在当前工作区里"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use super::*;
    use crate::app::change_tree::ChangeRow;
    use crate::app::file_tree::TreeRow;
    use crate::app::settings::Settings;

    fn git(root: &Path, args: &[&str]) {
        assert!(Command::new("git").args(args).current_dir(root).status().unwrap().success(), "git {args:?}");
    }

    fn write(root: &Path, path: &str, text: &str) {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in 0..300 {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    /// A repository with two changed files, a note and two files of the same name in different folders.
    fn repository(base: &Path, name: &str) -> PathBuf {
        let root = base.join(name);
        std::fs::create_dir_all(&root).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "Test Author"], &["config", "user.email", "test@example.com"],
                     &["config", "commit.gpgsign", "false"], &["config", "core.autocrlf", "false"]] {
            git(&root, args);
        }
        write(&root, "a.txt", "one\n");
        write(&root, "b.txt", "two\n");
        write(&root, "notes.md", "# Notes\n");
        write(&root, "cart/Cart.kt", "class Cart\n");
        write(&root, "order/Cart.kt", "class OrderCart\n");
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "first"]);
        write(&root, "a.txt", "one changed\n");
        write(&root, "b.txt", "two changed\n");
        root
    }

    fn app_with(base: &Path, roots: &[PathBuf]) -> App {
        let mut app = App::new(Settings::load(&base.join("settings.ini")));
        app.projects = roots
            .iter()
            .enumerate()
            .map(|(i, root)| {
                let mut p = Project::new(i as ProjectId + 1, root.clone());
                p.refresh();
                p
            })
            .collect();
        app.next_project_id = roots.len() as ProjectId + 1;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects.iter().all(|p| p.has_loaded && !p.is_refreshing));
        app.sync_viewer();
        app
    }

    /// A click on the file's row in the Changes list, as the list reports it.
    fn pick(app: &mut App, path: &str) {
        let id = app.selected.unwrap();
        app.project_mut(id).unwrap().selected_change_id = Some(ChangeRow::file_id(path));
        app.change_selection_changed(id);
        app.picked_in_list(id);
    }

    /// The tabs as "~a.txt" (the preview tab) or "b.txt" (kept open), "*" before the one on screen.
    fn tabs(app: &App, id: ProjectId) -> Vec<String> {
        let p = app.project(id).unwrap();
        p.viewer_tabs
            .iter()
            .map(|t| format!("{}{}{}", if Some(t.id) == p.active_tab { "*" } else { "" }, if t.pinned { "" } else { "~" }, t.request.path))
            .collect()
    }

    fn shown(app: &App) -> Option<&str> {
        app.viewer.request.as_ref().map(|r| r.path.as_str())
    }

    #[test]
    fn each_pick_replaces_the_one_preview_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop")]);
        assert_eq!(tabs(&app, 1), ["*~a.txt"], "the list's first change, in the preview tab");

        pick(&mut app, "b.txt");
        assert_eq!(shown(&app), Some("b.txt"));
        assert_eq!(tabs(&app, 1), ["*~b.txt"], "replaced, not added");

        // From the file tree, and from a search, the same.
        app.project_mut(1).unwrap().tree_selected_id = Some(TreeRow::file_id("notes.md"));
        app.tree_selection_changed(1);
        assert_eq!(tabs(&app, 1), ["*~notes.md"]);
        app.open_file(1, "cart/Cart.kt".into(), Some(1));
        assert_eq!(tabs(&app, 1), ["*~cart/Cart.kt"]);
    }

    #[test]
    fn a_double_click_keeps_the_tab_open_and_the_next_pick_gets_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop")]);

        pick(&mut app, "a.txt");
        app.pin_preview();
        assert_eq!(tabs(&app, 1), ["*a.txt"]);
        pick(&mut app, "b.txt");
        assert_eq!(tabs(&app, 1), ["a.txt", "*~b.txt"]);

        // Picking a file a tab keeps open goes to that tab, and the preview tab keeps what it had.
        pick(&mut app, "a.txt");
        assert_eq!(tabs(&app, 1), ["*a.txt", "~b.txt"]);
        assert_eq!(shown(&app), Some("a.txt"));

        // A double-click on the preview tab keeps it open too; the next pick makes a third.
        let second = app.projects[0].viewer_tabs[1].id;
        app.activate_viewer_tab(1, second);
        assert_eq!(shown(&app), Some("b.txt"));
        app.pin_viewer_tab(1, second);
        assert_eq!(tabs(&app, 1), ["a.txt", "*b.txt"]);
        app.open_file(1, "notes.md".into(), None);
        assert_eq!(tabs(&app, 1), ["a.txt", "b.txt", "*~notes.md"]);

        // Making one the preview tab again takes the place of the preview tab there was.
        let first = app.projects[0].viewer_tabs[0].id;
        app.unpin_viewer_tab(1, first);
        assert_eq!(tabs(&app, 1), ["*~a.txt", "b.txt"]);
    }

    #[test]
    fn typing_in_the_preview_tab_keeps_it_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop")]);
        app.open_file(1, "notes.md".into(), None);
        assert_eq!(tabs(&app, 1), ["*~notes.md"]);
        let mut size = 13.0;
        app.viewer.handle_canvas_actions(vec![crate::canvas::CanvasAction::Edited], &mut size);
        app.drain_events();
        assert_eq!(tabs(&app, 1), ["*notes.md"], "the first edit keeps it");
        pick(&mut app, "a.txt");
        assert_eq!(tabs(&app, 1), ["notes.md", "*~a.txt"]);
    }

    #[test]
    fn each_project_has_its_own_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop"), repository(dir.path(), "garden")]);
        app.open_file(1, "notes.md".into(), None);
        app.pin_preview();
        pick(&mut app, "b.txt");
        assert_eq!(tabs(&app, 1), ["notes.md", "*~b.txt"]);

        app.select(2);
        app.sync_viewer();
        assert_eq!(app.viewer.request.as_ref().map(|r| r.root.clone()), Some(app.projects[1].url.clone()));
        assert_eq!(tabs(&app, 2), ["*~a.txt"], "a project's tabs are its own");
        assert_eq!(tabs(&app, 1), ["notes.md", "*~b.txt"], "and the other project's stay as they were");

        // Back, the project's tab on screen is on screen again.
        let notes = app.projects[0].viewer_tabs[0].id;
        app.activate_viewer_tab(1, notes);
        app.select(1);
        app.sync_viewer();
        assert_eq!(app.viewer.request.as_ref().map(|r| r.root.clone()), Some(app.projects[0].url.clone()));
        assert_eq!(shown(&app), Some("notes.md"));
    }

    #[test]
    fn closing_a_tab_shows_its_neighbour_and_the_last_leaves_the_viewer_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop")]);
        for path in ["a.txt", "b.txt"] {
            pick(&mut app, path);
            app.pin_preview();
        }
        app.open_file(1, "notes.md".into(), None);
        assert_eq!(tabs(&app, 1), ["a.txt", "b.txt", "*~notes.md"]);

        // The one on screen: the one before it, as it was the last.
        let third = app.projects[0].viewer_tabs[2].id;
        app.close_viewer_tab(1, third);
        assert_eq!(tabs(&app, 1), ["a.txt", "*b.txt"]);
        assert_eq!(shown(&app), Some("b.txt"));
        // The header's ✕ closes the tab on screen; the one after it shows when there is one.
        let first = app.projects[0].viewer_tabs[0].id;
        app.activate_viewer_tab(1, first);
        app.close_viewer_file();
        assert_eq!(tabs(&app, 1), ["*b.txt"]);
        assert_eq!(shown(&app), Some("b.txt"));
        assert_eq!(app.projects[0].selected_change_id.as_deref(), Some(ChangeRow::file_id("b.txt").as_str()), "the list's highlight follows the tab");

        // The last: nothing on screen until a file is picked (#87), even as the list is read again.
        let last = app.projects[0].viewer_tabs[0].id;
        app.close_viewer_tab(1, last);
        assert!(tabs(&app, 1).is_empty());
        assert_eq!(shown(&app), None);
        app.projects[0].refresh();
        settle(&mut app, |app| !app.projects[0].is_refreshing);
        app.sync_viewer();
        assert_eq!(shown(&app), None);
        pick(&mut app, "a.txt");
        assert_eq!(tabs(&app, 1), ["*~a.txt"]);

        // Close Others and Close Tabs to the Right.
        app.pin_preview();
        pick(&mut app, "b.txt");
        app.pin_preview();
        app.open_file(1, "notes.md".into(), None);
        let second = app.projects[0].viewer_tabs[1].id;
        app.close_viewer_tabs_to_the_right(1, second);
        assert_eq!(tabs(&app, 1), ["a.txt", "*b.txt"]);
        let first = app.projects[0].viewer_tabs[0].id;
        app.close_other_viewer_tabs(1, first);
        assert_eq!(tabs(&app, 1), ["*a.txt"]);
        assert_eq!(shown(&app), Some("a.txt"));
    }

    #[test]
    fn a_refresh_leaves_a_kept_tab_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path(), "shop");
        let mut app = app_with(dir.path(), std::slice::from_ref(&root));
        pick(&mut app, "b.txt");
        app.pin_preview();
        app.open_file(1, "notes.md".into(), None);
        app.pin_preview();
        let first = app.projects[0].viewer_tabs[0].id;
        app.activate_viewer_tab(1, first);
        assert_eq!(tabs(&app, 1), ["*b.txt", "notes.md"]);

        // The list reads again, its first file changes: the tab on screen stays.
        write(&root, "0first.txt", "new\n");
        app.projects[0].refresh();
        settle(&mut app, |app| !app.projects[0].is_refreshing && app.projects[0].changes().iter().any(|c| c.path == "0first.txt"));
        app.sync_viewer();
        assert_eq!(shown(&app), Some("b.txt"));
        assert_eq!(tabs(&app, 1), ["*b.txt", "notes.md"]);

        // Its changes go: the tab shows the file itself, as a file from the tree does.
        write(&root, "b.txt", "two\n");
        app.projects[0].refresh();
        settle(&mut app, |app| !app.projects[0].is_refreshing && !app.projects[0].changes().iter().any(|c| c.path == "b.txt"));
        app.sync_viewer();
        assert_eq!(shown(&app), Some("b.txt"));
        assert_eq!(app.viewer.request.as_ref().map(|r| r.source.clone()), Some(Source::File));
        assert_eq!(tabs(&app, 1), ["*b.txt", "notes.md"]);

        // Deleted: its tab goes, and the one beside it shows.
        std::fs::remove_file(root.join("b.txt")).unwrap();
        git(&root, &["rm", "-q", "--cached", "b.txt"]);
        git(&root, &["commit", "-q", "-m", "drop b"]);
        app.projects[0].refresh();
        settle(&mut app, |app| !app.projects[0].is_refreshing && !app.projects[0].changes().iter().any(|c| c.path == "b.txt"));
        app.sync_viewer();
        assert_eq!(tabs(&app, 1), ["*notes.md"]);
        assert_eq!(shown(&app), Some("notes.md"));
    }

    #[test]
    fn the_trees_program_for_double_clicks_still_takes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[repository(dir.path(), "shop")]);
        app.open_from_tree(1, "notes.md", true);
        assert_eq!(tabs(&app, 1), ["*notes.md"], "no program chosen: the double-click keeps the tab");

        // Any file that is there stands for the program: a test run starts none.
        let program = dir.path().join("settings.ini");
        std::fs::write(&program, "").unwrap();
        app.settings.tree_open_app = Some(program);
        super::super::editor_actions::OPENED_IN_TESTS.with(|o| o.borrow_mut().clear());
        app.open_from_tree(1, "cart/Cart.kt", true);
        let opened = super::super::editor_actions::OPENED_IN_TESTS.with(|o| o.borrow().clone());
        assert_eq!(opened.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect::<Vec<_>>(), ["Cart.kt"]);
        assert_eq!(tabs(&app, 1), ["notes.md", "*~cart/Cart.kt"], "shown, but not kept open");
    }

    #[test]
    fn tabs_with_the_same_name_show_their_folder() {
        let tab = |path: &str, source: Source| {
            ViewerTab::new(
                DiffRequest { root: PathBuf::from("/tmp/shop"), path: path.into(), old_path: None, kind: None, source, ignore_whitespace: false, index_version: None },
                true,
            )
        };
        let tabs = [
            tab("app/cart/Cart.kt", Source::File),
            tab("app/order/Cart.kt", Source::File),
            tab("README.md", Source::File),
            tab("lib/cart/Cart.kt", Source::Revision { hash: "2e76078abc".into() }),
        ];
        let names = tab_names(&tabs);
        assert_eq!(names[0].1.as_deref(), Some("app/cart"));
        assert_eq!(names[1].1.as_deref(), Some("order"));
        assert_eq!(names[2].1, None);
        assert_eq!(names[3], ("Cart.kt".to_string(), Some("lib/cart".to_string())));
        assert_eq!(tabs[3].commit(), Some("2e76078abc"));
    }

    #[test]
    fn what_a_tab_follows() {
        let request = |source: Source| DiffRequest {
            root: PathBuf::from("/tmp/shop"),
            path: "a.txt".into(),
            old_path: None,
            kind: Some(crate::core::git::ChangeKind::Modified),
            source,
            ignore_whitespace: false,
            index_version: None,
        };
        assert_eq!(TabContent::of(&request(Source::Worktree { base: "HEAD".into() })), TabContent::Live("a.txt".into()));
        assert_eq!(TabContent::of(&request(Source::File)), TabContent::Live("a.txt".into()), "a file and its local change are one tab");
        assert_eq!(TabContent::of(&request(Source::Staged { base: "HEAD".into() })), TabContent::Staged("a.txt".into()));
        let compared = request(Source::Worktree { base: "v1.0".into() });
        assert_eq!(TabContent::of(&compared), TabContent::Fixed(compared.clone()), "a comparison's diff stays as it was");
        let mut commit = request(Source::Commit { hash: "2e76078".into(), parent: Some("1a2b3c4".into()) });
        let content = TabContent::of(&commit);
        commit.ignore_whitespace = true;
        assert!(content.matches(&commit), "whitespace aside");
        assert!(!content.matches(&request(Source::Commit { hash: "9f9f9f9".into(), parent: Some("2e76078".into()) })));
    }
}
