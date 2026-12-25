//! Manage Remotes (#41): each repository's remotes, with buttons to edit or remove one and to add another. Every
//! change can be undone from its toast, and the list comes back after it.

use std::path::{Path, PathBuf};

use super::dialog::{DialogItem, DialogItemAction, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{App, Popup};
use crate::core::git;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote_address;
use crate::core::remote_config::{self, GitRemote};
use crate::icons::Icon;

pub const REMOTES_DIALOG_TAG: &str = "remotes";

/// What the list covers, to show it again after a change: the repositories, and the group they were picked from.
#[derive(Clone, Debug)]
pub struct RemotesView {
    projects: Vec<ProjectId>,
    folder: Option<PathBuf>,
}

/// A remote's line: its URL, and where pushes go when that is set apart.
pub fn remote_detail(remote: &GitRemote) -> String {
    let url = if remote.url.is_empty() { l("no URL", "没有地址") } else { remote.url.clone() };
    match &remote.push_url {
        Some(push) => url + &l(" · pushes to ", " · 推送到 ") + push,
        None => url,
    }
}

fn switch_title(to_ssh: bool) -> String {
    if to_ssh { l("Switch to SSH", "改用 SSH 地址") } else { l("Switch to HTTPS", "改用 HTTPS 地址") }
}

impl App {
    /// The repositories the list covers: those of the group in view (work trees aside, as they share their
    /// repository's remotes), or the current project.
    fn remotes_view(&self) -> RemotesView {
        if let Some(folder) = self.group_in_view() {
            let projects =
                self.group_projects(&folder).into_iter().filter(|id| self.project(*id).is_some_and(|p| p.worktree_of.is_none())).collect();
            return RemotesView { projects, folder: Some(folder) };
        }
        RemotesView { projects: self.current_project().map(|p| vec![p.id]).unwrap_or_default(), folder: None }
    }

    pub fn is_showing_remotes(&self) -> bool {
        self.popup == Some(Popup::Dialog) && self.dialog.as_ref().is_some_and(|d| d.tag == Some(REMOTES_DIALOG_TAG))
    }

    /// Git ▸ Manage Remotes…
    pub fn manage_remotes(&mut self) {
        let view = self.remotes_view();
        if !view.projects.is_empty() {
            self.show_remotes(view, true);
        }
    }

    /// Reads the remotes of the view's repositories and lists them. Shown again after a change only while nothing
    /// else took the window meanwhile.
    fn show_remotes(&mut self, view: RemotesView, force: bool) {
        let dirs: Vec<(ProjectId, PathBuf, String)> =
            view.projects.iter().filter_map(|id| self.project(*id)).map(|p| (p.id, p.url.clone(), p.name.clone())).collect();
        if dirs.is_empty() {
            return;
        }
        self.jobs.spawn(
            move || {
                let mut lists = Vec::new();
                for (id, dir, name) in dirs {
                    match remote_config::remote_list(&dir) {
                        Ok(remotes) => lists.push((id, remotes)),
                        Err(e) => return Err((name, e)),
                    }
                }
                Ok(lists)
            },
            move |app: &mut App, result| match result {
                Ok(lists) => {
                    if force || app.popup.is_none() || app.is_showing_remotes() {
                        let request = app.remotes_request(lists, view);
                        app.ask(request);
                    }
                }
                Err((name, e)) => app.show_failure(lf!("Could not read the remotes of {name}", "无法读取 {name} 的远程仓库"), &e, None),
            },
        );
    }

    /// What a repository goes by beside its remotes: its path in the group, or its name.
    fn remotes_place(&self, id: ProjectId, folder: Option<&Path>) -> String {
        match folder {
            Some(folder) => self.group_title(id, folder),
            None => self.project(id).map(|p| p.name.clone()).unwrap_or_default(),
        }
    }

    fn remotes_request(&self, lists: Vec<(ProjectId, Vec<GitRemote>)>, view: RemotesView) -> DialogRequest {
        let edit = DialogItemAction { icon: Icon::Edit, help: l("Edit…", "编辑…"), destructive: false, enabled: true };
        let remove = DialogItemAction { icon: Icon::SubtractCircle, help: l("Remove…", "移除…"), destructive: true, enabled: true };
        let add = DialogItemAction { icon: Icon::Add, help: l("Add Remote…", "添加远程仓库…"), destructive: false, enabled: true };

        let mut request = DialogRequest::new(DialogStyle::Info, Icon::Globe, "", l("Done", "完成")).notice();
        request.tag = Some(REMOTES_DIALOG_TAG);
        request.width = Some(580.0);
        // What each line stands for: a repository (its header) or one of its remotes, and whether it has a button for its
        // address the other way.
        let mut lines: Vec<(ProjectId, Option<GitRemote>, bool)> = Vec::new();
        let grouped = lists.len() > 1;
        for (id, remotes) in &lists {
            if grouped {
                request.items.push(DialogItem {
                    title: self.remotes_place(*id, view.folder.as_deref()),
                    detail: if remotes.is_empty() { l("no remotes", "没有远程仓库") } else { String::new() },
                    is_header: true,
                    actions: vec![add.clone()],
                    ..Default::default()
                });
                lines.push((*id, None, false));
            }
            for remote in remotes {
                let other = remote_address::other(&remote.url, str::to_string);
                let turn = other.as_ref().map(|other| DialogItemAction { icon: Icon::ArrowSwap, help: switch_title(other.is_ssh), destructive: false, enabled: true });
                request.items.push(DialogItem {
                    title: remote.name.clone(),
                    detail: remote_detail(remote),
                    icon: Some(Icon::Globe),
                    actions: turn.into_iter().chain([edit.clone(), remove.clone()]).collect(),
                    ..Default::default()
                });
                lines.push((*id, Some(remote.clone()), other.is_some()));
            }
        }
        match lists.first() {
            Some((id, remotes)) if !grouped => {
                let name = self.project(*id).map(|p| p.name.clone()).unwrap_or_default();
                request.title = lf!("Remotes of “{name}”", "“{name}”的远程仓库");
                request.message = if remotes.is_empty() {
                    l("It has none yet. Add one to push and pull.", "还没有远程仓库。添加一个，才能推送和拉取。")
                } else {
                    l(
                        "Where it fetches from and pushes to. A change here can be undone from its toast.",
                        "从哪里获取、推送到哪里。这里的修改都可以用提示里的“撤销”恢复。",
                    )
                };
                request.alternate_title = Some(l("Add Remote…", "添加远程仓库…"));
                let taken: Vec<String> = remotes.iter().map(|r| r.name.clone()).collect();
                let (id, view) = (*id, view.clone());
                request.on_alternate = Some(Box::new(move |app: &mut App| app.ask_add_remote(id, taken, None, view)));
            }
            _ => {
                let name = view.folder.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                request.title = lf!("Remotes of the repositories in “{name}”", "“{name}”中各仓库的远程仓库");
                request.message = l(
                    "Where each fetches from and pushes to. A change here can be undone from its toast.",
                    "各仓库从哪里获取、推送到哪里。这里的修改都可以用提示里的“撤销”恢复。",
                );
            }
        }
        request.item_action(move |app, index, action| {
            let Some((id, remote, switches)) = lines.get(index).cloned() else { return };
            let taken: Vec<String> = lists.iter().find(|(p, _)| *p == id).map(|(_, r)| r.iter().map(|r| r.name.clone()).collect()).unwrap_or_default();
            let place = grouped.then(|| app.remotes_place(id, view.folder.as_deref()));
            let Some(remote) = remote else { return app.ask_add_remote(id, taken, place, view) };
            match action + usize::from(!switches) {
                0 => app.switch_remote(remote, id, view),
                1 => app.ask_edit_remote(remote, taken, id, place, view),
                _ => app.ask_remove_remote(remote, id, place, view),
            }
        })
    }

    // MARK: Add

    fn ask_add_remote(&mut self, id: ProjectId, taken: Vec<String>, place: Option<String>, view: RemotesView) {
        let (placeholder, text) = if taken.is_empty() { ("origin", "origin") } else { ("upstream", "") };
        let (name_label, url_label) = (l("Name", "名称"), l("URL", "地址"));
        let url_placeholder = l("https://… or git@…:…", "https://… 或 git@…:…");
        let back = view.clone();
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::Add, l("Add a remote", "添加远程仓库"), l("Add", "添加"))
            .message(place.map(|p| lf!("To {p}.", "添加到 {p}。")).unwrap_or_default())
            .with_two_inputs(
                (&name_label, placeholder, text),
                (&url_label, &url_placeholder, ""),
                move |s| remote_config::remote_name_problem(s, &taken),
                remote_config::remote_url_problem,
            )
            .answer(move |app, answer| app.add_remote(answer.text, answer.second_text, id, view))
            .cancel(move |app| app.show_remotes(back, false));
        request.width = Some(520.0);
        self.ask(request);
    }

    fn add_remote(&mut self, name: String, url: String, id: ProjectId, view: RemotesView) {
        let adding = name.clone();
        self.run_activity(
            l("Adding the remote…", "正在添加远程仓库…"),
            false,
            id,
            move |dir, _| remote_config::add_remote(&adding, &url, dir),
            move |app, result| match result {
                Ok(()) => {
                    app.after_branches_changed(id);
                    let back = view.clone();
                    app.show_toast_action(lf!("Added remote {name}", "已添加远程仓库 {name}"), l("Undo", "撤销"), move |app| {
                        let done = lf!("Undone · remote {name} is gone", "已撤销 · 远程仓库 {name} 已移除");
                        app.undo_remote_change(done, id, back, move |dir| remote_config::remove_remote(&name, dir).map(|_| ()));
                    });
                    app.show_remotes(view, false);
                }
                Err(e) => app.show_failure(l("Could not add the remote", "无法添加远程仓库"), &e, None),
            },
        );
    }

    // MARK: SSH and HTTPS

    /// The remote's address the other way (#205), for this repository alone: a submodule's in `.gitmodules` stays.
    fn switch_remote(&mut self, remote: GitRemote, id: ProjectId, view: RemotesView) {
        let Some(dir) = self.project(id).map(|p| p.url.clone()) else { return };
        let url = remote.url.clone();
        self.jobs.spawn(
            move || {
                let name = remote_address::ssh_host(&url).map(|host| remote_address::ssh_host_name(&host, &dir));
                remote_address::other(&url, |host| name.clone().unwrap_or_else(|| host.to_string()))
            },
            move |app: &mut App, other| {
                if let Some(other) = other {
                    let name = remote.name.clone();
                    app.edit_remote(remote, name, other.url, id, view);
                }
            },
        );
    }

    // MARK: Edit

    fn ask_edit_remote(&mut self, remote: GitRemote, taken: Vec<String>, id: ProjectId, place: Option<String>, view: RemotesView) {
        let mut notes = Vec::new();
        if let Some(p) = &place {
            notes.push(lf!("In {p}.", "在 {p} 中。"));
        }
        if let Some(push) = &remote.push_url {
            notes.push(lf!("Pushes go to {push}, set apart; that stays as it is.", "推送单独设置为 {push}，不会改变。"));
        }
        let others: Vec<String> = taken.into_iter().filter(|t| *t != remote.name).collect();
        let (name_label, url_label) = (l("Name", "名称"), l("URL", "地址"));
        let url_placeholder = l("https://… or git@…:…", "https://… 或 git@…:…");
        let name = remote.name.clone();
        let url = remote.url.clone();
        let back = view.clone();
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::Edit, lf!("Edit remote “{name}”", "编辑远程仓库“{name}”"), l("Save", "保存"))
            .message(notes.join(" "))
            .with_two_inputs(
                (&name_label, &name, &name),
                (&url_label, &url_placeholder, &url),
                move |s| remote_config::remote_name_problem(s, &others),
                remote_config::remote_url_problem,
            )
            .answer(move |app, answer| app.edit_remote(remote, answer.text, answer.second_text, id, view))
            .cancel(move |app| app.show_remotes(back, false));
        request.width = Some(520.0);
        self.ask(request);
    }

    fn edit_remote(&mut self, remote: GitRemote, name: String, url: String, id: ProjectId, view: RemotesView) {
        let renamed = name != remote.name;
        let moved = url != remote.url;
        if !renamed && !moved {
            return self.show_remotes(view, false);
        }
        let (old, new_name) = (remote.name.clone(), name.clone());
        self.run_activity(
            l("Changing the remote…", "正在修改远程仓库…"),
            false,
            id,
            move |dir, _| -> git::Result<()> {
                if renamed {
                    remote_config::rename_remote(&old, &new_name, dir)?;
                }
                if moved {
                    remote_config::set_remote_url(&new_name, &url, dir)?;
                }
                Ok(())
            },
            move |app, result| {
                // A rename that went through before the URL could not change: the lists show what is there now.
                app.after_branches_changed(id);
                if let Err(e) = result {
                    return app.show_failure(l("Could not change the remote", "无法修改远程仓库"), &e, None);
                }
                let was = remote.name.clone();
                let text = if renamed && moved {
                    lf!("Renamed {was} to {name} and changed its URL", "已把 {was} 改名为 {name}，并修改了地址")
                } else if renamed {
                    lf!("Renamed remote {was} to {name}", "已把远程仓库 {was} 改名为 {name}")
                } else {
                    lf!("Changed the URL of {name}", "已修改 {name} 的地址")
                };
                let back = view.clone();
                app.show_toast_action(text, l("Undo", "撤销"), move |app| {
                    let done = lf!("Undone · {was} is as it was", "已撤销 · {was} 已恢复原样");
                    app.undo_remote_change(done, id, back, move |dir| {
                        if moved {
                            if remote.url.is_empty() {
                                remote_config::unset_remote_url(&name, dir)?;
                            } else {
                                remote_config::set_remote_url(&name, &remote.url, dir)?;
                            }
                        }
                        if renamed {
                            remote_config::rename_remote(&name, &remote.name, dir)?;
                        }
                        Ok(())
                    });
                });
                app.show_remotes(view, false);
            },
        );
    }

    // MARK: Remove

    fn ask_remove_remote(&mut self, remote: GitRemote, id: ProjectId, place: Option<String>, view: RemotesView) {
        let name = remote.name.clone();
        let there = if remote.url.is_empty() { l("The repository it names", "它指向的仓库") } else { remote.url.clone() };
        let mut message = lf!(
            "This clone forgets it and its remote branches ({name}/…), and branches that track it stop tracking. {there} is not touched. Undo in the toast brings it all back.",
            "这个仓库会忘掉它和它的远程分支（{name}/…），跟踪它的分支不再跟踪。{there} 不受影响。可以用提示里的“撤销”全部恢复。"
        );
        if let Some(p) = &place {
            message = lf!("In {p}. ", "在 {p} 中。") + &message;
        }
        let back = view.clone();
        let request =
            DialogRequest::new(DialogStyle::Destructive, Icon::SubtractCircle, lf!("Remove remote “{name}”?", "移除远程仓库“{name}”？"), l("Remove", "移除"))
                .message(message)
                .confirm(move |app| app.remove_remote(remote, id, view))
                .cancel(move |app| app.show_remotes(back, false));
        self.ask(request);
    }

    fn remove_remote(&mut self, remote: GitRemote, id: ProjectId, view: RemotesView) {
        let removing = remote.name.clone();
        self.run_activity(
            l("Removing the remote…", "正在移除远程仓库…"),
            false,
            id,
            move |dir, _| remote_config::remove_remote(&removing, dir),
            move |app, result| {
                app.after_branches_changed(id);
                let removed = match result {
                    Ok(removed) => removed,
                    Err(e) => return app.show_failure(l("Could not remove the remote", "无法移除远程仓库"), &e, None),
                };
                let name = remote.name;
                let back = view.clone();
                app.show_toast_action(lf!("Removed remote {name}", "已移除远程仓库 {name}"), l("Undo", "撤销"), move |app| {
                    let done = lf!("Undone · remote {name} is back", "已撤销 · 远程仓库 {name} 已恢复");
                    app.undo_remote_change(done, id, back, move |dir| remote_config::restore_remote(&removed, dir));
                });
                app.show_remotes(view, false);
            },
        );
    }

    // MARK: Undo

    /// Takes a change back; the list, if it is showing, follows.
    fn undo_remote_change(
        &mut self,
        done: String,
        id: ProjectId,
        view: RemotesView,
        work: impl FnOnce(&Path) -> git::Result<()> + Send + 'static,
    ) {
        self.run_activity(
            l("Undoing…", "正在撤销…"),
            false,
            id,
            move |dir, _| work(dir),
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(()) => {
                        app.show_toast(done);
                        if app.is_showing_remotes() {
                            app.show_remotes(view, false);
                        }
                    }
                    Err(e) => app.show_failure(l("Could not undo", "无法撤销"), &e, None),
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("it did not settle");
    }

    fn press(app: &mut App, line: usize, button: usize) {
        let action = app.dialog.as_mut().unwrap().on_item_action.take().unwrap();
        action(app, line, button);
    }

    fn first_help(app: &App) -> String {
        app.dialog.as_ref().and_then(|d| d.items.first()).and_then(|i| i.actions.first()).map(|a| a.help.clone()).unwrap_or_default()
    }

    /// The same as in the Mac app's `RemoteAddressTests` (#205).
    #[test]
    fn the_list_switches_an_address_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("shop");
        std::fs::create_dir_all(&root).unwrap();
        git::run(&root, ["init", "-q", "-b", "main"]).unwrap();
        remote_config::add_remote("origin", "https://github.com/owner/repo.git", &root).unwrap();
        remote_config::add_remote("disk", "/srv/git/repo.git", &root).unwrap();
        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.projects.push(Project::new(1, root.clone()));
        app.selected = Some(1);
        app.manage_remotes();
        settle(&mut app, |a| a.is_showing_remotes());
        let icons: Vec<Vec<Icon>> = app.dialog.as_ref().unwrap().items.iter().map(|i| i.actions.iter().map(|a| a.icon).collect()).collect();
        assert_eq!(icons, [vec![Icon::ArrowSwap, Icon::Edit, Icon::SubtractCircle], vec![Icon::Edit, Icon::SubtractCircle]]);
        assert_eq!(first_help(&app), "Switch to SSH");

        let url = || remote_config::remote_list(&root).unwrap()[0].url.clone();
        press(&mut app, 0, 0);
        settle(&mut app, |a| first_help(a) == "Switch to HTTPS");
        assert_eq!(url(), "git@github.com:owner/repo.git");
        let toast = app.toast.take().unwrap();
        assert_eq!(toast.text, "Changed the URL of origin");
        (toast.action.unwrap().handler)(&mut app);
        settle(&mut app, |a| first_help(a) == "Switch to SSH");
        assert_eq!(url(), "https://github.com/owner/repo.git");

        // The buttons beside it are still what they were.
        press(&mut app, 0, 1);
        assert_eq!(app.dialog.as_ref().unwrap().title, "Edit remote “origin”");
        app.manage_remotes();
        settle(&mut app, |a| a.is_showing_remotes());
        press(&mut app, 1, 0);
        assert_eq!(app.dialog.as_ref().unwrap().title, "Edit remote “disk”");
    }
}
