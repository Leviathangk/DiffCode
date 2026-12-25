//! Adding a repository on another computer (#13): typed as `me@server:/srv/app`, reached with the system's ssh and the
//! user's keys, then listed like any other project.

use super::dialog::{DialogRequest, DialogStyle};
use super::App;
use crate::core::cloning;
use crate::core::git;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::ssh::{self, Typed};
use crate::icons::Icon;
use std::path::PathBuf;

impl DialogRequest {
    /// Connecting once in a terminal is how a new computer's key is checked and accepted: a button copies the command.
    pub(super) fn offer_connecting(&mut self, target: &ssh::Target) {
        let command = format!("ssh {}", target.arguments().join(" "));
        self.alternate_title = Some(lf!("Copy “{command}”", "复制“{command}”"));
        self.on_alternate = Some(Box::new(move |app: &mut App| app.copy_text(command)));
    }
}

impl App {
    pub fn present_add_ssh_project(&mut self) {
        let last = self.settings.last_ssh_location.clone().unwrap_or_default();
        let request = DialogRequest::new(DialogStyle::Info, Icon::Globe, l("Add a Repository over SSH", "通过 SSH 添加仓库"), l("Add", "添加"))
            .message(l(
                "The computer and the folder, as for scp: me@server:/srv/app (on Windows, me@pc:D:/code/app). A port goes in an address: ssh://me@server:2222/srv/app. A folder holding several repositories adds them all. DiffCode logs in with your SSH keys and agent and ~/.ssh/config.",
                "电脑和文件夹，写法和 scp 一样：me@server:/srv/app（Windows 电脑写成 me@pc:D:/code/app）。带端口时写成 ssh://me@server:2222/srv/app。填一个装着几个仓库的文件夹，会把它们都加进来。DiffCode 用你的 SSH 密钥、agent 和 ~/.ssh/config 登录。",
            ))
            .with_input("me@server:/srv/app", &last, |text| {
                (Typed::parse(text).is_none() && !cloning::is_hosted(text)).then(|| l("Type a computer and a folder: me@server:/srv/app", "请写电脑和文件夹：me@server:/srv/app"))
            })
            .answer(|app, answer| {
                // GitHub and its like let nobody into a folder there (#196).
                if cloning::is_hosted(&answer.text) {
                    app.offer_clone(&answer.text);
                } else {
                    app.add_ssh_project(&answer.text);
                }
            });
        self.ask(request);
    }

    /// An address of GitHub or its like, typed for a repository on another computer: it can only be cloned.
    fn offer_clone(&mut self, text: &str) {
        let address = cloning::address(text);
        let site = cloning::site(&address);
        let request = DialogRequest::new(
            DialogStyle::Info,
            Icon::ArrowDownload,
            l("Clone this repository instead?", "改为克隆这个仓库？"),
            l("Clone…", "克隆…"),
        )
        .message(lf!(
            "{site} stores repositories, but no folder can be opened there. Clone it to this computer to work on it.",
            "{site} 只存放仓库，不能直接打开上面的文件夹。克隆到这台电脑上就能用了。"
        ))
        .confirm(move |app| app.present_clone(&address, None));
        self.ask(request);
    }

    pub fn add_ssh_project(&mut self, text: &str) {
        let Some(typed) = Typed::parse(text) else { return };
        self.settings.last_ssh_location = Some(text.trim().to_string());
        self.settings.save();
        let host = typed.target.label();
        self.show_toast(lf!("Connecting to {host}…", "正在连接 {host}…"));
        // Asked for now: whatever failed before is tried again. Whether the computer runs Windows is found by the
        // connection itself (see `ssh::Session::connect`), in the background, so nothing is asked here.
        ssh::retry(&typed.target);
        // Asked before going in, so a missing folder is told apart from one we may not enter, in our words rather than the
        // shell's.
        let folder = typed.shell_word();
        let depth = self.settings.scan_depth as usize;
        let address = typed.looks_cloned().then(|| text.trim().to_string());
        let script = format!("[ -d {folder} ] || exit 3; cd -- {folder} 2>/dev/null || exit 4; git rev-parse --show-toplevel --show-prefix");
        let target = typed.target.clone();
        let folder_there = Self::folder_there(&typed);
        self.jobs.spawn(
            move || {
                let reply = ssh::run(&target, &script, None);
                // A plain folder holding several repositories, as a workspace usually is: those inside it, looked for
                // there too. git says 128 for "not a repository".
                let inside = match (&reply, &folder_there) {
                    (Ok(found), Some(at)) if found.status == 128 => ssh::nested_repositories(at, depth),
                    _ => Vec::new(),
                };
                (reply, inside)
            },
            move |app: &mut App, (reply, inside): (Result<ssh::Reply, ssh::Error>, Vec<PathBuf>)| {
                app.ssh_project_found(typed, reply, inside, address)
            },
        );
    }

