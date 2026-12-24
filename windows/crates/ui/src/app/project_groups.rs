//! Groups of the user's own in the projects' list (#180): made for the projects picked, with a name, beside those that
//! are folders (#32). A project goes in or out by its right-click menu or by a drag. A group is where the first of its
//! projects is, and goes with the last of them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::dialog::{DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{project_tree, App, MenuItem, ProjectDrag};
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::Point;
use crate::icons::Icon;

/// A name as it is kept: on one line, without the spaces around it.
fn one_line(text: &str) -> String {
    text.replace(['\r', '\n', '\t'], " ").trim().to_string()
}

fn folder_name(folder: &Path) -> String {
    folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| folder.display().to_string())
}

impl App {
    /// The list's groups. A window of one folder's repositories has none of the user's own.
    pub(super) fn groups(&self) -> project_tree::Groups<'_> {
        let chosen = self.is_main_window().then_some(&self.settings.project_groups);
        project_tree::Groups { keys: self.settings.groups.iter().map(|g| project_tree::key(g)).collect(), chosen }
    }

    /// What a group is called: the name the user gave it, or its folder's.
    pub fn group_name(&self, folder: &Path) -> String {
        self.settings.group_names.get(&project_tree::key(folder)).cloned().unwrap_or_else(|| folder_name(folder))
    }

    /// What a group's name shows under the pointer: where its folder is; one of the user's own has none.
    pub fn group_tip(&self, folder: &Path) -> String {
        if project_tree::is_own_group(&project_tree::key(folder)) { self.group_name(folder) } else { crate::core::ssh::display(folder) }
    }

    /// The projects a menu can put in a group, of `ids`, in the list's order: those at the top level or in a group. What is
    /// under another project goes where that one is, and a window of one folder's repositories has no groups to put them in.
    pub fn groupable_projects(&self, ids: &[ProjectId]) -> Vec<ProjectId> {
        if !self.is_main_window() {
            return Vec::new();
        }
        let parents = self.project_parents();
        let can = |id: ProjectId| self.projects.iter().position(|p| p.id == id).is_some_and(|i| parents[i].is_none() && !self.projects[i].is_derived);
        self.projects_as_listed().into_iter().filter(|id| ids.contains(id) && can(*id)).collect()
    }

    fn group_key_of(&self, id: ProjectId) -> Option<String> {
        self.groups().key_of(&project_tree::key(&self.project(id)?.url))
    }

    /// The menu's items about groups for these projects: into one of the user's, a new one, or out of theirs.
    pub fn group_items(&self, ids: &[ProjectId], at: Point) -> Vec<MenuItem> {
        let ids = self.groupable_projects(ids);
        if ids.is_empty() {
            return Vec::new();
        }
        let theirs: HashSet<Option<String>> = ids.iter().map(|id| self.group_key_of(*id)).collect();
        // The user's own groups, and the folders these are inside, to go back to; in the list's order.
        let homes: HashSet<usize> = ids.iter().filter_map(|id| self.groups().folder_of(&project_tree::key(&self.project(*id)?.url))).collect();
        let groups: Vec<PathBuf> = self
            .groups_as_listed()
            .into_iter()
            .filter(|g| project_tree::is_own_group(&project_tree::key(&self.settings.groups[*g])) || homes.contains(g))
            .map(|g| self.settings.groups[g].clone())
            .collect();
        if groups.is_empty() {
            return vec![MenuItem::new(l("Move to New Group…", "移到新分组…"), move |app| app.ask_new_group(ids))];
        }
        let grouped = theirs.iter().any(Option::is_some);
        let open = move |app: &mut App| {
            let mut items: Vec<MenuItem> = Vec::new();
            for folder in groups {
                let here = theirs.len() == 1 && theirs.contains(&Some(project_tree::key(&folder)));
                let ids = ids.clone();
                items.push(MenuItem::new(app.group_name(&folder), move |app: &mut App| app.move_to_group(&ids, &folder)).checked(here));
            }
            items.push(MenuItem::separator());
            let new = ids.clone();
            items.push(MenuItem::new(l("New Group…", "新分组…"), move |app: &mut App| app.ask_new_group(new)));
            if grouped {
                items.push(MenuItem::new(l("Take Out of Group", "移出分组"), move |app: &mut App| app.take_out_of_groups(&ids)));
            }
            app.open_menu(at, items);
        };
        vec![MenuItem::new(l("Move to Group", "移到分组"), open).shortcut("›")]
    }

    /// The groups in the order the list shows them, those of the user's own that nothing shows at the end: their projects
    /// are under others.
    fn groups_as_listed(&self) -> Vec<usize> {
        let mut listed: Vec<usize> = self
            .project_lines()
            .iter()
            .filter_map(|line| if let project_tree::Line::Group { index, .. } = line { Some(*index) } else { None })
            .collect();
        listed.extend((0..self.settings.groups.len()).filter(|g| !listed.contains(g)).collect::<Vec<_>>());
        listed
    }

    // Making and naming one.

    /// Asks for the name of a new group for these projects.
    pub fn ask_new_group(&mut self, ids: Vec<ProjectId>) {
        let Some(first) = ids.first().and_then(|id| self.project(*id)).map(|p| p.name.clone()) else { return };
        let n = ids.len();
        let message = if n == 1 {
            lf!("{first} goes in it. Drag other projects onto it, or use their right-click menu.", "{first} 会放进去。其他项目可以拖进来，也可以用右键菜单移进来。")
        } else {
            lf!("The {n} projects go in it. Drag others onto it, or use their right-click menu.", "选中的 {n} 个项目会放进去。其他项目可以拖进来，也可以用右键菜单移进来。")
        };
        let taken = self.names_of_own_groups(None);
        let request = DialogRequest::new(DialogStyle::Info, Icon::Folder, l("New group", "新建分组"), l("Create", "新建"))
            .message(message)
            .with_input(l("Name", "分组的名字"), "", move |text| own_name_problem(text, &taken))
            .answer(move |app, answer| {
                app.new_group(&answer.text, &ids);
            });
        self.ask(request);
    }

    fn names_of_own_groups(&self, except: Option<&str>) -> Vec<String> {
        self.settings.group_names.iter().filter(|(k, _)| project_tree::is_own_group(k) && Some(k.as_str()) != except).map(|(_, n)| n.clone()).collect()
    }

    /// A new group with these projects in it, where the first of them was.
    pub fn new_group(&mut self, name: &str, ids: &[ProjectId]) -> Option<PathBuf> {
        let name = one_line(name);
        self.tidy_projects();
        let ids = self.groupable_projects(ids);
        let first = *ids.first()?;
        if name.is_empty() {
            return None;
        }
        let mut serial = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let key = loop {
            let key = format!("{}{serial:x}", project_tree::OWN_GROUP);
            if !self.settings.groups.iter().any(|g| project_tree::key(g) == key) {
                break key;
            }
            serial += 1;
        };
        let folder = PathBuf::from(&key);
        // Below the divider (#64) if the first was.
        let aside = self.tab_key_of(first).is_some_and(|k| self.is_key_set_aside(&k));
        let next = self.root_after(first, &ids);
        self.settings.groups.push(folder.clone());
        self.settings.group_names.insert(key, name);
        if aside {
            self.settings.inactive.push(folder.clone());
        }
        for id in &ids {
            self.choose_group(*id, Some(&folder));
        }
        self.move_projects_before(&ids, next);
        self.update_dormancy();
        Some(folder)
    }

    /// Asks for the name a group goes by, with the one it has now picked, ready to be typed over.
    pub fn ask_group_name(&mut self, folder: PathBuf) {
        let name = self.group_name(&folder);
        let key = project_tree::key(&folder);
        let request = DialogRequest::new(DialogStyle::Info, Icon::Edit, lf!("Rename “{name}”", "重命名“{name}”"), l("Rename", "重命名"));
        let request = if project_tree::is_own_group(&key) {
            let taken = self.names_of_own_groups(Some(&key));
            request.with_input(l("Name", "分组的名字"), &name, move |text| own_name_problem(text, &taken))
        } else {
            let own = folder_name(&folder);
            request
                .message(lf!(
                    "The name it goes by in DiffCode. The folder keeps its name, {own}; leave the field empty to go back to it.",
                    "这是它在 DiffCode 里显示的名字，文件夹本身不改名（{own}）。留空就恢复成文件夹的名字。"
                ))
                .with_input(own, &name, |_| None)
        };
        self.ask(request.answer(move |app, answer| app.set_group_name(&folder, &answer.text)));
    }

    /// Names a group; a folder goes back to its own name with an empty one.
    pub fn set_group_name(&mut self, folder: &Path, text: &str) {
        let key = project_tree::key(folder);
        let name = one_line(text);
        if project_tree::is_own_group(&key) {
            if name.is_empty() {
                return;
            }
            self.settings.group_names.insert(key, name);
        } else if name.is_empty() || name == folder_name(folder) {
            self.settings.group_names.remove(&key);
        } else {
            self.settings.group_names.insert(key, name);
        }
        self.settings.save();
    }

    // In and out.

    /// Puts projects in a group, at its end.
    pub fn move_to_group(&mut self, ids: &[ProjectId], folder: &Path) {
        self.tidy_projects();
        let key = project_tree::key(folder);
        let ids: Vec<ProjectId> = self.groupable_projects(ids).into_iter().filter(|id| self.group_key_of(*id).as_ref() != Some(&key)).collect();
        for id in &ids {
            self.choose_group(*id, Some(folder));
        }
        self.move_to_end_of_group(&ids, &key);
    }

    /// Takes projects out of their groups: each after its own, on the same side of the divider.
    pub fn take_out_of_groups(&mut self, ids: &[ProjectId]) {
        self.tidy_projects();
        // From the last one, so that those of one group stay in their order.
        for id in self.groupable_projects(ids).into_iter().rev() {
            let Some(group) = self.group_key_of(id) else { continue };
            let next = self.after_group(&group, &[]).flatten();
            let aside = self.is_key_set_aside(&group);
            self.choose_group(id, None);
            if let Some(url) = self.project(id).map(|p| p.url.clone()).filter(|_| aside) {
                self.settings.inactive.push(url);
            }
            self.move_projects_before(&[id], next);
        }
        self.update_dormancy();
    }

    /// The end of a drag in the list, dropped where it shows.
    pub fn drop_dragged(&mut self, drag: ProjectDrag) {
        let by_hand = self.orders_projects_by_hand();
        let target = drag.to;
        let (group, before) = (target.group.map(|g| self.settings.groups[g].clone()), target.before.filter(|b| !drag.roots.contains(b)));
        let from = drag.project.and_then(|id| self.group_key_of(id));
        let to = group.as_deref().map(project_tree::key);
        // Onto itself, or beside itself.
        let stays = target.before.is_some() && before.is_none();
        if to.is_none() && self.is_set_aside(&drag.path) != target.aside {
            self.set_aside(drag.path.clone(), target.aside);
        }
        let Some(id) = drag.project.filter(|_| from != to || to.is_some()) else {
            // Ordered by the last change (#142), a drag only takes it across the divider.
            if by_hand && !stays {
                self.move_projects_before(&drag.roots, before);
            }
            return;
        };
        if from == to && (stays || !by_hand) {
            return;
        }
        self.tidy_projects();
        let after = from.as_ref().and_then(|f| self.after_group(f, &[])).flatten();
        if from != to {
            self.choose_group(id, group.as_deref());
        }
        match (to, before.filter(|_| by_hand)) {
            (_, Some(before)) => self.move_projects_before(&[id], Some(before)),
            (Some(key), None) => self.move_to_end_of_group(&[id], &key),
            // Just above its group, the first in it: out of it where it is.
            (None, None) if by_hand && stays => self.persist_projects(),
            // The user's own order is not on screen: beside the group it was in.
            (None, None) => self.move_projects_before(&[id], after.filter(|_| !by_hand)),
        }
        self.update_dormancy();
    }

    /// Whether a drop of the project on a group goes in it: one of the user's own takes any, a folder those inside it.
    pub fn takes_dragged(&self, drag: &ProjectDrag, group: usize) -> bool {
        let Some(p) = drag.project.and_then(|id| self.project(id)) else { return false };
        let groups = self.groups();
        project_tree::is_own_group(&groups.keys[group]) || groups.folder_of(&project_tree::key(&p.url)) == Some(group)
    }

    /// Keeps where the user put a project: nothing if that is where its folder is anyway.
    fn choose_group(&mut self, id: ProjectId, group: Option<&Path>) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let key = project_tree::key(&url);
        let home = { let groups = self.groups(); groups.folder_of(&key).map(|g| groups.keys[g].clone()) };
        let group = group.map(project_tree::key);
        if group.is_some() {
            // The group is above the divider or below it, not what is in it.
            self.settings.inactive.retain(|p| project_tree::key(p) != key);
        }
        if group == home {
            self.settings.project_groups.remove(&key);
        } else {
            self.settings.project_groups.insert(key, group.unwrap_or_default());
        }
    }

    /// The projects in the order the list shows them when it goes by the user's own, so that those of a group are together:
    /// taking one out or putting one in then moves nothing else.
    fn tidy_projects(&mut self) {
        let keys = self.project_keys();
        let rows = project_tree::rows_in(&keys, &self.project_owners(), &[], None);
        let place: std::collections::HashMap<ProjectId, usize> = project_tree::lines(&rows, &keys, &self.groups(), &[])
            .iter()
            .filter_map(|line| if let project_tree::Line::Project(r) = line { Some(self.projects[r.index].id) } else { None })
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        self.projects.sort_by_key(|p| place.get(&p.id).copied().unwrap_or(usize::MAX));
    }

    /// The first project past `from`, not one of `except`, that is under no other one.
    fn root_after(&self, from: ProjectId, except: &[ProjectId]) -> Option<ProjectId> {
        let parents = self.project_parents();
        let start = self.projects.iter().position(|p| p.id == from)?;
        (start + 1..self.projects.len()).filter(|i| parents[*i].is_none()).map(|i| self.projects[i].id).find(|id| !except.contains(id))
    }

    /// What comes after a group's projects, `except` aside, in tidied order: None inside for the end of the list; None if
    /// there is none in it.
    fn after_group(&self, key: &str, except: &[ProjectId]) -> Option<Option<ProjectId>> {
        let parents = self.project_parents();
        let last = (0..self.projects.len())
            .rev()
            .filter(|i| parents[*i].is_none())
            .map(|i| self.projects[i].id)
            .find(|id| !except.contains(id) && self.group_key_of(*id).as_deref() == Some(key))?;
        Some(self.root_after(last, except))
    }

    fn move_to_end_of_group(&mut self, ids: &[ProjectId], key: &str) {
        match self.after_group(key, ids) {
            Some(next) => self.move_projects_before(ids, next),
            // The first in it: they stay where they are, and the group with them.
            None => self.persist_projects(),
        }
        self.update_dormancy();
    }

    /// Drops what is kept of groups and projects no longer listed. `listed`: the keys of the projects.
    pub(super) fn forget_gone_groups(&mut self, listed: &[String]) {
        let chosen = &self.settings.project_groups;
        // A group goes with the last of its projects: a folder's, those inside it, wherever the user put them.
        self.settings.groups.retain(|g| {
            let key = project_tree::key(g);
            let folder = key.clone() + "/";
            listed.iter().any(|k| if project_tree::is_own_group(&key) { chosen.get(k) == Some(&key) } else { k.starts_with(&folder) })
        });
        let groups = project_tree::Groups { keys: self.settings.groups.iter().map(|g| project_tree::key(g)).collect(), chosen: None };
        let kept = |project: &String, group: &String| {
            listed.contains(project) && if group.is_empty() { groups.folder_of(project).is_some() } else { groups.keys.contains(group) }
        };
        self.settings.project_groups.retain(|project, group| kept(project, group));
        self.settings.group_names.retain(|group, _| groups.keys.contains(group));
    }
}

