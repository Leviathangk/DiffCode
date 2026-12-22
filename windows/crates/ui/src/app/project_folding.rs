//! The projects' list folded while searching, all at once, and typed into (#132).

use super::project::ProjectId;
use super::{ids, project_tree, App};
use crate::input::Event;
use std::collections::HashSet;
use std::path::PathBuf;

impl App {
    /// Whether the list shows what a search found, folded as the search folds it: the sidebar's, or with the projects
    /// as tabs the list of all of them dropped down from the tab row.
    pub fn is_searching_projects(&self) -> bool {
        !self.project_query().is_empty()
    }

    /// Every row that can fold in the list as it is (a project with others under it, a group), folded or not: during
    /// a search, those of what it found.
    pub fn foldable_project_keys(&self) -> HashSet<String> {
        let lines = if self.is_searching_projects() {
            self.project_lines_matching_folded(&self.project_matches(&self.project_query()), &[])
        } else {
            let rows = project_tree::rows(&self.project_keys(), &self.project_owners(), &[]);
            project_tree::lines(&rows, &self.project_keys(), &self.group_keys(), &[])
        };
        project_tree::foldable_keys(&lines, &self.project_keys(), &self.group_keys())
    }

    /// Whether anything in the list can fold, searched for or not: then its header has Expand All and Collapse All.
    pub fn has_folding_projects(&self) -> bool {
        self.project_lines().iter().any(|line| match line {
            project_tree::Line::Project(r) => r.has_children,
            project_tree::Line::Group { .. } => true,
        })
    }

    /// What is folded now: during a search, what it folded.
    fn folded_keys(&self) -> HashSet<String> {
        if self.is_searching_projects() {
            self.search_collapsed.iter().cloned().collect()
        } else {
            self.collapsed_keys().into_iter().collect()
        }
    }

    /// Whether Expand All, or Collapse All, would change anything.
    pub fn can_expand_all_projects(&self) -> bool {
        !self.foldable_project_keys().is_disjoint(&self.folded_keys())
    }

    pub fn can_collapse_all_projects(&self) -> bool {
        !self.foldable_project_keys().is_subset(&self.folded_keys())
    }

    /// Opens every row of the list; during a search, every row of what it found.
    pub fn expand_all_projects(&mut self) {
        let keys = self.foldable_project_keys();
        if self.is_searching_projects() {
            self.search_collapsed.retain(|k| !keys.contains(k));
            return;
        }
        if !self.can_expand_all_projects() {
            return;
        }
        self.settings.collapsed.retain(|c| !keys.contains(&project_tree::key(c)));
        self.update_dormancy();
        self.persist_projects();
    }

    /// Folds every row of the list, the ones inside others too; during a search, those of what it found. A project
    /// that goes out of sight with it gives the selection to the one at the top of it, as folding one row does.
    pub fn collapse_all_projects(&mut self) {
        let keys = self.foldable_project_keys();
        if let Some(index) = self.selected.and_then(|s| self.projects.iter().position(|p| p.id == s)) {
            if let Some(top) = project_tree::ancestors(index, &self.project_parents()).last().copied() {
                if keys.contains(&project_tree::key(&self.projects[top].url)) {
                    let id = self.projects[top].id;
                    self.select(id);
                }
            }
        }
        if self.is_searching_projects() {
            for key in keys {
                if !self.search_collapsed.contains(&key) {
                    self.search_collapsed.push(key);
                }
            }
            return;
        }
        if !self.can_collapse_all_projects() {
            return;
        }
        let folded: HashSet<String> = self.collapsed_keys().into_iter().collect();
        // Kept by their paths, as one folded by hand is.
        let mut paths: Vec<PathBuf> = self.projects.iter().map(|p| p.url.clone()).collect();
        paths.extend(self.settings.groups.iter().cloned());
        for path in paths {
            let key = project_tree::key(&path);
            if keys.contains(&key) && !folded.contains(&key) && !self.settings.collapsed.iter().any(|c| project_tree::key(c) == key) {
                self.settings.collapsed.push(path);
            }
        }
        self.update_dormancy();
        self.persist_projects();
    }

    /// The project just folded during a search takes the selection when it was inside it.
    pub(super) fn select_if_folded_into(&mut self, id: ProjectId) {
        let Some(index) = self.projects.iter().position(|p| p.id == id) else { return };
        let under = project_tree::descendants(index, &self.project_parents());
        if under.iter().any(|i| Some(self.projects[*i].id) == self.selected) {
            self.select(id);
        }
    }

