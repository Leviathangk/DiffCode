//! Several rows of the projects' list picked at once (#121), to remove them together: Ctrl+click adds a row or takes it
//! out again, Shift+click takes every row from the last one clicked.

use std::collections::HashSet;

use super::dialog::{DialogItem, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{project_tree, App};
use crate::core::lang::l;
use crate::core::lf;
use crate::icons::Icon;
use crate::input::Modifiers;

/// The rows picked, by their keys (`App::line_key`). Nothing is picked while there is only the row on screen: that one
/// is the project (or group) selected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectPicks {
    /// Two rows or more, or none.
    keys: HashSet<String>,
    /// Where a Shift+click starts: the row Ctrl+clicked last; without one, the row on screen.
    anchor: Option<String>,
}

impl ProjectPicks {
    /// The rows picked among those the list shows: one folded away or left out by a search doesn't count.
    pub fn picked(&self, shown: &[String]) -> HashSet<String> {
        let visible: HashSet<String> = shown.iter().filter(|k| self.keys.contains(*k)).cloned().collect();
        if visible.len() > 1 { visible } else { HashSet::new() }
    }

    /// Ctrl+click on `key`, with the row of `current` on screen. Returns the one row left when the others are taken out,
    /// for it to come on screen.
    pub fn toggle(&mut self, key: &str, current: Option<&str>, shown: &[String]) -> Option<String> {
        let mut all = self.picked(shown);
        if all.is_empty() {
            all.extend(current.filter(|c| shown.iter().any(|k| k == c)).map(str::to_string));
        }
        if !all.remove(key) {
            all.insert(key.to_string());
        }
        self.anchor = Some(key.to_string());
        let single = if all.len() == 1 { all.iter().next().cloned() } else { None };
        self.keys = if all.len() > 1 { all } else { HashSet::new() };
        single
    }

    /// Shift+click on `key`: every row from the anchor to it. Returns it when that is no other row.
    pub fn extend(&mut self, key: &str, current: Option<&str>, shown: &[String]) -> Option<String> {
        let place = |k: &str| shown.iter().position(|s| s == k);
        let start = [self.anchor.as_deref(), current].into_iter().flatten().find(|k| place(k).is_some()).unwrap_or(key).to_string();
        let (Some(a), Some(b)) = (place(&start), place(key)) else { return None };
        let range: HashSet<String> = shown[a.min(b)..=a.max(b)].iter().cloned().collect();
        self.anchor = Some(start);
        let single = (range.len() == 1).then(|| key.to_string());
        self.keys = if range.len() > 1 { range } else { HashSet::new() };
        single
    }

    /// Whether rows are picked together, more than the one on screen.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        *self = ProjectPicks::default();
    }
}

impl App {
    /// A click on a row of the projects' list, whose rows are `shown` (their keys, top to bottom).
    pub fn click_project_row(&mut self, key: &str, shown: &[String], mods: Modifiers) {
        let current = match self.group_in_view() {
            Some(folder) => Some(project_tree::key(&folder)),
            None => self.current_project().map(|p| project_tree::key(&p.url)),
        };
        let single = if mods.ctrl {
            let single = self.project_picks.toggle(key, current.as_deref(), shown);
            // The row on screen is the only one left: it already is.
            if single == current {
                return;
            }
            single
        } else if mods.shift {
            self.project_picks.extend(key, current.as_deref(), shown)
        } else {
            Some(key.to_string())
        };
        let Some(single) = single else { return };
        if let Some(folder) = self.settings.groups.iter().find(|g| project_tree::key(g) == single).cloned() {
            self.select_group(folder);
        } else if let Some(id) = self.projects.iter().find(|p| project_tree::key(&p.url) == single).map(|p| p.id) {
            self.select(id);
        }
    }

    /// The projects the rows `keys` stand for, to take out of the list: a group's, every one under it. Not the worktrees
    /// git lists: those follow their repository, as when one project is removed.
    pub fn removable_projects(&self, keys: &HashSet<String>) -> Vec<ProjectId> {
        let grouped: HashSet<ProjectId> =
            self.settings.groups.iter().filter(|g| keys.contains(&project_tree::key(g))).flat_map(|g| self.group_projects(g)).collect();
        self.projects.iter().filter(|p| !p.is_derived && (grouped.contains(&p.id) || keys.contains(&project_tree::key(&p.url)))).map(|p| p.id).collect()
    }

