//! An AI tool of the user's own (#35): it writes the commit message for the ticked files, and reviews a commit in a
//! terminal. DiffCode keeps no keys and calls no service; the command does whatever it does.

use std::path::PathBuf;

use super::dialog::{DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::settings::MessageStyle;
use super::{App, AppCallback, MenuItem};
use crate::core::ai::{self, RunError};
use crate::core::commit::{self, PartialFile};
use crate::core::git::{self, CancelToken, FileChange};
use crate::core::lang::{is_chinese, l};
use crate::core::lf;
use crate::core::wsl;
use crate::icons::Icon;
use crate::terminal::{Shell, ShellKind};

/// Which commit box a message is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageTarget {
    Project(ProjectId),
    /// A group's, by its folder.
    Group(PathBuf),
}

/// The AI command writing a commit message: for which box, and how to stop it.
pub struct MessageGeneration {
    pub target: MessageTarget,
    cancel: CancelToken,
    /// Tells this run's answer from that of one stopped before it.
    serial: u64,
}

static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl App {
    /// The box the commit message goes in right now: the group's when a group's changes are in view.
    fn message_target(&self) -> Option<MessageTarget> {
        if let Some(folder) = self.group_in_view() {
            return Some(MessageTarget::Group(folder));
        }
        self.selected.map(MessageTarget::Project)
    }

    /// Whether the commit box `target` is waiting for the AI command.
    pub fn is_generating_message(&self, target: &MessageTarget) -> bool {
        self.message_generation.as_ref().is_some_and(|g| &g.target == target)
    }

    /// The name of the AI tool for the menus and the tooltips: "claude", or "AI" until one is chosen.
    pub fn ai_name(&self) -> String {
        self.settings.ai_command.as_deref().map(ai::name_of).unwrap_or_else(|| "AI".to_string())
    }

    /// The ticked files of project `id`: those with lines left out go in part, the rest as they are.
    pub fn ticked_parts(&self, id: ProjectId) -> (Vec<FileChange>, Vec<PartialFile>) {
        let Some(p) = self.project(id) else { return (Vec::new(), Vec::new()) };
        let targets = p.included_changes();
        let partial: Vec<PartialFile> = targets
            .iter()
            .filter_map(|c| {
                p.excluded_lines.get(&c.path).filter(|e| !e.is_empty()).map(|e| PartialFile { change: c.clone(), excluded: e.clone() })
            })
            .collect();
        let whole: Vec<FileChange> = targets.iter().filter(|c| p.excluded_lines.get(&c.path).is_none_or(|e| e.is_empty())).cloned().collect();
        (whole, partial)
    }

    /// Asks the AI command for a message for what would be committed, and puts it in the box. A second press while it
    /// runs stops it.
    pub fn generate_commit_message(&mut self) {
        let Some(target) = self.message_target() else { return };
        if let Some(running) = self.message_generation.take() {
            running.cancel.cancel();
            if running.target == target {
                return;
            }
        }
        let Some(command) = self.settings.ai_command.clone() else {
            self.edit_ai_command(Some(Box::new(|app: &mut App| app.generate_commit_message())));
            return;
        };
        let mut amend = false;
        let projects: Vec<ProjectId> = match &target {
            MessageTarget::Group(folder) => {
                self.group_projects(folder).into_iter().filter(|m| self.project(*m).is_some_and(|p| !p.included_changes().is_empty())).collect()
            }
            MessageTarget::Project(id) => {
                let Some(p) = self.project(*id) else { return };
                if let Some(operation) = p.status.operation {
                    let text = if operation == crate::core::remote::RepoOperation::Merge {
                        l("The merge has its message already", "合并已经有提交说明了")
                    } else {
                        let command = operation.command();
                        lf!("A {command} is in progress", "正在进行 {command}")
                    };
                    self.show_toast(text);
                    return;
                }
                amend = p.amend;
                if p.included_changes().is_empty() && !amend {
                    Vec::new()
                } else {
                    vec![*id]
                }
            }
        };
        if projects.is_empty() {
            self.show_toast(super::staging_actions::nothing_to_commit_hint(self.settings.use_staging_area));
            return;
        }
        // What was just typed is part of what gets committed, so of what the message describes.
        if !self.viewer.save_edits() {
            return;
        }
        let names: Vec<String> = match &target {
            MessageTarget::Group(folder) if projects.len() > 1 => projects.iter().map(|m| self.group_title(*m, folder)).collect(),
            _ => Vec::new(),
        };
        let work: Vec<(PathBuf, Vec<FileChange>, Vec<PartialFile>, bool)> = projects
            .iter()
            .filter_map(|m| {
                let (whole, partial) = self.ticked_parts(*m);
                self.project(*m).map(|p| (p.url.clone(), whole, partial, p.staging()))
            })
            .collect();
        let staging = work.iter().any(|w| w.3);
        let Some(root) = work.first().map(|w| w.0.clone()) else { return };
        let cancel = CancelToken::new();
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let job_root = root.clone();
        self.jobs.spawn(
            move || -> Result<(String, Vec<String>), RunError> {
                let mut diffs = Vec::new();
                for (number, (url, whole, partial, staged)) in work.iter().enumerate() {
                    // In the staging-area mode (#35), what the index has is what goes in.
                    let diff = if *staged { crate::core::staging::staged_diff(amend, url) } else { commit::pending_diff(whole, partial, amend, url) }
                        .map_err(|e| RunError::Failed { message: e.to_string(), output: String::new() })?;
                    if diff.is_empty() {
                        continue;
                    }
                    diffs.push(match names.get(number) {
                        Some(name) => format!("Repository {name}:\n\n{diff}"),
                        None => diff,
                    });
                }
                if diffs.is_empty() {
                    return Err(RunError::Failed {
                        message: if staging {
                            l("What is staged has no changes to describe.", "暂存区里没有可描述的改动。")
                        } else {
                            l("The ticked files have no changes to describe.", "勾选的文件里没有可描述的改动。")
                        },
                        output: String::new(),
                    });
                }
                let recent = git::run_string(&job_root, ["log", "--no-merges", "-n", "10", "--format=%s"]).unwrap_or_default();
                Ok((diffs.join("\n"), recent.lines().map(str::to_string).collect()))
            },
            move |app: &mut App, result| {
                if !app.message_generation.as_ref().is_some_and(|g| g.serial == serial) {
                    return;
                }
                match result {
                    Ok((diff, recent)) if diff.len() > ai::ASK_ABOVE => app.ask_to_send_diff(serial, command, root, diff, recent),
                    Ok((diff, recent)) => app.write_message(serial, command, root, diff, recent, ai::DIFF_LIMIT),
                    Err(RunError::Cancelled) => app.message_generation = None,
                    Err(RunError::Failed { message, output }) => {
                        app.message_generation = None;
                        app.ai_failed(&command, message, output);
                    }
                }
            },
        );
        self.message_generation = Some(MessageGeneration { target, cancel, serial });
    }

    /// A large diff (#54): asks whether to send all of it (up to `DIFF_LIMIT`) or only its start, which is quicker.
    /// The commit box keeps waiting meanwhile; Cancel ends the run.
    fn ask_to_send_diff(&mut self, serial: u64, command: String, root: PathBuf, diff: String, recent: Vec<String>) {
        let tool = ai::name_of(&command);
        let size = ai::kilobytes(diff.len());
        let short = ai::kilobytes(ai::ASK_ABOVE);
        let most = ai::kilobytes(ai::DIFF_LIMIT);
        let whole = diff.len() <= ai::DIFF_LIMIT;
        let mut request = DialogRequest::new(
            DialogStyle::Info,
            Icon::TextGrammarWand,
            lf!("Send {size} of changes to {tool}?", "要把 {size} 的改动交给 {tool} 吗？"),
            if whole { l("Send All", "全部发送") } else { lf!("Send the First {most}", "发送前 {most}") },
        );
        let mut message = lf!(
            "The more it reads, the longer it takes. The first {short} is quicker, but the message may leave out what comes after it.",
            "改动越多，生成越慢。只发前 {short} 会快一些，但提交说明可能漏掉后面的改动。"
        );
        if !whole {
            message = lf!("At most the first {most} is ever sent. ", "最多只会发送前 {most}。") + &message;
        }
        request.message = message;
        let (alt_command, alt_root, alt_diff, alt_recent) = (command.clone(), root.clone(), diff.clone(), recent.clone());
        request.on_confirm = Some(Box::new(move |app: &mut App| app.write_message(serial, command, root, diff, recent, ai::DIFF_LIMIT)));
        request.alternate_title = Some(lf!("First {short} Only", "只发前 {short}"));
        request.on_alternate =
            Some(Box::new(move |app: &mut App| app.write_message(serial, alt_command, alt_root, alt_diff, alt_recent, ai::ASK_ABOVE)));
        request.on_cancel = Some(Box::new(move |app: &mut App| {
            if app.message_generation.as_ref().is_some_and(|g| g.serial == serial) {
                app.message_generation = None;
            }
        }));
        self.ask(request);
    }

    /// Runs the AI command on the prompt for `diff`, cut past `limit`, and puts what it writes in the box.
    fn write_message(&mut self, serial: u64, command: String, root: PathBuf, diff: String, recent: Vec<String>, limit: usize) {
        let Some(generation) = self.message_generation.as_ref().filter(|g| g.serial == serial) else { return };
        let token = generation.cancel.clone();
        let done_target = generation.target.clone();
        let chinese = is_chinese();
        let format = self.settings.message_format();
        let job_command = command.clone();
        self.jobs.spawn(
            move || -> Result<String, RunError> {
                let prompt = ai::message_prompt(&diff, &recent, chinese, limit, &format);
                let output = ai::run(&job_command, prompt.as_bytes(), &root, &token)?;
                ai::message_from(&output).ok_or_else(|| {
                    let tool = ai::name_of(&job_command);
                    RunError::Failed { message: lf!("“{tool}” printed nothing.", "“{tool}”没有输出任何内容。"), output: String::new() }
                })
            },
            move |app: &mut App, result| {
                if !app.message_generation.as_ref().is_some_and(|g| g.serial == serial) {
                    return;
                }
                app.message_generation = None;
                match result {
                    Ok(message) => app.message_generated(message, done_target),
                    Err(RunError::Cancelled) => {}
                    Err(RunError::Failed { message, output }) => app.ai_failed(&command, message, output),
                }
            },
        );
    }

    fn message_generated(&mut self, message: String, target: MessageTarget) {
        let previous = self.commit_message_for(&target);
        self.set_commit_message_for(&target, &message);
        let name = self.ai_name();
        let text = lf!("Commit message written by {name}", "{name} 写好了提交说明");
        if previous.trim().is_empty() || previous == message {
            self.show_toast(text);
        } else {
            self.show_toast_action(text, l("Undo", "撤销"), move |app| {
                if app.commit_message_for(&target) == message {
                    app.set_commit_message_for(&target, &previous);
                }
            });
        }
    }

    fn commit_message_for(&mut self, target: &MessageTarget) -> String {
        match target {
            MessageTarget::Group(folder) => self.group_message_text(folder),
            MessageTarget::Project(id) => self.project(*id).map(|p| p.commit_message.text.clone()).unwrap_or_default(),
        }
    }

    fn set_commit_message_for(&mut self, target: &MessageTarget, text: &str) {
        match target {
            MessageTarget::Group(folder) => self.group_message(folder).set_text(text),
            MessageTarget::Project(id) => {
                if let Some(p) = self.project_mut(*id) {
                    p.commit_message.set_text(text);
                }
            }
        }
    }

    /// The command failed or printed nothing useful: what it said, and a way to change it.
    fn ai_failed(&mut self, command: &str, message: String, output: String) {
        let tool = ai::name_of(command);
        let mut request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Warning,
            lf!("{tool} could not write a commit message", "{tool} 没能写出提交说明"),
            l("Change Command…", "更换命令…"),
        )
        .message(message)
        .confirm(|app| app.edit_ai_command(None));
        if !output.is_empty() {
            let start = output.len().saturating_sub(4000);
            let start = (start..output.len()).find(|&i| output.is_char_boundary(i)).unwrap_or(0);
            request.output = Some(output[start..].to_string());
        }
        request.cancel_title = Some(l("Close", "关闭"));
        self.ask(request);
    }

    /// Asks for the AI command, starting from the one in use. An empty line turns the AI off.
    pub fn edit_ai_command(&mut self, then: Option<AppCallback>) {
        let confirm = if then.is_some() { l("Continue", "继续") } else { l("Save", "保存") };
        let text = self.settings.ai_command.clone().unwrap_or_default();
        let request = DialogRequest::new(DialogStyle::Info, Icon::TextGrammarWand, l("AI command", "AI 命令"), confirm)
            .message(l(
                "A command that reads a prompt on its input and prints the answer, such as claude -p or codex exec -. \
                 It runs in the repository; DiffCode itself stores no keys and sends nothing anywhere.",
                "一条从标准输入读取提示词、输出回答的命令，例如 claude -p 或 codex exec -。\
                 它在仓库目录中运行；DiffCode 本身不保存任何密钥，也不向任何地方发送数据。",
            ))
            .with_input("claude -p", &text, |_| None)
            .answer(move |app, answer| {
                app.set_ai_command(Some(answer.text));
                if app.settings.ai_command.is_some() {
                    if let Some(then) = then {
                        then(app);
                    }
                }
            });
        self.ask(request);
    }

    pub fn set_ai_command(&mut self, command: Option<String>) {
        let line = command.map(|c| c.trim().to_string()).unwrap_or_default();
        self.settings.ai_command = (!line.is_empty()).then_some(line);
        self.settings.save();
    }

    /// How generated commit messages are written (#123). Choosing the user's own requirements before any are written
    /// asks for them.
    pub fn set_message_style(&mut self, style: MessageStyle) {
        if style == MessageStyle::Custom && self.settings.message_requirements.is_empty() {
            return self.edit_message_requirements();
        }
        self.settings.message_style = style;
        self.settings.save();
    }

    /// Asks for the user's requirements, a few lines of text. Left empty, messages follow the recent commits again.
    pub fn edit_message_requirements(&mut self) {
        let request = DialogRequest::new(
            DialogStyle::Info,
            Icon::TextGrammarWand,
            l("Commit message requirements", "提交信息要求"),
            l("Save", "保存"),
        )
        .message(l(
            "What generated messages have to follow, in your own words. Leave it empty to follow the repository's recent commits.",
            "生成的提交信息要遵守的规则，用你自己的话写。留空则照仓库最近的提交来写。",
        ))
        .with_lines(
            l("Start with the issue number, such as ABC-123", "开头带任务号，例如 ABC-123"),
            &self.settings.message_requirements,
            5,
        )
        .answer(|app, answer| app.set_message_requirements(&answer.text));
        self.ask(request);
    }

    pub fn set_message_requirements(&mut self, text: &str) {
        self.settings.message_requirements = text.trim().to_string();
        self.settings.message_style = if self.settings.message_requirements.is_empty() { MessageStyle::Recent } else { MessageStyle::Custom };
        self.settings.save();
    }

    // MARK: Review

    /// "Review with claude" for a commit's menu.
    pub fn review_item(&self, hash: &str, short: &str, id: ProjectId) -> MenuItem {
        let (hash, short) = (hash.to_string(), short.to_string());
        let name = self.ai_name();
        MenuItem::new(lf!("Review with {name}", "用 {name} 审查"), move |app| app.review_commit(hash, short, id))
    }

    pub fn review_last_commit(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        match commit::head(&url) {
            Ok(head) => {
                let short: String = head.chars().take(7).collect();
                self.review_commit(head, short, id);
            }
            Err(_) => self.show_toast(l("There are no commits yet", "还没有提交")),
        }
    }

    /// Opens a terminal in which the AI command reviews the commit `hash`: the commit goes to it, with what to look
    /// for, on its input, and the usual shell follows when it is done, for asking more.
    pub fn review_commit(&mut self, hash: String, short: String, id: ProjectId) {
        let Some(command) = self.settings.ai_command.clone() else {
            self.edit_ai_command(Some(Box::new(move |app: &mut App| app.review_commit(hash, short, id))));
            return;
        };
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let chinese = is_chinese();
        let name = ai::name_of(&command);
        let banner = lf!("Reviewing {short} with {name}…", "正在用 {name} 审查 {short}…");
        self.jobs.spawn(
            move || -> Result<(Shell, bool), String> {
                // A merge as the changes it brought to its first parent; `-m` for gits older than 2.31.
                let args = ["show", "-m", "--first-parent", "--no-ext-diff", "--stat", "--patch", "-M", "--format=fuller", hash.as_str()];
                let shown = git::run_string(&url, args).map_err(|e| e.to_string())?;
                let file = if crate::core::ssh::is_remote(&url) {
                    // On another computer (#13) the tool runs here: the prompt goes beside DiffCode's own scratch files.
                    let folder = crate::core::diff::scratch_directory().join("review").join(crate::core::diff::unique_name());
                    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
                    folder.join(ai::REVIEW_FILE)
                } else {
                    let git_path = git::run_string(&url, ["rev-parse", "--git-path", ai::REVIEW_FILE]).map_err(|e| e.to_string())?;
                    git::resolved_path_from_git(&url, git_path.trim_end_matches(['\r', '\n']))
                };
                std::fs::write(&file, ai::review_prompt(&shown, chinese)).map_err(|e| e.to_string())?;
                let file_text = file.to_string_lossy().into_owned();
                Ok(review_shell(&command, &url, &file_text, &banner))
            },
            move |app: &mut App, result| match result {
                Ok((shell, raw)) => {
                    app.open_terminal_running(id, shell, raw);
                }
                Err(e) => app.show_toast(lf!("Could not prepare the review: {e}", "没能准备审查：{e}")),
            },
        );
    }
}

