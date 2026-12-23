//! Which parts of the window show, and the floor plan that places them (#43).

use super::project::{ProjectId, ProjectTab};
use super::{ids, App, Popup};
use crate::core::lang::l;
use crate::geom::Rect;
use crate::layout::{self, Preset, Region, SizeKey, Solution};

impl App {
    /// The parts this window can show now: the list, the terminals and the graph need a project to show.
    pub fn available_regions(&self) -> Vec<Region> {
        let project = self.current_project().is_some() && !self.needs_missing_git();
        Region::ALL
            .into_iter()
            .filter(|r| match r {
                Region::Sidebar | Region::Viewer => true,
                Region::List | Region::Graph => project,
                Region::Terminal => project && self.has_terminal(),
            })
            .collect()
    }

    /// The part's own switch.
    pub fn is_on(&self, region: Region) -> bool {
        match region {
            Region::Sidebar => self.sidebar_visible,
            Region::List => self.list_visible,
            Region::Viewer => self.viewer_visible,
            Region::Terminal => self.terminals.visible,
            Region::Graph => self.graph_visible,
        }
    }

    /// What shows: the parts switched on that can show. Without a project (or git) the viewer's place holds the
    /// welcome or the notice, whatever its switch says; and a window never shows nothing.
    pub fn shown_regions(&self) -> Vec<Region> {
        let mut shown: Vec<Region> = self.available_regions().into_iter().filter(|r| self.is_on(*r)).collect();
        if (self.needs_missing_git() || self.current_project().is_none() || shown.is_empty()) && !shown.contains(&Region::Viewer) {
            shown.push(Region::Viewer);
        }
        shown
    }