/// What is wrong with a name typed for a group of the user's own.
fn own_name_problem(text: &str, taken: &[String]) -> Option<String> {
    let name = one_line(text);
    if name.is_empty() {
        return Some(l("Type a name", "请输入名称"));
    }
    taken.contains(&name).then(|| lf!("There is a group called {name} already", "已经有叫“{name}”的分组了"))
}

#[cfg(test)]
mod tests {
    use super::super::project::Project;
    use super::super::project_drop::Drop;
    use super::super::settings::{ProjectOrder, Settings};
    use super::*;

    fn app_with(base: &Path, names: &[&str]) -> App {
        let mut app = App::new(Settings::load(&base.join("settings.ini")));
        app.projects = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let path = base.join(name);
                std::fs::create_dir_all(&path).unwrap();
                let mut p = Project::new(i as ProjectId + 1, path);
                p.has_loaded = true;
                p
            })
            .collect();
        app.next_project_id = names.len() as ProjectId + 1;
        app.selected = Some(1);
        app
    }

    /// The list as it shows, above the divider and below it: groups in brackets, what is in them or under them indented.
    fn list(app: &App) -> String {
        let text = |lines: Vec<project_tree::Line>| {
            let line = |line: project_tree::Line| match line {
                project_tree::Line::Group { index, .. } => format!("[{}]", app.group_name(&app.settings.groups[index])),
                project_tree::Line::Project(r) => format!("{}{}", ".".repeat(r.depth), app.projects[r.index].name),
            };
            lines.into_iter().map(line).collect::<Vec<_>>().join(" ")
        };
        let (kept, aside) = app.project_sections(app.project_lines());
        if aside.is_empty() { text(kept) } else { format!("{} | {}", text(kept), text(aside)) }
    }

    fn titles(items: &[MenuItem]) -> Vec<String> {
        items.iter().map(|i| if i.separator { "-".into() } else { format!("{}{}", if i.checked { "✓" } else { "" }, i.title) }).collect()
    }

    fn to_group() -> String {
        l("Move to Group", "移到分组")
    }

    fn to_new() -> String {
        l("Move to New Group…", "移到新分组…")
    }

    fn new_group() -> String {
        l("New Group…", "新分组…")
    }

    /// Picks the item called `title` in the menu, and gives back what the menu it opens has.
    fn choose(app: &mut App, items: Vec<MenuItem>, title: &str) -> Vec<MenuItem> {
        let item = items.into_iter().find(|i| i.title == title).unwrap_or_else(|| panic!("no {title}"));
        app.menu = None;
        (item.action.unwrap())(app);
        app.menu.take().map(|m| m.items).unwrap_or_default()
    }

    #[test]
    fn a_group_is_made_named_and_left_again() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut app = app_with(base, &["shop", "docs", "billing", "mobile", "shop/plugins/maps"]);
        let at = Point::default();
        // With no group yet, straight to a new one's name.
        let items = app.group_items(&[3, 1], at);
        assert_eq!(titles(&items), [to_new()]);
        choose(&mut app, items, &to_new());
        let problem = |app: &App, text: &str| (app.dialog.as_ref().unwrap().input.as_ref().unwrap().problem)(text);
        assert!(problem(&app, " ").is_some());
        app.dialog.as_mut().unwrap().input.as_mut().unwrap().field.set_text(" Web\n");
        app.answer_dialog(true);
        // Where the first of them was, in the list's order, what is under one with it.
        assert_eq!(list(&app), "[Web] .shop ..maps .billing docs mobile");

        // Into it from the menu: at its end. What is under another project has no group of its own.
        assert!(app.group_items(&[5], at).is_empty());
        let items = app.group_items(&[2], at);
        let menu = choose(&mut app, items, &to_group());
        assert_eq!(titles(&menu), ["Web", "-", new_group().as_str()]);
        choose(&mut app, menu, "Web");
        assert_eq!(list(&app), "[Web] .shop ..maps .billing .docs mobile");
        let items = app.group_items(&[2], at);
        let menu = choose(&mut app, items, &to_group());
        assert_eq!(titles(&menu), ["✓Web", "-", new_group().as_str(), l("Take Out of Group", "移出分组").as_str()]);

        // Its name is not to be taken twice, but by itself.
        let web = app.settings.groups[0].clone();
        choose(&mut app, menu, &new_group());
        assert!(problem(&app, "Web").is_some() && problem(&app, "Site").is_none());
        app.answer_dialog(false);
        app.ask_group_name(web.clone());
        assert!(problem(&app, "Web").is_none() && problem(&app, "").is_some());
        app.dialog.as_mut().unwrap().input.as_mut().unwrap().field.set_text("Site");
        app.answer_dialog(true);
        assert_eq!(app.group_name(&web), "Site");
        let mut found: Vec<&str> = app.project_matches("site").into_iter().map(|i| app.projects[i].name.as_str()).collect();
        found.sort_unstable();
        assert_eq!(found, ["billing", "docs", "shop"], "a search for the group finds what is in it");

        // Kept for the next launch.
        let mut again = app_with(base, &[]);
        assert_eq!((again.settings.groups.clone(), again.group_name(&web)), (vec![web.clone()], "Site".to_string()));
        assert_eq!(again.settings.project_groups, app.settings.project_groups);
        assert!(again.groups().chosen.is_some());
        again.open_single(crate::app::launch::SingleRepository { folder: base.join("shop"), roots: vec![base.join("shop")], in_repository: true });
        assert!(again.groups().chosen.is_none(), "a window of one folder has none of them");

        // Out again: after the group. The group goes with the last one.
        app.take_out_of_groups(&[1, 3]);
        assert_eq!(list(&app), "[Site] .docs shop .maps billing mobile");
        app.take_out_of_groups(&[2]);
        assert_eq!(list(&app), "docs shop .maps billing mobile");
        assert!(app.settings.groups.is_empty() && app.settings.group_names.is_empty() && app.settings.project_groups.is_empty());
    }

    #[test]
    fn projects_leave_their_folders_group_and_go_back() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut app = app_with(base, &["docs", "tools/cli", "tools/linter", "tools/make"]);
        app.settings.groups = vec![base.join("tools")];
        assert_eq!(list(&app), "docs [tools] .cli .linter .make");
        app.take_out_of_groups(&[2]);
        assert_eq!(list(&app), "docs [tools] .linter .make cli");
        let ci = app.new_group("CI", &[1, 3]).unwrap();
        assert_eq!(list(&app), "[CI] .docs .linter [tools] .make cli");
        // Its folder's group is one it can go back to; not one for the others.
        let menu = |app: &mut App, id: ProjectId| {
            let items = app.group_items(&[id], Point::default());
            let title = items[0].title.clone();
            titles(&choose(app, items, &title))
        };
        assert!(menu(&mut app, 2).contains(&"tools".to_string()));
        assert!(!menu(&mut app, 1).contains(&"tools".to_string()));
        app.move_to_group(&[2], &base.join("tools"));
        assert_eq!(list(&app), "[CI] .docs .linter [tools] .make .cli");
        assert_eq!(app.settings.project_groups.len(), 2, "nothing to keep for one where its folder is");
        // Ungrouped, each is where its folder is again.
        app.ungroup(ci);
        assert_eq!(list(&app), "docs [tools] .linter .make .cli");
        // A folder's group can go by another name, and back to its own.
        app.set_group_name(&base.join("tools"), "Tooling");
        assert_eq!(list(&app), "docs [Tooling] .linter .make .cli");
        app.set_group_name(&base.join("tools"), "");
        assert!(app.settings.group_names.is_empty());
        // Out of the group, then the group itself undone: what was kept for it goes too, so that adding the folder again
        // lists all of it.
        app.take_out_of_groups(&[3]);
        app.ungroup(base.join("tools"));
        assert!(app.settings.project_groups.is_empty());
    }

    fn drag(app: &App, name: &str) -> ProjectDrag {
        let p = app.projects.iter().find(|p| p.name == name).unwrap();
        ProjectDrag { row: crate::ui::Id::new("row"), roots: vec![p.id], project: Some(p.id), path: p.url.clone(), to: Drop::default() }
    }

    #[test]
    fn a_drag_takes_a_project_in_out_and_along() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut app = app_with(base, &["shop", "docs", "billing", "mobile", "archive"]);
        app.settings.inactive = vec![base.join("archive"), base.join("mobile")];
        app.new_group("Web", &[1]);
        assert_eq!(list(&app), "[Web] .shop docs billing | mobile archive");
        let web = Some(0);
        let drop = |app: &mut App, name: &str, group: Option<usize>, before: Option<ProjectId>, aside: bool| {
            let mut dragged = drag(app, name);
            dragged.to = Drop { group, before, aside, line: None };
            app.drop_dragged(dragged);
            list(app)
        };
        // Onto the group, before one in it, along in it, and beside itself.
        assert_eq!(drop(&mut app, "billing", web, None, false), "[Web] .shop .billing docs | mobile archive");
        assert_eq!(drop(&mut app, "mobile", web, Some(1), false), "[Web] .mobile .shop .billing docs | archive");
        assert!(!app.is_set_aside(&base.join("mobile")));
        assert_eq!(drop(&mut app, "mobile", web, None, false), "[Web] .shop .billing .mobile docs | archive");
        assert_eq!(drop(&mut app, "billing", web, Some(3), false), "[Web] .shop .billing .mobile docs | archive");
        // Out of it: before the group, at the end, below the divider.
        assert_eq!(drop(&mut app, "mobile", None, Some(1), false), "mobile [Web] .shop .billing docs | archive");
        // Just above its own group, the first in it.
        assert_eq!(drop(&mut app, "shop", None, Some(1), false), "mobile shop [Web] .billing docs | archive");
        assert_eq!(drop(&mut app, "shop", None, None, false), "mobile [Web] .billing docs shop | archive");
        assert_eq!(drop(&mut app, "billing", None, Some(5), true), "mobile docs shop | billing archive");
        assert!(app.settings.groups.is_empty());

        // The group dragged: with all in it, and never into another.
        app.new_group("Web", &[1, 2]);
        assert_eq!(list(&app), "mobile [Web] .docs .shop | billing archive");
        let roots = app.project_tabs()[1].roots.clone();
        let folder = app.settings.groups[0].clone();
        let mut whole = ProjectDrag { row: crate::ui::Id::new("row"), roots, project: None, path: folder.clone(), to: Drop::default() };
        assert!(!app.takes_dragged(&whole, 0));
        whole.to = Drop { group: None, before: Some(3), aside: true, line: None };
        app.drop_dragged(whole);
        assert_eq!(list(&app), "mobile | [Web] .docs .shop billing archive");
        // One taken out of a group that is less used is less used.
        app.take_out_of_groups(&[1]);
        assert_eq!(list(&app), "mobile | [Web] .docs shop billing archive");
        // A new one made of one that is less used is, too.
        app.new_group("Old", &[5, 4]);
        assert_eq!(list(&app), "[Old] .mobile .archive | [Web] .docs shop billing");
    }

    /// Ordered by the last change (#142) a drag still goes into a group and out of it; the user's own order keeps the
    /// project beside the group.
    #[test]
    fn a_drag_goes_into_a_group_in_any_order() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut app = app_with(base, &["shop", "docs", "billing"]);
        app.new_group("Web", &[1]);
        app.settings.project_order = ProjectOrder::Recent;
        let now = [("shop", 1.0), ("docs", 2.0), ("billing", 3.0)];
        app.settings.project_changes = now.iter().map(|(n, t)| (project_tree::key(&base.join(n)), *t)).collect();
        assert_eq!(list(&app), "billing docs [Web] .shop");
        let mut into = drag(&app, "billing");
        into.to = Drop { group: Some(0), before: None, aside: false, line: None };
        app.drop_dragged(into);
        assert_eq!(list(&app), "[Web] .billing .shop docs");
        let mut out = drag(&app, "shop");
        out.to = Drop { group: None, before: Some(3), aside: false, line: Some(1.0) };
        app.drop_dragged(out);
        assert_eq!(list(&app), "[Web] .billing docs shop");
        app.settings.project_order = ProjectOrder::Manual;
        assert_eq!(list(&app), "[Web] .billing shop docs");
    }

    /// A tab closed by its × comes back where the user had put it.
    #[test]
    fn a_project_removed_and_brought_back_is_where_it_was_put() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let mut app = app_with(base, &["docs", "tools/cli", "tools/make"]);
        app.settings.groups = vec![base.join("tools")];
        app.take_out_of_groups(&[2]);
        assert_eq!(list(&app), "docs [tools] .make cli");
        let key = app.tab_key_of(2).unwrap();
        app.close_tab(&key);
        assert_eq!(list(&app), "docs [tools] .make");
        assert!(app.settings.project_groups.is_empty());
        let undo = app.toast.as_mut().unwrap().action.take().unwrap();
        (undo.handler)(&mut app);
        assert_eq!(list(&app), "docs [tools] .make cli");
    }
}