/// What the terminal runs for a review of the prompt in `file`, and whether its arguments go on the command line as
/// they are: in WSL and on Linux `sh`, on Windows `cmd.exe`, then the shell a terminal there usually has.
fn review_shell(command: &str, dir: &std::path::Path, file: &str, banner: &str) -> (Shell, bool) {
    if let Some(at) = wsl::location(dir) {
        let linux = at.linux_path(file).unwrap_or_else(|| file.to_string());
        let line = ai::review_line_sh(command, &linux, ai::login_path(Some(&at.distro)).as_deref(), banner);
        let args = ["-d", &at.distro, "--cd", &at.linux, "--exec", "sh", "-c", &line].iter().map(|s| s.to_string()).collect();
        return (Shell { program: "wsl.exe".into(), args, kind: ShellKind::Posix }, false);
    }
    if cfg!(windows) {
        let usual = Shell::default_shell();
        let then = (usual.kind != ShellKind::Cmd).then(|| {
            std::iter::once(format!("\"{}\"", usual.program)).chain(usual.args.iter().cloned()).collect::<Vec<_>>().join(" ")
        });
        let program = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
        let args = vec!["/d".into(), "/s".into(), "/k".into(), ai::review_line_cmd(command, file, then.as_deref(), banner)];
        return (Shell { program, args, kind: ShellKind::Cmd }, true);
    }
    let line = ai::review_line_sh(command, file, ai::login_path(None).as_deref(), banner);
    (Shell { program: "/bin/sh".into(), args: vec!["-c".into(), line], kind: ShellKind::Posix }, false)
}
