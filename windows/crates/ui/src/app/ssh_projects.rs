//! Adding a repository on another computer (#13): typed as `me@server:/srv/app`, reached with the system's ssh and the
//! user's keys, then listed like any other project.

use super::dialog::{DialogRequest, DialogStyle};
use super::App;
use crate::core::git;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::ssh::{self, Typed};
use crate::icons::Icon;

impl App {
    pub fn present_add_ssh_project(&mut self) {
        let last = self.settings.last_ssh_location.clone().unwrap_or_default();
        let request = DialogRequest::new(DialogStyle::Info, Icon::Globe, l("Add a Repository over SSH", "通过 SSH 添加仓库"), l("Add", "添加"))
            .message(l(
                "The computer and the folder, as for scp: me@server:/srv/app. A port goes in an address: ssh://me@server:2222/srv/app. DiffCode logs in with your SSH keys and agent and ~/.ssh/config.",
                "电脑和文件夹，写法和 scp 一样：me@server:/srv/app。带端口时写成 ssh://me@server:2222/srv/app。DiffCode 用你的 SSH 密钥、agent 和 ~/.ssh/config 登录。",
            ))
            .with_input("me@server:/srv/app", &last, |text| {
                Typed::parse(text).is_none().then(|| l("Type a computer and a folder: me@server:/srv/app", "请写电脑和文件夹：me@server:/srv/app"))
            })
            .answer(|app, answer| app.add_ssh_project(&answer.text));
        self.ask(request);
    }

    pub fn add_ssh_project(&mut self, text: &str) {
        let Some(typed) = Typed::parse(text) else { return };
        self.settings.last_ssh_location = Some(text.trim().to_string());
        self.settings.save();
        let host = typed.target.label();
        self.show_toast(lf!("Connecting to {host}…", "正在连接 {host}…"));
        // Asked for now: whatever failed before is tried again.
        ssh::retry(&typed.target);
        // Asked before going in, so a missing folder is told apart from one we may not enter, in our words rather than the
        // shell's.
        let folder = typed.shell_word();
        let script = format!("[ -d {folder} ] || exit 3; cd -- {folder} 2>/dev/null || exit 4; git rev-parse --show-toplevel");
        let target = typed.target.clone();
        self.jobs.spawn(move || ssh::run(&target, &script, None), move |app: &mut App, reply| app.ssh_project_found(typed, reply));
    }

    fn ssh_project_found(&mut self, typed: Typed, reply: Result<ssh::Reply, ssh::Error>) {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => return self.show_ssh_problem(error.message(), String::new(), Some(&typed.target)),
        };
        let top = reply.output_text().trim().to_string();
        if reply.status != 0 || !top.starts_with('/') {
            let (label, host, said) = (typed.label(), typed.target.label(), reply.error_text());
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
            return self.show_ssh_problem(message, detail, None);
        }
        let root = ssh::Location { target: typed.target, path: top }.to_path();
        if let Some(existing) = self.projects.iter().find(|p| ssh::location(&p.url) == ssh::location(&root)).map(|p| p.id) {
            self.select(existing);
            self.show_toast(l("Already in the list", "已经在列表里了"));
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
    }

    /// Why a repository over SSH could not be added, in a dialog: the reason can be long, and may hold a command to copy.
    fn show_ssh_problem(&mut self, message: String, detail: String, target: Option<&ssh::Target>) {
        let mut request =
            DialogRequest::new(DialogStyle::Caution, Icon::Warning, l("Could not add the repository", "无法添加这个仓库"), l("OK", "好"))
                .message(message)
                .notice();
        if !detail.is_empty() {
            request.output = Some(detail);
        }
        if let Some(target) = target {
            // Connecting once in a terminal is how a new computer's key is checked and accepted.
            let command = format!("ssh {}", target.arguments().join(" "));
            request.alternate_title = Some(lf!("Copy “{command}”", "复制“{command}”"));
            request.on_alternate = Some(Box::new(move |app: &mut App| app.copy_text(command)));
        }
        self.ask(request);
    }
}