    /// Up or Down in the projects' list: the project above or below the selected one among those shown (groups are
    /// passed over: they have their own view, opened by a click).
    pub fn step_project_row(&mut self, delta: isize) {
        let lines = if self.is_searching_projects() {
            self.project_lines_matching(&self.project_matches(&self.project_query()))
        } else {
            self.visible_project_lines()
        };
        let shown: Vec<ProjectId> = lines
            .iter()
            .filter_map(|line| match line {
                project_tree::Line::Project(r) => Some(self.projects[r.index].id),
                project_tree::Line::Group { .. } => None,
            })
            .collect();
        if shown.is_empty() {
            return;
        }
        let in_group = self.selected_group.is_some();
        let next = match shown.iter().position(|id| Some(*id) == self.selected).filter(|_| !in_group) {
            Some(at) => (at as isize + delta).clamp(0, shown.len() as isize - 1) as usize,
            None if delta > 0 => 0,
            None => shown.len() - 1,
        };
        if Some(shown[next]) != self.selected || in_group {
            self.select(shown[next]);
        }
    }

    /// Search Projects… (#155): the search over the list, with the keyboard in it. One already open keeps what was typed.
    /// Where the projects are tabs or pictures, it is the list of all of them that is searched.
    pub fn search_projects(&mut self) {
        if self.has_project_tabs() {
            // It hangs from its button, which opens it as it is drawn.
            self.tabs.opens_list = self.tabs.list.is_none();
        } else {
            // The terminals over the whole window would hide it.
            self.leave_maximized_terminal();
            self.sidebar_visible = true;
            self.project_search_from_list = false;
            self.project_search.get_or_insert_with(Default::default);
        }
        self.focus_request = Some(ids::project_search());
    }

    /// Text typed in the projects' list, or an input method starting to compose there: the search opens with it
    /// typed in, and takes the keyboard (#132). False for what does not start a search.
    pub fn type_into_project_search(&mut self, event: &Event) -> bool {
        match event {
            Event::Text(text) if project_tree::opens_search(text) => {}
            Event::Preedit { text, .. } if !text.is_empty() => {}
            _ => return false,
        }
        let field = self.project_search.get_or_insert_with(Default::default);
        // Typed after what is there already.
        field.caret = field.text.len();
        field.anchor = field.caret;
        field.handle(event, &mut NoClipboard);
        self.search_collapsed.clear();
        self.project_search_from_list = true;
        self.focus_request = Some(ids::project_search());
        true
    }
}

/// Typing and composing never reach the clipboard.
struct NoClipboard;

impl crate::text_field::Clipboard for NoClipboard {
    fn get(&mut self) -> Option<String> {
        None
    }
    fn set(&mut self, _: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;

    fn app_with(dir: &std::path::Path) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        let paths = ["w/ws", "w/ws/api", "w/ws/api/core", "g/a", "g/b", "w/other"];
        app.projects = paths.iter().enumerate().map(|(i, p)| Project::new(i as ProjectId + 1, dir.join(p))).collect();
        app.next_project_id = paths.len() as ProjectId + 1;
        app.settings.groups = vec![dir.join("g")];
        app
    }

    /// The list as it shows, a group in brackets, by the paths under `dir`.
    fn lines(app: &App, dir: &std::path::Path) -> Vec<String> {
        let lines = if app.is_searching_projects() {
            app.project_lines_matching(&app.project_matches(&app.project_query()))
        } else {
            app.project_lines()
        };
        let name = |path: &std::path::Path| path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
        lines
            .iter()
            .map(|line| match line {
                project_tree::Line::Group { index, .. } => format!("[{}]", name(&app.settings.groups[*index])),
                project_tree::Line::Project(r) => format!("{}{}", "  ".repeat(r.depth), name(&app.projects[r.index].url)),
            })
            .collect()
    }

    fn search(app: &mut App, query: &str) {
        app.project_search = Some(crate::text_field::TextField::with_text(query));
        app.search_collapsed.clear();
    }

    /// Collapse All folds every row that can, inside others too, and Expand All opens them; during a search they act
    /// on what it found only, and the list's own folding is there again once the search ends.
    #[test]
    fn expand_and_collapse_all_and_the_search_folds_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut app = app_with(dir);
        let key = |p: &str| project_tree::key(&dir.join(p));
        assert!(app.has_folding_projects());
        assert_eq!(app.foldable_project_keys(), HashSet::from([key("w/ws"), key("w/ws/api"), key("g")]));
        assert!(!app.can_expand_all_projects());
        assert!(app.can_collapse_all_projects());

        app.selected = Some(3);
        app.collapse_all_projects();
        assert_eq!(app.selected, Some(1), "the selection goes to the row it was folded into");
        assert_eq!(lines(&app, dir), ["w/ws", "[g]", "w/other"]);
        assert!(!app.can_collapse_all_projects());