    /// `address` is what was typed, where it may be a server that only stores repositories: cloning it is offered (#196).
    fn ssh_project_found(&mut self, typed: Typed, reply: Result<ssh::Reply, ssh::Error>, inside: Vec<PathBuf>, address: Option<String>) {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => return self.show_ssh_problem(error.message(), String::new(), Some(&typed.target), address),
        };
        // The repository, and on a line of its own where in it the folder is: nothing for its own.
        let found = reply.output_text();
        let mut lines = found.lines();
        let top = lines.next().unwrap_or_default().trim().to_string();
        let inside_it = lines.next().unwrap_or_default().trim_end_matches('/').to_string();
        if reply.status != 0 || !ssh::is_absolute_there(&top) {
            let (label, host, said) = (typed.label(), typed.target.label(), reply.error_text());
            // The folder is there and can be opened, but is no repository itself: the repositories inside it.
            if !inside.is_empty() {
                return self.add_ssh_workspace(typed, inside);
            }
            let (message, detail) = if reply.status == 3 {
                (lf!("There is no folder {label}.", "没有文件夹 {label}。"), String::new())
            } else if reply.status == 4 {
                (lf!("No permission to open the folder {label}.", "没有权限打开文件夹 {label}。"), String::new())
            } else if reply.status == 127 {
                (lf!("git is not installed on {host}, or not on the PATH.", "{host} 上没有安装 git，或者它不在 PATH 里。"), said)
            } else if let Some(refusal) = git::parse_refusal(&said) {
                let reason = refusal.message;
                (lf!("Git can't open {label}: {reason}", "Git 无法打开 {label}：{reason}"), refusal.trust_command.unwrap_or_default())
            } else {
                (lf!("No Git repository at {label}.", "{label} 没有 Git 仓库。"), String::new())
            };
            return self.show_ssh_problem(message, detail, None, address);
        }
        let root = ssh::Location { target: typed.target, path: top }.to_path();
        if let Some(p) = self.projects.iter_mut().find(|p| ssh::location(&p.url) == ssh::location(&root)) {
            // A work tree git listed (#166), now added by hand: it stays whatever happens to the list.
            p.is_derived = false;
            let existing = p.id;
            self.select(existing);
            self.persist_projects();
            self.show_toast(l("Already in the list", "已经在列表里了"));
            self.narrow_to_chosen(vec![(root.clone(), inside_it)]);
            // One added before may hold repositories that are not listed yet (#125).
            self.list_again(&root);
            self.look_inside(vec![existing]);
            return;
        }
        let id = self.install(root.clone());
        if let Some(p) = self.project_mut(id) {
            p.refresh();
        }
        self.select(id);
        self.persist_projects();
        let shown = ssh::display(&root);
        self.show_toast(lf!("Added {shown}", "已添加 {shown}"));
        self.narrow_to_chosen(vec![(root, inside_it)]);
        // The repositories inside it (#125), as for one on this computer: they come a moment later, since the network
        // may be slow and the repository asked for is here already.
        self.look_inside(vec![id]);
    }

    /// The folder the person typed, as a place there: None when it is the home folder, whose path the shell knows.
    fn folder_there(typed: &Typed) -> Option<ssh::Location> {
        if typed.from_home {
            return None;
        }
        Some(ssh::Location { target: typed.target.clone(), path: typed.path.clone() })
    }

    /// Adds the repositories found inside a folder there, each in its own right, and keeps the folder as their group
    /// (#32), as a folder on this computer is kept.
    fn add_ssh_workspace(&mut self, typed: Typed, inside: Vec<PathBuf>) {
        // A window of one folder is that group already.
        if self.single.is_none() {
            let folder = ssh::Location { target: typed.target.clone(), path: typed.path.clone() }.to_path();
            self.list_again(&folder);
            if !self.settings.groups.iter().any(|g| ssh::location(g) == ssh::location(&folder)) {
                self.settings.groups.push(folder);
            }
        }
        let mut added = 0;
        let mut landed = None;
        let mut listed = Vec::new();
        for root in inside {
            if let Some(existing) = self.projects.iter_mut().find(|p| ssh::location(&p.url) == ssh::location(&root)) {
                existing.is_derived = false;
                landed = landed.or(Some(existing.id));
                listed.push(existing.id);
                continue;
            }
            let id = self.install(root);
            listed.push(id);
            if let Some(p) = self.project_mut(id) {
                p.refresh();
            }
            landed = landed.or(Some(id));
            added += 1;
        }
        if let Some(id) = landed {
            self.select(id);
        }
        self.persist_projects();
        self.look_inside(listed);
        if added == 0 {
            self.show_toast(l("Already in the list", "已经在列表里了"));
            return;
        }
        let shown = typed.label();
        self.show_toast(lf!("Added {added} repositories in {shown}", "已添加 {shown} 里的 {added} 个仓库"));
    }

    /// Why a repository over SSH could not be added, in a dialog: the reason can be long, and may hold a command to copy.
    fn show_ssh_problem(&mut self, message: String, detail: String, target: Option<&ssh::Target>, address: Option<String>) {
        let mut request =
            DialogRequest::new(DialogStyle::Caution, Icon::Warning, l("Could not add the repository", "无法添加这个仓库"), l("OK", "好"))
                .message(message)
                .notice();
        if !detail.is_empty() {
            request.output = Some(detail);
        }
        if let Some(address) = address {
            request.alternate_title = Some(l("Clone It Instead…", "改为克隆…"));
            request.on_alternate = Some(Box::new(move |app: &mut App| app.present_clone(&address, None)));
        } else if let Some(target) = target {
            request.offer_connecting(target);
        }
        self.ask(request);
    }
}

/// Local shells in the place of ssh, for every test of the crate that talks to "another computer" (one launcher for all
/// of them, since tests run side by side): the computers whose names hold `stand-in`. One whose name starts with
/// `closed` lets nobody in while a file of that name is in the temporary folder.
#[cfg(all(test, unix))]
pub(crate) fn stand_in() {
    ssh::set_launcher(Some(std::sync::Arc::new(|target: &ssh::Target| {
        let lock = std::env::temp_dir().join(&target.host);
        let refuse = format!("if [ -e '{}' ]; then echo 'me@host: Permission denied (publickey).' >&2; exit 255; fi; ", lock.display());
        target.host.contains("stand-in").then(|| ssh::stand_in_shell(if target.host.starts_with("closed") { &refuse } else { "" }))
    })));
}