    /// What a drawing of the plan holds: the four usual parts, shown or not, and the graph while it is docked (#165).
    pub fn drawn_regions(&self) -> &'static [Region] {
        if self.graph_visible { &Region::ALL } else { &Region::USUAL }
    }

    /// The plan with what shows, at a size where everything fits: what lies in which corner does not depend on how big
    /// the window is.
    pub fn layout_shape(&self) -> Solution {
        layout::solve(self.settings.layout, &self.shown_regions(), Rect::new(0.0, 0.0, 4000.0, 3000.0), &self.settings.layout_sizes(), layout::VIEWER_HEADER)
    }

    /// The part's header carries the switches: the viewer's, or with the viewer hidden, the top right one.
    pub fn hosts_switches(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().switches_host() == Some(region)
    }

    /// The part's top edge is the window's, so its header lies in the top bar's row.
    pub fn is_at_top(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().at_top(region)
    }

    /// The part's header reaches the window's top right corner, where the caption buttons are.
    pub fn is_top_right(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().top_right() == Some(region)
    }

    // MARK: Switching

    /// A part's switch was clicked: shows or hides it. With Alt, shows that part alone, and a second Alt-click puts
    /// back what showed before.
    pub fn click_switch(&mut self, region: Region, alone: bool) {
        if alone {
            return self.show_alone(region);
        }
        match region {
            Region::Sidebar => self.toggle_sidebar(),
            Region::List => self.toggle_list(),
            Region::Viewer => self.toggle_viewer(),
            // A switch, unlike Alt+F12: a terminal on screen hides even when the keyboard is elsewhere.
            Region::Terminal => {
                if self.terminals.visible {
                    self.hide_terminals();
                } else {
                    self.toggle_terminal();
                }
            }
            Region::Graph => self.toggle_graph(),
        }
    }

    /// The last part that shows stays: hiding it would leave the window empty.
    pub fn can_hide(&self, region: Region) -> bool {
        let shown = self.shown_regions();
        !shown.contains(&region) || shown.len() > 1
    }

    pub(super) fn refuse_hiding(&mut self) {
        self.show_toast(l("One part of the window always stays", "窗口里至少要留一块"));
    }

    pub fn toggle_viewer(&mut self) {
        if !self.available_regions().contains(&Region::List) {
            return;
        }
        if self.viewer_visible {
            if !self.can_hide(Region::Viewer) {
                return self.refuse_hiding();
            }
            let had_focus = self.viewer_has_focus();
            self.panels_before_maximize = None;
            self.viewer_visible = false;
            if had_focus {
                self.focus_after_hiding();
            }
        } else {
            self.viewer_visible = true;
        }
    }

    /// The last part that showed went away by itself (its last terminal was closed): the viewer comes back.
    pub fn ensure_something_shows(&mut self) {
        if !self.available_regions().into_iter().any(|r| self.is_on(r)) {
            self.viewer_visible = true;
        }
    }

    pub fn hide_terminals(&mut self) {
        if !self.can_hide(Region::Terminal) {
            return self.refuse_hiding();
        }
        self.hide_terminal();
    }

    /// Shows the viewer if it was hidden, as picking a file to look at does (Enter or a double-click in a list).
    pub fn reveal_viewer(&mut self) {
        self.viewer_visible = true;
    }

    /// Only this part shows (Alt-click on its switch); again, and what showed before comes back.
    pub fn show_alone(&mut self, region: Region) {
        if !self.available_regions().contains(&region) {
            return;
        }
        let shown = self.shown_regions();
        if shown == [region] {
            let before = self.panels_before_maximize.take();
            let back = before.unwrap_or_else(|| self.available_regions().into_iter().filter(|r| *r != Region::Graph).collect());
            self.apply(&back);
        } else {
            self.panels_before_maximize = Some(shown);
            self.apply(&[region]);
        }
    }

    /// Ctrl+Shift+F12: the viewer alone, and back.
    pub fn toggle_maximize_viewer(&mut self) {
        self.show_alone(Region::Viewer);
    }

    fn apply(&mut self, regions: &[Region]) {
        let had_focus = self.keyboard_region();
        self.sidebar_visible = regions.contains(&Region::Sidebar);
        self.list_visible = regions.contains(&Region::List);
        self.viewer_visible = regions.contains(&Region::Viewer);
        self.graph_visible = regions.contains(&Region::Graph);
        self.terminals.visible = regions.contains(&Region::Terminal);
        // Brought back without taking the keyboard, with a shell if the project has none yet.
        if regions.contains(&Region::Terminal) {
            if let Some(project) = self.selected.filter(|p| !self.terminals.has_sessions(*p)) {
                self.open_terminal_with(project, None, false);
            }
        }
        if had_focus.is_some_and(|r| !regions.contains(&r)) {
            self.focus_after_hiding();
        }
    }

    /// Lays the window out by another floor plan. Every window follows the next time it starts: the plan is one
    /// setting.
    pub fn set_layout(&mut self, preset: Preset) {
        if self.settings.layout == preset {
            return;
        }
        self.settings.layout = preset;
        self.settings.save();
    }

    /// Remembers what shows, so the window comes back that way.
    pub(super) fn remember_parts(&mut self) {
        let s = &self.settings;
        let shown = (self.sidebar_visible, self.list_visible, self.viewer_visible, self.graph_visible);
        if (s.sidebar_visible, s.list_visible, s.viewer_visible, s.graph_visible) != shown {
            self.settings.sidebar_visible = self.sidebar_visible;
            self.settings.list_visible = self.list_visible;
            self.settings.viewer_visible = self.viewer_visible;
            self.settings.graph_visible = self.graph_visible;
            self.settings.save();
        }
    }

    // MARK: The Git graph as a part of the window (#165)

    /// The graph is on screen over the list and the viewer, maybe folded.
    pub fn graph_docked(&self) -> bool {
        self.shown_regions().contains(&Region::Graph)
    }

    /// The docked graph shows its toolbar alone. It folds only over something the room goes to.
    pub fn graph_folded(&self) -> bool {
        self.settings.graph_folded && self.can_fold_graph()
    }

    pub fn can_fold_graph(&self) -> bool {
        self.layout_shape().dividers.iter().any(|d| d.key == SizeKey::GraphHeight)
    }

    /// The graph is docked with its commits on screen.
    pub fn graph_is_open(&self) -> bool {
        self.graph_docked() && !self.graph_folded()
    }

    /// Docks the graph over the list and the viewer, or lets go of it: it drops down from a branch again.
    pub fn toggle_graph(&mut self) {
        if !self.available_regions().contains(&Region::Graph) {
            return;
        }
        if self.graph_visible {
            if !self.can_hide(Region::Graph) {
                return self.refuse_hiding();
            }
            let had_focus = self.keyboard_region() == Some(Region::Graph);
            self.panels_before_maximize = None;
            self.graph_visible = false;
            if had_focus {
                self.focus_after_hiding();
            }
            return;
        }
        self.panels_before_maximize = None;
        self.graph_visible = true;
        self.settings.graph_folded = false;
        // From the dropdown, with what it shows and the keyboard.
        if self.popup == Some(Popup::GitGraph) {
            self.dismiss_popup(false);
            self.docked_graph = self.git_graph.project.filter(|_| self.graph_is_open());
            self.focus_request = Some(ids::graph());
        }
    }

    /// The docked graph shows the project on screen, read anew when it opens or another project comes on screen.
    /// Called before each frame.
    pub fn sync_docked_graph(&mut self) {
        // The dropdown has it, or a question over the dropdown.
        if self.popup == Some(Popup::GitGraph) || self.graph_under_dialog {
            return;
        }
        let wanted = self.selected.filter(|_| self.graph_is_open());
        if wanted == self.docked_graph {
            return;
        }
        self.docked_graph = wanted;
        if let Some(id) = wanted {
            self.prepare_git_graph(id, false);
        }
    }

    /// Folds the docked graph to its toolbar, or opens it as tall as it was.
    pub fn set_graph_folded(&mut self, folded: bool) {
        if self.settings.graph_folded == folded {
            return;
        }
        let had_focus = self.keyboard_region() == Some(Region::Graph);
        self.settings.graph_folded = folded;
        self.settings.save();
        if folded && had_focus {
            self.leave_graph();
        }
    }

    /// The line under the docked graph was dragged, from where it made the graph `start` tall. Under `folds_under`,
    /// little more than the toolbar, the graph folds, and opens again as tall as before the drag.
    pub fn drag_graph(&mut self, height: f32, start: f32, folds_under: f32) {
        let folds = height < folds_under;
        self.settings.graph_folded = folds;
        if !folds || start >= folds_under {
            self.settings.sizes.graph_height = if folds { start } else { height };
        }
    }

    /// The keyboard to the docked graph, opened if it was folded.
    pub fn focus_docked_graph(&mut self) {
        self.set_graph_folded(false);
        self.focus_request = Some(ids::graph());
    }

    /// Out of the docked graph, back to the list or what shows.
    pub fn leave_graph(&mut self) {
        if self.list_visible {
            self.focus_list();
        } else {
            self.focus_after_hiding();
        }
    }

    // MARK: The file tree as a tab (#167)

    /// The file tree is the tab on top in the list. A group's changes have no such tab.
    pub fn shows_files_tab(&self, id: ProjectId) -> bool {
        self.settings.tree_in_list && self.project(id).is_some_and(|p| p.shows_files) && self.group_in_view().is_none()
    }

    /// Which of the list's two own tabs is on top; None while the file tree is (#167).
    pub fn tab_on_top(&self, id: ProjectId) -> Option<ProjectTab> {
        self.project(id).filter(|_| !self.shows_files_tab(id)).map(|p| p.tab)
    }

    /// The file tree is on screen: in the sidebar, or as the tab on top in the list.
    pub fn tree_shows(&self) -> bool {
        if self.settings.tree_in_list {
            self.list_visible && self.selected.is_some_and(|id| self.shows_files_tab(id))
        } else {
            self.sidebar_visible
        }
    }

    /// Brings the file tree up, wherever it is.
    pub fn show_tree(&mut self) {
        if !self.settings.tree_in_list {
            self.sidebar_visible = true;
            return;
        }
        self.list_visible = true;
        if self.group_in_view().is_some() {
            self.selected_group = None;
        }
        if let Some(p) = self.current_project_mut() {
            p.shows_files = true;
        }
    }

    /// Puts the file tree beside Changes and Log, where it shows at once, or back under the projects.
    pub fn set_tree_in_list(&mut self, in_list: bool) {
        if self.settings.tree_in_list == in_list {
            return;
        }
        self.settings.tree_in_list = in_list;
        self.settings.save();
        self.show_tree();
    }

    // MARK: Focus

    /// The part the keyboard is in, as far as it can tell.
    pub fn keyboard_region(&self) -> Option<Region> {
        if self.viewer_has_focus() {
            return Some(Region::Viewer);
        }
        if self.terminal_has_focus() {
            return Some(Region::Terminal);
        }
        match self.focus {
            Some(f) if ids::is_graph(f) => (self.popup != Some(Popup::GitGraph)).then_some(Region::Graph),
            Some(f) if f == ids::tree() && self.settings.tree_in_list => Some(Region::List),
            Some(f) if f == ids::tree() || f == ids::projects() => Some(Region::Sidebar),
            Some(f) if f == ids::list() || f == ids::log_files() => Some(Region::List),
            _ => None,
        }
    }

    /// A part with the keyboard was hidden: the keyboard goes to what shows, the viewer first.
    pub fn focus_after_hiding(&mut self) {
        if self.is_comparison_window() {
            self.focus_request = Some(ids::canvas());
            return;
        }
        let shown = self.shown_regions();
        if shown.contains(&Region::Viewer) && self.viewer_visible {
            self.focus_viewer();
        } else if shown.contains(&Region::List) {
            self.focus_list();
        } else if shown.contains(&Region::Sidebar) && !self.settings.tree_in_list && self.current_project().is_some() {
            self.focus_tree();
        } else if let Some(id) = shown.contains(&Region::Terminal).then(|| self.selected.and_then(|p| self.active_terminal(p))).flatten() {
            self.focus_terminal_session(id);
        } else if shown.contains(&Region::Graph) {
            self.focus_docked_graph();
        } else {
            self.focus_request = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::project::Project;
    use super::super::settings::Settings;
    use super::*;
    use crate::core::git;
    use std::path::Path;
    use std::time::Duration;

    fn git(root: &Path, args: &[&str]) {
        git::cmd(root, args.iter().copied()).run().unwrap();
    }

    /// Repositories with `commits` commits each on main and a file not committed yet, the first one on screen.
    fn app_with(dir: &Path, projects: &[(&str, usize)]) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        for (name, commits) in projects {
            let root = dir.join(name);
            std::fs::create_dir_all(&root).unwrap();
            for line in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "Test Author"], &["config", "user.email", "test@example.com"], &["config", "commit.gpgsign", "false"]] {
                git(&root, line);
            }
            for number in 1..=*commits {
                git(&root, &["commit", "-q", "--allow-empty", "-m", &format!("{name} {number}")]);
            }
            std::fs::write(root.join("notes.md"), "draft\n").unwrap();
            app.projects.push(Project::new(app.next_project_id, root));
            app.next_project_id += 1;
        }
        app.selected = Some(app.projects[0].id);
        app.projects.iter_mut().for_each(Project::refresh);
        app
    }

    /// Goes on as the window does, frame by frame, until `done`.
    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        for _ in 0..4000 {
            frame(app);
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out: {what}, with {:?}", subjects(app));
    }

    fn frame(app: &mut App) {
        app.tick();
        app.drain_events();
        app.sync_docked_graph();
    }

    fn subjects(app: &App) -> Vec<String> {
        app.git_graph.rows.iter().map(|r| r.commit.subject.clone()).collect()
    }

    fn focused(app: &mut App) -> Option<crate::ui::Id> {
        app.focus = app.focus_request.take().or(app.focus);
        app.focus
    }

    // The Git graph (#165).

    #[test]
    fn the_graph_is_pinned_folded_and_follows_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 3), ("blog", 2)]);
        let (shop, blog) = (app.projects[0].id, app.projects[1].id);
        wait(&mut app, "the first look", |a| a.projects.iter().all(|p| p.has_loaded));
        assert!(!app.shown_regions().contains(&Region::Graph), "until it is asked for");
        assert_eq!(app.drawn_regions(), Region::USUAL);

        app.toggle_graph();
        assert!(app.graph_docked() && app.graph_is_open());
        assert_eq!(app.focus_request, None, "the keyboard stays where it is");
        wait(&mut app, "shop's commits", |a| subjects(a) == ["shop 3", "shop 2", "shop 1"]);

        app.selected = Some(blog);
        frame(&mut app);
        assert_eq!(app.git_graph.project, Some(blog));
        assert!(!subjects(&app).iter().any(|s| s.starts_with("shop")), "never the other project's");
        wait(&mut app, "blog's commits", |a| subjects(a) == ["blog 2", "blog 1"]);

        // Folded it keeps its row and nothing else, and unfolds as tall as it was.
        app.drag_graph(410.0, 300.0, 120.0);
        app.set_graph_folded(true);
        frame(&mut app);
        assert!(app.graph_docked() && !app.graph_is_open());
        assert_eq!(app.layout_shape().rect(Region::Graph).unwrap().h, layout::VIEWER_HEADER);
        app.selected = Some(shop);
        frame(&mut app);
        assert_eq!(app.git_graph.project, Some(blog), "nothing is read for a folded graph");
        app.toggle_git_graph();
        assert!(app.graph_is_open(), "its shortcut opens it, in its place");
        assert_eq!(app.popup, None);
        assert_eq!(focused(&mut app), Some(ids::graph()));
        assert_eq!(app.layout_shape().rect(Region::Graph).unwrap().h, 410.0);
        wait(&mut app, "shop's commits again", |a| subjects(a) == ["shop 3", "shop 2", "shop 1"]);

        // Dragged to little more than its row it folds too, and keeps the height it had before.
        for height in [300.0, 180.0, 60.0] {
            app.drag_graph(height, 410.0, 120.0);
        }
        assert!(app.graph_folded());
        assert_eq!(app.settings.sizes.graph_height, 410.0);
        app.drag_graph(60.0, layout::VIEWER_HEADER, 120.0);
        assert_eq!(app.settings.sizes.graph_height, 410.0);
        app.drag_graph(200.0, layout::VIEWER_HEADER, 120.0);
        assert!(!app.graph_folded());
        assert_eq!(app.settings.sizes.graph_height, 200.0);

        app.toggle_graph();
        assert!(!app.graph_docked());
        app.toggle_git_graph();
        assert_eq!(app.popup, Some(Popup::GitGraph), "it drops down again");

        // From there the pin docks it, with what it shows.
        wait(&mut app, "the dropdown's commits", |a| subjects(a).len() == 3 && !a.git_graph.is_loading);
        app.toggle_graph();
        frame(&mut app);
        assert_eq!(app.popup, None);
        assert!(app.graph_is_open());
        assert_eq!((subjects(&app).len(), app.git_graph.is_loading), (3, false), "not read again");
        assert_eq!(focused(&mut app), Some(ids::graph()));
        app.remember_parts();
        assert!(app.settings.graph_visible, "there the next time, too");
    }

    /// Alone or with nothing below it, there is nothing to fold it for.
    #[test]
    fn a_graph_with_nothing_under_it_does_not_fold() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 1)]);
        app.toggle_graph();
        app.set_graph_folded(true);
        assert!(app.graph_folded());
        app.show_alone(Region::Graph);
        assert_eq!(app.shown_regions(), [Region::Graph]);
        assert!(!app.graph_folded() && !app.can_fold_graph());
        app.show_alone(Region::Graph);
        assert_eq!(app.shown_regions(), [Region::Sidebar, Region::List, Region::Viewer, Region::Graph], "back to what showed before");
        assert!(app.graph_folded());
        // The diff alone leaves out the graph, and brings it back.
        app.toggle_maximize_viewer();
        assert_eq!(app.shown_regions(), [Region::Viewer]);
        app.toggle_maximize_viewer();
        assert!(app.graph_docked());
        // Alone from the start: what comes back is the usual parts.
        app.panels_before_maximize = None;
        app.apply(&[Region::Viewer]);
        app.toggle_maximize_viewer();
        assert!(!app.graph_docked() && app.sidebar_visible && app.list_visible);
    }

    /// Out of the graph with the keyboard: hidden, folded, or with Escape.
    #[test]
    fn the_keyboard_leaves_a_graph_that_goes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 1)]);
        app.toggle_graph();
        for id in [ids::graph(), ids::graph_branches(), ids::graph_search(), ids::graph_files()] {
            app.focus = Some(id);
            assert_eq!(app.keyboard_region(), Some(Region::Graph));
        }
        app.leave_graph();
        assert_eq!(focused(&mut app), Some(ids::list()));
        app.focus_docked_graph();
        assert_eq!(focused(&mut app), Some(ids::graph()));
        // Its shortcut, with the keyboard in it, folds it.
        app.toggle_git_graph();
        assert!(app.graph_folded());
        assert_eq!(focused(&mut app), Some(ids::list()));
        app.toggle_git_graph();
        assert!(app.graph_is_open());
        assert_eq!(focused(&mut app), Some(ids::graph()));
        app.toggle_graph();
        assert_ne!(focused(&mut app), Some(ids::graph()));
        // In the dropdown the keyboard is over the window, in none of its parts.
        app.toggle_git_graph();
        assert_eq!(focused(&mut app), Some(ids::graph()));
        assert_eq!(app.keyboard_region(), None);
    }

    /// A commit made elsewhere, in a terminal say, comes on top; what is picked stays picked.
    #[test]
    fn a_docked_graph_shows_new_commits_and_keeps_what_is_picked() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 3)]);
        let root = dir.path().join("shop");
        app.projects[0].start_watching();
        wait(&mut app, "the first look", |a| a.projects[0].has_loaded && a.projects[0].is_watched());
        app.toggle_graph();
        wait(&mut app, "shop's commits", |a| subjects(a).len() == 3 && !a.git_graph.refs.is_empty() && !a.git_graph.is_loading);
        let second = app.git_graph.rows[1].commit.hash.clone();
        app.git_graph.selected_commit_id = Some(second.clone());

        git(&root, &["commit", "-q", "--allow-empty", "-m", "shop 4"]);
        wait(&mut app, "the new commit", |a| subjects(a).first().is_some_and(|s| s == "shop 4"));
        assert_eq!(subjects(&app).len(), 4);
        assert_eq!(app.git_graph.selected_commit_id.as_deref(), Some(second.as_str()));

        // A commit checked out moves no branch.
        git(&root, &["checkout", "-q", "--detach", &second]);
        wait(&mut app, "HEAD on the commit", |a| a.git_graph.rows.iter().any(|r| r.commit.hash == second && r.commit.refs.iter().any(|r| r == "HEAD")));

        // The one picked is gone: the one HEAD is at takes its place.
        git(&root, &["checkout", "-q", "main"]);
        wait(&mut app, "main again", |a| a.git_graph.rows.first().is_some_and(|r| r.commit.refs.iter().any(|r| r.starts_with("HEAD -> "))));
        app.git_graph.selected_commit_id = Some(app.git_graph.rows[0].commit.hash.clone());
        git(&root, &["commit", "-q", "--amend", "--allow-empty", "-m", "shop 4, said better"]);
        wait(&mut app, "the amended commit", |a| subjects(a).first().is_some_and(|s| s == "shop 4, said better"));
        assert_eq!(subjects(&app).len(), 4);
        assert_eq!(app.git_graph.selected_commit_id, Some(app.git_graph.rows[0].commit.hash.clone()));
    }

    /// A change that comes while the commits are being read is not lost: they are read once more.
    #[test]
    fn a_change_while_the_graph_is_read_is_not_missed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 3)]);
        app.toggle_graph();
        wait(&mut app, "shop's commits", |a| subjects(a).len() == 3 && !a.git_graph.is_loading);
        app.reload_git_graph();
        assert!(app.git_graph.is_loading);
        app.refresh_graph_if_moved();
        git(&dir.path().join("shop"), &["commit", "-q", "--allow-empty", "-m", "shop 4"]);
        wait(&mut app, "the new commit", |a| subjects(a).first().is_some_and(|s| s == "shop 4"));
    }

    // The file tree as a tab (#167).

    #[test]
    fn the_file_tree_moves_between_the_sidebar_and_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 1)]);
        let shop = app.projects[0].id;
        wait(&mut app, "the first look", |a| a.projects[0].has_loaded);
        assert!(app.tree_shows() && !app.shows_files_tab(shop));
        assert_eq!(app.tab_on_top(shop), Some(ProjectTab::Changes));

        app.set_tree_in_list(true);
        assert!(app.shows_files_tab(shop) && app.tree_shows(), "it shows where it went");
        assert_eq!(app.tab_on_top(shop), None);
        app.focus = Some(ids::tree());
        assert_eq!(app.keyboard_region(), Some(Region::List));
        app.set_tab(ProjectTab::Changes);
        assert!(!app.shows_files_tab(shop) && !app.tree_shows());
        assert_eq!(app.tab_on_top(shop), Some(ProjectTab::Changes));

        // Alt+1 brings it up, also with the list hidden, and pressed in it hides the list.
        app.list_visible = false;
        assert!(!app.tree_shows());
        app.toggle_file_tree();
        assert!(app.list_visible && app.shows_files_tab(shop));
        assert_eq!(focused(&mut app), Some(ids::tree()));
        app.toggle_file_tree();
        assert!(!app.list_visible && app.sidebar_visible);
        // The list's own way back brings back what it showed.
        app.focus_list();
        assert!(app.tree_shows());
        assert_eq!(focused(&mut app), Some(ids::tree()));

        // Whatever brings the Log or Changes up puts it away, the tab under it too.
        app.toggle_tab(ProjectTab::Changes);
        assert!(app.list_visible && !app.shows_files_tab(shop));
        app.focus_tree();
        app.show_folder_history("docs", shop);
        assert_eq!(app.tab_on_top(shop), Some(ProjectTab::Log));
        // With the sidebar hidden, too: the tab is no part of it.
        app.focus_tree();
        app.sidebar_visible = false;
        assert!(app.tree_shows());

        app.set_tree_in_list(false);
        assert!(app.sidebar_visible && app.tree_shows() && !app.shows_files_tab(shop));
    }

    /// The viewer goes from a file picked in the tree to what the tab picked shows, though the tab under it was that one.
    #[test]
    fn leaving_the_files_tab_shows_the_lists_own_file_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), &[("shop", 1)]);
        let shop = app.projects[0].id;
        let root = dir.path().join("shop");
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "a.txt"]);
        git(&root, &["commit", "-q", "-m", "Add a", "--", "a.txt"]);
        app.projects[0].refresh();
        wait(&mut app, "the changes", |a| a.projects[0].changes().iter().map(|c| c.path.as_str()).collect::<Vec<_>>() == ["notes.md"]);
        let shown = |a: &App| a.viewer.request.as_ref().map(|r| r.path.clone());
        app.set_tree_in_list(true);
        app.browse("a.txt".into(), shop, None);
        assert_eq!(shown(&app).as_deref(), Some("a.txt"));
        app.set_tab(ProjectTab::Changes);
        assert_eq!(app.projects[0].browsed_path, None);
        for _ in 0..1000 {
            frame(&mut app);
            app.sync_viewer();
            if shown(&app).as_deref() == Some("notes.md") {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the viewer still shows {:?}", shown(&app));
    }
}