        // A search shows what it finds, folded or not, with its arrows; folding during it is for it alone.
        search(&mut app, "core");
        assert_eq!(lines(&app, dir), ["w/ws", "  w/ws/api", "    w/ws/api/core"]);
        assert!(!app.is_collapsed(2));
        assert_eq!(app.foldable_project_keys(), HashSet::from([key("w/ws"), key("w/ws/api")]), "the group has nothing found");
        app.toggle_collapsed(2);
        assert_eq!(lines(&app, dir), ["w/ws", "  w/ws/api"]);
        assert_eq!(app.search_collapsed, [key("w/ws/api")]);
        assert_eq!(app.settings.collapsed.len(), 3, "the list's own folding is left alone");
        app.expand_all_projects();
        assert_eq!(lines(&app, dir), ["w/ws", "  w/ws/api", "    w/ws/api/core"]);
        app.collapse_all_projects();
        assert_eq!(lines(&app, dir), ["w/ws"]);
        // A group folds during a search too.
        search(&mut app, "b");
        assert_eq!(lines(&app, dir), ["[g]", "  g/b"]);
        app.toggle_group_collapsed(dir.join("g"));
        assert_eq!(lines(&app, dir), ["[g]"]);
        assert_eq!(app.settings.collapsed.len(), 3);

        app.end_project_search();
        assert!(app.search_collapsed.is_empty());
        assert_eq!(lines(&app, dir), ["w/ws", "[g]", "w/other"]);
        app.expand_all_projects();
        assert!(app.settings.collapsed.is_empty());
        assert_eq!(lines(&app, dir), ["w/ws", "  w/ws/api", "    w/ws/api/core", "[g]", "  g/a", "  g/b", "w/other"]);
    }

    /// Text typed in the list opens the search with it in and gives it the keyboard; an input method's composition
    /// goes to the field as it is. Up and Down move through the rows.
    #[test]
    fn typing_in_the_list_opens_its_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path());
        app.selected = Some(1);
        app.step_project_row(1);
        assert_eq!(app.selected, Some(2), "Down: the next row");
        app.step_project_row(-1);
        assert_eq!(app.selected, Some(1));

        assert!(!app.type_into_project_search(&Event::Text(" ".into())));
        assert!(!app.type_into_project_search(&Event::Preedit { text: String::new(), caret: None }));
        assert!(app.project_search.is_none());
        assert!(app.type_into_project_search(&Event::Text("c".into())));
        assert_eq!(app.project_query(), "c");
        assert!(app.project_search_from_list);
        assert_eq!(app.focus_request, Some(ids::project_search()));
        // Typed after what is there.
        assert!(app.type_into_project_search(&Event::Text("o".into())));
        assert_eq!(app.project_query(), "co");

        app.end_project_search();
        assert!(app.type_into_project_search(&Event::Preedit { text: "ni".into(), caret: Some(2) }));
        let field = app.project_search.as_ref().unwrap();
        assert!(field.is_composing());
        assert_eq!(field.text, "", "not the text until the input method commits it");
    }

    /// The command of a key of the user's own (#155): it opens the search, or goes back to one already open with what was
    /// typed; the projects as pictures are searched in the list of all of them.
    #[test]
    fn a_command_opens_the_search_and_keeps_what_was_typed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path());
        let command = crate::app::commands::default_commands(&app).into_iter().find(|c| c.id == "nav.searchProjects").unwrap();
        assert!(command.shortcut.is_none(), "no key until the user gives it one");
        app.sidebar_visible = false;
        (command.action)(&mut app);
        assert!(app.sidebar_visible, "the search is in the sidebar");
        assert_eq!(app.project_search.as_ref().map(|f| f.text.as_str()), Some(""));
        assert_eq!(app.focus_request, Some(ids::project_search()));

        search(&mut app, "core");
        app.project_search_from_list = true;
        app.focus_request = None;
        (command.action)(&mut app);
        assert_eq!(app.project_query(), "core");
        assert_eq!(app.focus_request, Some(ids::project_search()));
        assert!(!app.project_search_from_list, "Escape goes on to the changes, not to the list");
        app.end_project_search();

        app.settings.project_place = crate::app::settings::ProjectPlace::Rail;
        app.sidebar_visible = false;
        (command.action)(&mut app);
        assert!(app.tabs.opens_list, "its button opens the list as it is drawn");
        assert!(!app.sidebar_visible && app.project_search.is_none());
        // Open already: it stays, with the keyboard back in its field.
        app.tabs = crate::app::project_tabs::TabsState { list: Some(crate::geom::Rect::default()), ..Default::default() };
        (command.action)(&mut app);
        assert!(app.tabs.list.is_some() && !app.tabs.opens_list);
    }
}