    /// Takes the rows picked out of the list, once confirmed. Nothing on disk changes.
    pub fn remove_picked_projects(&mut self, keys: HashSet<String>) {
        let gone = self.removable_projects(&keys);
        let n = gone.len();
        if n == 0 {
            return;
        }
        let title = if n == 1 {
            l("Remove 1 project from DiffCode?", "从 DiffCode 中移除 1 个项目？")
        } else {
            lf!("Remove {n} projects from DiffCode?", "从 DiffCode 中移除 {n} 个项目？")
        };
        let mut request = DialogRequest::new(DialogStyle::Destructive, Icon::Folder, title, l("Remove", "移除"))
            .message(l("Only the list changes: the folders and their files stay as they are.", "只是从列表中移除：文件夹和其中的文件都不会改动。"));
        request.items = gone
            .iter()
            .take(8)
            .filter_map(|id| self.project(*id))
            .map(|p| DialogItem { title: p.name.clone(), detail: crate::core::ssh::display(&p.url), icon: Some(Icon::Folder), ..Default::default() })
            .collect();
        request.hidden_count = n.saturating_sub(8);
        self.ask(request.confirm(move |app| app.remove_projects(&gone, &keys)));
    }

    /// Takes projects out of the list together, and the groups among `keys`. What was on screen gives way once, to a
    /// project that stays.
    fn remove_projects(&mut self, gone: &[ProjectId], keys: &HashSet<String>) {
        self.project_picks.clear();
        let stays: Vec<ProjectId> = self
            .projects
            .iter()
            .filter(|p| !gone.contains(&p.id) && !(p.is_derived && p.worktree_of.is_some_and(|o| gone.contains(&o))))
            .map(|p| p.id)
            .collect();
        if self.selected.is_some_and(|id| !stays.contains(&id)) {
            self.selected = stays.first().copied();
            self.sync_viewer();
        }
        for id in gone {
            if self.project(*id).is_some() {
                self.remove_project(*id);
            }
        }
        let groups: Vec<_> = self.settings.groups.iter().filter(|g| keys.contains(&project_tree::key(g))).cloned().collect();
        for folder in groups {
            self.ungroup(folder);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn ctrl_click_adds_rows_to_the_one_on_screen_and_takes_them_out_again() {
        let shown = keys(&["a", "b", "c", "d"]);
        let mut picks = ProjectPicks::default();
        assert_eq!(picks.toggle("c", Some("a"), &shown), None);
        assert_eq!(picks.picked(&shown), set(&["a", "c"]));
        picks.toggle("d", Some("a"), &shown);
        // The row on screen can be taken out; with one row left, that one is to come on screen.
        assert_eq!(picks.toggle("a", Some("a"), &shown), None);
        assert_eq!(picks.picked(&shown), set(&["c", "d"]));
        assert_eq!(picks.toggle("d", Some("a"), &shown), Some("c".into()));
        assert!(picks.picked(&shown).is_empty());
        // On the only row, it stays.
        assert_eq!(picks.toggle("a", Some("a"), &shown), None);
        assert!(picks.picked(&shown).is_empty());
    }

    #[test]
    fn shift_click_takes_every_row_between() {
        let shown = keys(&["a", "b", "c", "d", "e"]);
        let mut picks = ProjectPicks::default();
        // From the row on screen, either way; a second one starts from the same row.
        picks.extend("d", Some("b"), &shown);
        assert_eq!(picks.picked(&shown), set(&["b", "c", "d"]));
        picks.extend("a", Some("b"), &shown);
        assert_eq!(picks.picked(&shown), set(&["a", "b"]));
        // From the row Ctrl+clicked last.
        picks.clear();
        picks.toggle("d", Some("a"), &shown);
        picks.extend("e", Some("a"), &shown);
        assert_eq!(picks.picked(&shown), set(&["d", "e"]));
        // The row it starts from alone, and one the list does not show.
        assert_eq!(picks.extend("d", Some("a"), &shown), Some("d".into()));
        assert_eq!(picks.extend("gone", Some("a"), &shown), None);
    }

    #[test]
    fn rows_out_of_sight_are_not_picked() {
        let mut picks = ProjectPicks::default();
        picks.extend("c", Some("a"), &keys(&["a", "b", "c"]));
        assert_eq!(picks.picked(&keys(&["a", "c"])), set(&["a", "c"]), "b was folded away");
        assert!(picks.picked(&keys(&["a"])).is_empty());
    }

    /// Taken out of the list, a repository is not brought back by the refresh of the group or the project it is in,
    /// which lists what it finds there (#121); adding the folder again does.
    #[test]
    fn a_repository_taken_out_stays_out_until_it_is_added_again() {
        let dir = tempfile::tempdir().unwrap();
        // Git names a repository by its real path; on Windows without the `\\?\` that `canonicalize` puts in front.
        let root = std::path::PathBuf::from(dir.path().canonicalize().unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string());
        let work = root.join("work");
        let make = |name: &str| {
            std::fs::create_dir_all(work.join(name)).unwrap();
            crate::core::git::run(&work.join(name), ["init", "-q"]).unwrap();
        };
        for name in ["shop", "shop/plugin", "billing"] {
            make(name);
        }
        let file = root.join("settings.ini");
        let mut app = App::new(Settings::load(&file));
        let listed = |app: &App| {
            let folder = project_tree::key(&work) + "/";
            let mut names: Vec<String> = app.projects.iter().map(|p| project_tree::key(&p.url).replacen(&folder, "", 1)).collect();
            names.sort();
            names.join(" ")
        };
        let settle = |app: &mut App| {
            for _ in crate::patience() {
                crate::app::Jobs::run(app, |a| &mut a.jobs);
                if !app.jobs.busy() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still at work");
        };
        let id = |app: &App, name: &str| app.projects.iter().find(|p| project_tree::key(&p.url) == project_tree::key(&work.join(name))).unwrap().id;
        app.add_projects(vec![work.clone()]);
        settle(&mut app);
        assert_eq!(listed(&app), "billing shop shop/plugin");

        let (billing, plugin) = (id(&app, "billing"), id(&app, "shop/plugin"));
        app.remove_project(billing);
        app.remove_project(plugin);
        make("docs");
        app.refresh_group(work.clone());
        settle(&mut app);
        let shop = id(&app, "shop");
        app.refresh_and_discover(shop);
        settle(&mut app);
        assert_eq!(listed(&app), "docs shop", "only the new one is listed");
        // After a restart as well.
        assert_eq!(Settings::load(&file).removed.len(), 2);

        app.add_projects(vec![work.clone()]);
        settle(&mut app);
        assert_eq!(listed(&app), "billing docs shop shop/plugin");
        assert!(app.settings.removed.is_empty());

        // With all of the group gone there is nothing to remember.
        for name in ["billing", "docs", "shop/plugin", "shop"] {
            let id = id(&app, name);
            app.remove_project(id);
        }
        assert!(app.settings.groups.is_empty() && app.settings.removed.is_empty());
    }

    #[test]
    fn the_rows_picked_leave_the_list_together_once_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let names = ["shop", "billing", "tools/cli", "tools/linter", "docs", "docs-feat"];
        for name in names {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let mut app = App::new(Settings::load(&root.join("settings.ini")));
        app.projects = names.iter().enumerate().map(|(i, n)| Project::new(i as u64 + 1, root.join(n))).collect();
        app.next_project_id = 7;
        app.settings.groups = vec![root.join("tools")];
        // A worktree git lists: not removed by itself, it goes with its repository.
        app.projects[5].worktree_of = Some(5);
        app.projects[5].is_derived = true;
        app.select(1);
        let shown: Vec<String> = app.visible_project_lines().iter().map(|line| app.line_key(line)).collect();
        assert_eq!(shown.len(), 7, "the group has a row of its own");
        let key = |name: &str| project_tree::key(&root.join(name));

        app.click_project_row(&key("tools"), &shown, Modifiers::CTRL);
        app.click_project_row(&key("docs-feat"), &shown, Modifiers::CTRL);
        assert_eq!(app.selected, Some(1), "picking rows leaves what is on screen");
        assert_eq!(app.removable_projects(&app.project_picks.picked(&shown)), vec![1, 3, 4]);
        // A plain click goes back to one.
        app.click_project_row(&key("billing"), &shown, Modifiers::NONE);
        assert!(app.project_picks.picked(&shown).is_empty());
        assert_eq!(app.selected, Some(2));

        app.click_project_row(&key("tools"), &shown, Modifiers::SHIFT);
        app.click_project_row(&key("docs"), &shown, Modifiers::CTRL);
        let picked = app.project_picks.picked(&shown);
        assert_eq!(app.removable_projects(&picked), vec![2, 3, 4, 5]);
        app.remove_picked_projects(picked);
        assert_eq!(app.projects.len(), 6, "nothing goes before the question is answered");
        app.answer_dialog(true);
        assert_eq!(app.projects.iter().map(|p| p.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(app.selected, Some(1));
        assert!(app.settings.groups.is_empty());
        assert!(root.join("tools/cli").is_dir() && root.join("docs").is_dir(), "the folders stay");
    }
}
