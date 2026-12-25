//! AI for commits (#35, #123), only ever at the user's click. A command of the user's own writes the commit message for
//! the ticked files, and reviews a commit in a terminal; what it talks to is its own business. Or a service with an
//! OpenAI-compatible API, which the user gave an address, a model and a key, writes the message.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use super::dialog::{DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::settings::{AiTool, MessageStyle};
use super::{App, AppCallback, MenuItem, Popup};
use crate::ai_api::{self, ApiKey, Endpoint, HttpPost, KeyPlace, KeyStore};
use crate::core::ai::{self, RunError};
use crate::core::commit::{self, PartialFile};
use crate::core::git::{self, CancelToken, FileChange};
use crate::core::lang::{is_chinese, l};
use crate::core::lf;
use crate::core::withheld;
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

/// What reaches an AI service: the platform's way to send a request, and the store its key is in.
pub struct AiWeb {
    pub post: Option<HttpPost>,
    pub keys: Arc<dyn KeyStore>,
}

/// The AI writing a commit message for one box, and how to stop it.
pub struct MessageGeneration {
    pub target: MessageTarget,
    cancel: CancelToken,
    /// Tells this run's answer from that of one stopped before it.
    serial: u64,
    /// What writes: "claude", or a service's model.
    name: String,
    /// When it was given the changes; None while they are read, and while the user is asked how much of them it gets.
    writing_since: Option<Instant>,
    /// What a command prints meanwhile (#169).
    progress: ai::Progress,
}

impl MessageGeneration {
    /// What the commit box says of it (#169): "claude is writing · 23 s".
    pub fn status(&self) -> String {
        let Some(since) = self.writing_since else { return l("Reading the changes…", "正在读取改动…") };
        let (name, time) = (&self.name, duration(since.elapsed().as_secs()));
        lf!("{name} is writing · {time}", "{name} 正在写 · {time}")
    }

    /// The newest line a command printed; a service prints nothing.
    pub fn newest_line(&self) -> Option<String> {
        self.progress.line()
    }
}

/// "23 s", "1 min 5 s".
fn duration(seconds: u64) -> String {
    let (minutes, seconds) = (seconds / 60, seconds % 60);
    if minutes == 0 {
        return lf!("{seconds} s", "{seconds} 秒");
    }
    lf!("{minutes} min {seconds} s", "{minutes} 分 {seconds} 秒")
}

static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// The service's answer to `prompt`, with the key from the system's store when one was saved.
fn ask_service(
    api: &Endpoint,
    has_key: bool,
    web: Option<(Option<HttpPost>, Arc<dyn KeyStore>)>,
    prompt: &str,
    token: &CancelToken,
) -> Result<String, RunError> {
    let failed = |message: String, output: String| RunError::Failed { message, output };
    let Some((Some(post), keys)) = web else {
        return Err(failed(l("DiffCode needs the curl program to reach an API. Install it and try again.", "DiffCode 通过 curl 访问接口，请先安装 curl。"), String::new()));
    };
    let key = if has_key {
        let account = api.account().map_err(|e| failed(e, String::new()))?;
        let read = keys.read(&account).map_err(|e| failed(l("The saved key could not be read.", "没能读取保存的密钥。"), e))?;
        Some(read.ok_or_else(|| failed(l("The saved key is gone. Enter it again in the API settings.", "保存的密钥不见了。请在接口设置里重新填写。"), String::new()))?)
    } else {
        None
    };
    if token.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    ai_api::ask(api, key, prompt, &post, token)
}

impl App {
    /// The box the commit message goes in right now: the group's when a group's changes are in view.
    fn message_target(&self) -> Option<MessageTarget> {
        if let Some(folder) = self.group_in_view() {
            return Some(MessageTarget::Group(folder));
        }
        self.selected.map(MessageTarget::Project)
    }

    /// Whether the commit box `target` is waiting for the AI.
    pub fn is_generating_message(&self, target: &MessageTarget) -> bool {
        self.message_generation(target).is_some()
    }

    /// The AI writing for the commit box `target`.
    pub fn message_generation(&self, target: &MessageTarget) -> Option<&MessageGeneration> {
        self.message_generations.iter().find(|g| &g.target == target)
    }

    /// Stops the AI writing for the box `target`; false when it was not.
    pub fn stop_generating_message(&mut self, target: &MessageTarget) -> bool {
        let Some(at) = self.message_generations.iter().position(|g| &g.target == target) else { return false };
        let running = self.message_generations.remove(at);
        running.cancel.cancel();
        // With what it still had to ask.
        self.waiting_questions.retain(|(serial, _)| *serial != running.serial);
        true
    }

    /// Whether the run `serial` goes on: one that was stopped is not waited for.
    fn is_running(&self, serial: u64) -> bool {
        self.message_generations.iter().any(|g| g.serial == serial)
    }

    /// Takes the run `serial` off the list as it ends; false for one that was stopped.
    fn end_generation(&mut self, serial: u64) -> bool {
        let running = self.is_running(serial);
        self.message_generations.retain(|g| g.serial != serial);
        running
    }

    /// Whose commit box it is, to say so; None for the one on screen, which needs no telling.
    fn owner_of(&self, target: &MessageTarget) -> Option<String> {
        if self.message_target().as_ref() == Some(target) {
            return None;
        }
        match target {
            MessageTarget::Group(folder) => Some(self.group_name(folder)),
            MessageTarget::Project(id) => self.project(*id).map(|p| p.name.clone()),
        }
    }

    /// Whether a question may come up by itself: not while one is being answered, nor over a popup the user opened. The
    /// Git graph stays open under it (#84).
    fn may_ask(&self) -> bool {
        self.popup.is_none_or(|p| p == Popup::GitGraph)
    }

    /// Whether something waits to be asked, and may be now.
    pub(super) fn asks_next(&self) -> bool {
        !self.waiting_questions.is_empty() && self.may_ask()
    }

    /// Asks what has waited longest, once nothing else is asked.
    pub(super) fn ask_next(&mut self) {
        if self.may_ask() {
            if let Some((_, ask)) = self.waiting_questions.pop_front() {
                ask(self);
            }
        }
    }

    /// Asks something for the run `serial`, in its turn. Nobody clicked for it just now: it must not take away a question
    /// that is being answered, another project's among them (#161).
    fn ask_in_turn(&mut self, serial: u64, ask: impl FnOnce(&mut App) + 'static) {
        self.waiting_questions.push_back((serial, Box::new(ask)));
        self.ask_next();
    }

    /// The name of what writes commit messages, for the tooltips: "claude", a service's model, or "AI" until one is
    /// chosen.
    pub fn ai_name(&self) -> String {
        self.settings.ai_tool().map_or_else(|| "AI".to_string(), |tool| tool.name())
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

    /// Asks the AI for a message for what would be committed, and puts it in the box. A second press while it
    /// runs stops it. What it is writing for other projects goes on (#161).
    pub fn generate_commit_message(&mut self) {
        let Some(target) = self.message_target() else { return };
        if self.stop_generating_message(&target) {
            return;
        }
        let Some(tool) = self.settings.ai_tool() else {
            self.ask_for_ai();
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
        // In the staging-area mode (#35), what the index has is what goes in, or what it has of the folder the project is
        // narrowed to.
        struct Part {
            url: PathBuf,
            whole: Vec<FileChange>,
            partial: Vec<PartialFile>,
            staged: Option<Option<Vec<FileChange>>>,
        }
        let work: Vec<Part> = projects
            .iter()
            .filter_map(|m| {
                let (whole, partial) = self.ticked_parts(*m);
                self.project(*m).map(|p| Part { url: p.url.clone(), whole, partial, staged: p.staging().then(|| p.staged_alone()) })
            })
            .collect();
        let staging = work.iter().any(|w| w.staged.is_some());
        let Some(root) = work.first().map(|w| w.url.clone()) else { return };
        let cancel = CancelToken::new();
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = tool.name();
        let (job_root, done_target) = (root.clone(), target.clone());
        self.jobs.spawn(
            move || -> Result<(String, Vec<String>), RunError> {
                let mut diffs = Vec::new();
                for (number, part) in work.iter().enumerate() {
                    let diff = match &part.staged {
                        Some(only) => crate::core::staging::staged_diff(only.as_deref(), amend, &part.url),
                        None => commit::pending_diff(&part.whole, &part.partial, amend, &part.url),
                    }
                    .map_err(|e| RunError::Failed { message: e.to_string(), output: String::new() })?;
                    if diff.is_empty() {
                        continue;
                    }
                    // Keys and passwords stay here (#149).
                    let diff = withheld::from_diff(&diff);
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
                if !app.is_running(serial) {
                    return;
                }
                match result {
                    Ok((diff, recent)) if diff.len() > ai::ASK_ABOVE => {
                        app.ask_in_turn(serial, move |app| app.ask_to_send_diff(serial, tool, root, diff, recent));
                    }
                    Ok((diff, recent)) => app.write_message(serial, tool, root, diff, recent, ai::DIFF_LIMIT),
                    Err(error) => app.message_not_generated(serial, tool, done_target, error),
                }
            },
        );
        self.message_generations.push(MessageGeneration {
            target,
            cancel,
            serial,
            name,
            writing_since: None,
            progress: ai::Progress::default(),
        });
    }

    /// A large diff (#54): asks whether to send all of it (up to `DIFF_LIMIT`) or only its start, which is quicker.
    /// The commit box keeps waiting meanwhile; Cancel ends the run.
    fn ask_to_send_diff(&mut self, serial: u64, tool: AiTool, root: PathBuf, diff: String, recent: Vec<String>) {
        let name = tool.name();
        let owner = self.message_generations.iter().find(|g| g.serial == serial).and_then(|g| self.owner_of(&g.target));
        let size = ai::kilobytes(diff.len());
        let short = ai::kilobytes(ai::ASK_ABOVE);
        let most = ai::kilobytes(ai::DIFF_LIMIT);
        let whole = diff.len() <= ai::DIFF_LIMIT;
        let mut request = DialogRequest::new(
            DialogStyle::Info,
            Icon::TextGrammarWand,
            match owner {
                Some(owner) => lf!("Send {size} of changes in {owner} to {name}?", "要把 {owner} 里 {size} 的改动交给 {name} 吗？"),
                None => lf!("Send {size} of changes to {name}?", "要把 {size} 的改动交给 {name} 吗？"),
            },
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
        let (alt_tool, alt_root, alt_diff, alt_recent) = (tool.clone(), root.clone(), diff.clone(), recent.clone());
        request.on_confirm = Some(Box::new(move |app: &mut App| app.write_message(serial, tool, root, diff, recent, ai::DIFF_LIMIT)));
        request.alternate_title = Some(lf!("First {short} Only", "只发前 {short}"));
        request.on_alternate =
            Some(Box::new(move |app: &mut App| app.write_message(serial, alt_tool, alt_root, alt_diff, alt_recent, ai::ASK_ABOVE)));
        request.on_cancel = Some(Box::new(move |app: &mut App| {
            app.end_generation(serial);
        }));
        self.ask(request);
    }

    /// Hands the AI the prompt for `diff`, cut past `limit`, and puts what it writes in the box. A command and a service
    /// get the same prompt.
    fn write_message(&mut self, serial: u64, tool: AiTool, root: PathBuf, diff: String, recent: Vec<String>, limit: usize) {
        let Some(generation) = self.message_generations.iter_mut().find(|g| g.serial == serial) else { return };
        generation.writing_since = Some(Instant::now());
        let (token, progress) = (generation.cancel.clone(), generation.progress.clone());
        let done_target = generation.target.clone();
        let chinese = is_chinese();
        let format = self.settings.message_format();
        let job_tool = tool.clone();
        // The key is fetched from its store only now, for this one request, and only when there is one.
        let has_key = self.settings.ai_key_place.is_some();
        let web = self.ai_web.as_ref().map(|w| (w.post.clone(), w.keys.clone()));
        self.jobs.spawn(
            move || -> Result<String, RunError> {
                let prompt = ai::message_prompt(&diff, &recent, chinese, limit, &format);
                let output = match &job_tool {
                    AiTool::Command(command) => ai::run(command, prompt.as_bytes(), &root, &token, &progress)?,
                    AiTool::Api(api) => ask_service(api, has_key, web, &prompt, &token)?,
                };
                ai::message_from(&output).ok_or_else(|| {
                    let tool = job_tool.name();
                    RunError::Failed { message: lf!("“{tool}” printed nothing.", "“{tool}”没有输出任何内容。"), output: String::new() }
                })
            },
            move |app: &mut App, result| match result {
                Ok(message) if app.end_generation(serial) => app.message_generated(message, &tool, done_target),
                Ok(_) => {}
                Err(error) => app.message_not_generated(serial, tool, done_target, error),
            },
        );
    }

    fn message_generated(&mut self, message: String, tool: &AiTool, target: MessageTarget) {
        let previous = self.commit_message_for(&target);
        self.set_commit_message_for(&target, &message);
        let name = tool.name();
        let text = match self.owner_of(&target) {
            Some(owner) => lf!("Commit message for {owner} written by {name}", "{name} 写好了 {owner} 的提交说明"),
            None => lf!("Commit message written by {name}", "{name} 写好了提交说明"),
        };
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

    /// The run `serial` ended without a message. Nothing to say about one that was stopped.
    fn message_not_generated(&mut self, serial: u64, tool: AiTool, target: MessageTarget, error: RunError) {
        if !self.end_generation(serial) {
            return;
        }
        if let RunError::Failed { message, output } = error {
            self.ask_in_turn(serial, move |app| app.ai_failed(&tool, &target, message, output));
        }
    }

    /// The AI failed or answered nothing useful: what it said, and a way to change it.
    fn ai_failed(&mut self, tool: &AiTool, target: &MessageTarget, message: String, output: String) {
        let is_api = matches!(tool, AiTool::Api(_));
        let tool = tool.name();
        let mut request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Warning,
            match self.owner_of(target) {
                Some(owner) => lf!("{tool} could not write a commit message for {owner}", "{tool} 没能写出 {owner} 的提交说明"),
                None => lf!("{tool} could not write a commit message", "{tool} 没能写出提交说明"),
            },
            if is_api { l("API Settings…", "接口设置…") } else { l("Change Command…", "更换命令…") },
        )
        .message(message)
        .confirm(move |app| if is_api { app.edit_ai_api(None) } else { app.edit_ai_command(None) });
        if !output.is_empty() {
            let start = output.len().saturating_sub(4000);
            let start = (start..output.len()).find(|&i| output.is_char_boundary(i)).unwrap_or(0);
            request.output = Some(output[start..].to_string());
        }
        request.cancel_title = Some(l("Close", "关闭"));
        self.ask(request);
    }

    /// The first ✨: asks for a command, with a service's API as the other way, and then writes the message.
    fn ask_for_ai(&mut self) {
        let mut request = self.ai_command_request(Some(Box::new(|app: &mut App| app.generate_commit_message())));
        request.alternate_title = Some(l("Use an API…", "改用 API…"));
        request.on_alternate =
            Some(Box::new(|app: &mut App| app.edit_ai_api(Some(Box::new(|app: &mut App| app.generate_commit_message())))));
        self.ask(request);
    }

    /// Asks for the AI command, starting from the one in use. An empty line turns the AI off.
    pub fn edit_ai_command(&mut self, then: Option<AppCallback>) {
        let request = self.ai_command_request(then);
        self.ask(request);
    }

    fn ai_command_request(&self, then: Option<AppCallback>) -> DialogRequest {
        let confirm = if then.is_some() { l("Continue", "继续") } else { l("Save", "保存") };
        let text = self.settings.ai_command.clone().unwrap_or_default();
        DialogRequest::new(DialogStyle::Info, Icon::TextGrammarWand, l("AI command", "AI 命令"), confirm)
            .message(l(
                "A command that reads a prompt on its input and prints the answer, such as claude -p or codex exec -. \
                 It runs in the repository, only when you ask; it uses its own sign-in, and what it sends is up to it.",
                "一条从标准输入读取提示词、输出回答的命令，例如 claude -p 或 codex exec -。\
                 它在仓库目录中运行，只在你点的时候运行；登录和发送到哪里由命令自己决定。",
            ))
            .with_input("claude -p", &text, |_| None)
            .answer(move |app, answer| {
                app.set_ai_command(Some(answer.text));
                if app.settings.ai_command.is_some() {
                    if let Some(then) = then {
                        then(app);
                    }
                }
            })
    }

    pub fn set_ai_command(&mut self, command: Option<String>) {
        let line = command.map(|c| c.trim().to_string()).unwrap_or_default();
        self.settings.ai_command = (!line.is_empty()).then_some(line);
        self.settings.ai_uses_api = false;
        self.settings.save();
    }

    /// Back to the service set up before.
    pub fn use_ai_api(&mut self) {
        self.settings.ai_uses_api = self.settings.ai_api.is_some();
        self.settings.save();
    }

    /// Asks for a service with an OpenAI-compatible API (#123): its address, the model, and the key when it needs one.
    /// A key saved before is not shown; left empty, it stays. An empty address removes the service and its key.
    pub fn edit_ai_api(&mut self, then: Option<AppCallback>) {
        let confirm = if then.is_some() { l("Continue", "继续") } else { l("Save", "保存") };
        let current = self.settings.ai_api.clone();
        let (address, model) = current.as_ref().map_or(("", ""), |api| (api.address.as_str(), api.model.as_str()));
        let key_hint = match &current {
            Some(api) if self.settings.ai_key_place.is_some() => {
                let host = api.host();
                lf!("Saved for {host}; leave empty to keep it", "已为 {host} 保存，留空则不变")
            }
            _ => l("Leave empty if the service needs none, as Ollama", "不需要密钥的服务（如 Ollama）可以留空"),
        };
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::TextGrammarWand, l("AI service", "AI 接口"), confirm)
            .message(l(
                "A service with an OpenAI-compatible API, such as DeepSeek, Kimi, Qwen, OpenRouter, or Ollama on this computer. \
                 Each time you click ✨, the changes to be committed are sent there, and nothing at any other time.",
                "兼容 OpenAI 接口的服务，例如 DeepSeek、Kimi、通义千问、OpenRouter，或本机的 Ollama。\
                 每次点 ✨ 时，把要提交的改动发给它；其他时候不发送任何内容。",
            ))
            .with_two_inputs(
                (&l("Address", "地址"), "https://api.deepseek.com", address),
                (&l("Model", "模型"), "deepseek-flash", model),
                |text| if text.is_empty() { None } else { ai_api::chat_url(text).err() },
                |text| text.is_empty().then(|| l("Enter the model's name", "填写模型名")),
            )
            .with_more_input((&l("Key", "密钥"), &key_hint, ""), ApiKey::problem)
            .last_is_secret()
            .answer(move |app, answer| {
                let key = answer.more_texts.first().and_then(|text| ApiKey::new(text));
                app.set_ai_api(&answer.text, &answer.second_text, key, then);
            });
        request.width = Some(480.0);
        self.ask(request);
    }

    /// Saves the service, its key in the system's store first: settings.ini only says that there is one. A key belongs
    /// to the address it was typed for: with another service's address it is deleted, never sent there.
    pub fn set_ai_api(&mut self, address: &str, model: &str, key: Option<ApiKey>, then: Option<AppCallback>) {
        let Some(keys) = self.ai_web.as_ref().map(|w| w.keys.clone()) else { return };
        let saved = self.settings.ai_key_place;
        let before = self.settings.ai_api.as_ref().and_then(|api| api.account().ok());
        let next = (!address.trim().is_empty()).then(|| Endpoint { address: address.trim().to_string(), model: model.trim().to_string() });
        let account = match next.as_ref().map(Endpoint::account) {
            Some(Ok(account)) => Some(account),
            Some(Err(problem)) => return self.show_toast(problem),
            None => None,
        };
        let same = before == account;
        let old = before.filter(|_| !same && saved.is_some());
        if key.is_none() && old.is_none() {
            return self.finish_ai_api(next, if same { saved } else { None }, then);
        }
        self.jobs.spawn(
            move || -> Result<(Option<KeyPlace>, Option<String>), String> {
                let place = match (&key, &account) {
                    (Some(key), Some(account)) => Some(keys.save(account, key)?),
                    _ => None,
                };
                let left = old.and_then(|old| keys.delete(&old).err());
                Ok((if key.is_none() && same { saved } else { place }, left))
            },
            move |app: &mut App, result| match result {
                Ok((place, left)) => {
                    if let Some(e) = left {
                        app.show_toast(lf!("The old key could not be deleted: {e}", "旧的密钥没能删除：{e}"));
                    }
                    app.finish_ai_api(next, place, then);
                }
                Err(e) => app.show_failure(l("The key could not be saved", "密钥没能保存"), &e, None),
            },
        );
    }

    fn finish_ai_api(&mut self, api: Option<Endpoint>, place: Option<KeyPlace>, then: Option<AppCallback>) {
        self.settings.ai_uses_api = api.is_some();
        self.settings.ai_key_place = place.filter(|_| api.is_some());
        self.settings.ai_api = api;
        self.settings.save();
        if let (true, Some(then)) = (self.settings.ai_uses_api, then) {
            then(self);
        }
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

    /// "Review with claude" for a commit's menu; None with only a service set up, which cannot look into the repository.
    pub fn review_item(&self, hash: &str, short: &str, id: ProjectId) -> Option<MenuItem> {
        if !self.settings.offers_review() {
            return None;
        }
        let (hash, short) = (hash.to_string(), short.to_string());
        let name = self.settings.ai_command.as_deref().map_or_else(|| "AI".to_string(), ai::name_of);
        Some(MenuItem::new(lf!("Review with {name}", "用 {name} 审查"), move |app| app.review_commit(hash, short, id)))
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
                std::fs::write(&file, ai::review_prompt(&withheld::from_diff(&shown), chinese)).map_err(|e| e.to_string())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_api::MemoryKeys;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Mutex;
    use std::time::Duration;

    fn git(root: &Path, args: &[&str]) {
        assert!(Command::new("git").args(args).current_dir(root).status().unwrap().success(), "git {args:?}");
    }

    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out: {what}");
    }

    /// Repository `name` in `dir`, with one file changed to say its name.
    fn changed_repository(dir: &Path, name: &str) -> PathBuf {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Test Author"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("notes.txt"), "one\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "Start"]);
        std::fs::write(root.join("notes.txt"), format!("this is {name}\n")).unwrap();
        root
    }

    /// What a service that waits to be told to answer has been asked, and which answers it may give.
    #[derive(Default)]
    struct Slow {
        asked: Mutex<Vec<&'static str>>,
        may_answer: Mutex<Vec<&'static str>>,
        fails: Mutex<Vec<&'static str>>,
        stopped: Mutex<Vec<&'static str>>,
    }

    impl Slow {
        fn has_asked(&self, name: &str) -> bool {
            self.asked.lock().unwrap().contains(&name)
        }

        fn was_stopped(&self, name: &str) -> bool {
            self.stopped.lock().unwrap().contains(&name)
        }

        fn go_on(&self, name: &'static str) {
            self.may_answer.lock().unwrap().push(name);
        }
    }

    /// The repositories "shop" (1) and "blog" (2), and a service that answers "Message for shop" when told to.
    fn two_projects(dir: &Path) -> (App, Arc<Slow>) {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        app.projects = vec![Project::new(1, changed_repository(dir, "shop")), Project::new(2, changed_repository(dir, "blog"))];
        app.next_project_id = 3;
        app.selected = Some(1);
        app.projects[0].refresh();
        app.projects[1].refresh();
        wait(&mut app, "the changes", |a| a.projects.iter().all(|p| p.included_changes().len() == 1));
        let slow = Arc::new(Slow::default());
        let service = slow.clone();
        let post: HttpPost = Arc::new(move |request, cancel| {
            let body = String::from_utf8(request.body.clone()).unwrap();
            let name = ["shop", "blog"].into_iter().find(|n| body.contains(&format!("+this is {n}"))).unwrap();
            service.asked.lock().unwrap().push(name);
            for _ in crate::patience() {
                if cancel.is_cancelled() {
                    service.stopped.lock().unwrap().push(name);
                    break;
                }
                if service.may_answer.lock().unwrap().contains(&name) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if service.fails.lock().unwrap().contains(&name) {
                return Ok((500, format!(r#"{{"error":{{"message":"no answer for {name}"}}}}"#).into_bytes()));
            }
            Ok((200, format!(r#"{{"choices":[{{"message":{{"content":"Message for {name}"}}}}]}}"#).into_bytes()))
        });
        app.ai_web = Some(AiWeb { post: Some(post), keys: Arc::new(MemoryKeys::default()) });
        app.set_ai_api("https://api.example.com/v1", "small-1", None, None);
        wait(&mut app, "the service", |a| a.settings.ai_tool().is_some());
        (app, slow)
    }

    fn messages(app: &App) -> Vec<&str> {
        app.projects.iter().map(|p| p.commit_message.text.as_str()).collect()
    }

    fn toast(app: &App) -> &str {
        app.toast.as_ref().map_or("", |t| t.text.as_str())
    }

    fn asked(app: &App) -> &str {
        app.dialog.as_ref().map_or("", |d| d.title.as_str())
    }

    /// Starts the AI in both projects, "blog" left on screen.
    fn start_both(app: &mut App, service: &Slow) {
        for id in [1, 2] {
            app.select(id);
            app.generate_commit_message();
        }
        wait(app, "both requests", |_| service.has_asked("shop") && service.has_asked("blog"));
    }

    /// Lets the app go on for a while in which nothing is to change.
    fn go_on_for(app: &mut App, ms: u64) {
        let until = std::time::Instant::now() + Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// ✨ in several projects at the same time (#161): each commit box has a run of its own.
    #[test]
    fn each_project_has_a_run_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, service) = two_projects(dir.path());
        let (shop, blog) = (MessageTarget::Project(1), MessageTarget::Project(2));
        app.select(1);
        app.generate_commit_message();
        wait(&mut app, "shop's request", |_| service.has_asked("shop"));
        app.select(2);
        assert!(app.is_generating_message(&shop), "stopped by going to another project");
        assert!(!app.is_generating_message(&blog));
        app.generate_commit_message();
        wait(&mut app, "blog's request", |_| service.has_asked("blog"));
        assert!(app.is_generating_message(&shop), "stopped by the wand in another project");
        assert!(app.is_generating_message(&blog));
        // Each says what it does, and for how long (#169); a service prints nothing.
        for target in [&shop, &blog] {
            let running = app.message_generations.iter_mut().find(|g| &g.target == target).unwrap();
            // Counted from now: getting here takes a slow computer more than the second the text leaves.
            assert!(running.writing_since.is_some());
            running.writing_since = Some(Instant::now() - Duration::from_secs(65));
            assert_eq!(running.status(), l("small-1 is writing · 1 min 5 s", "small-1 正在写 · 1 分 5 秒"));
            assert_eq!(running.newest_line(), None);
        }

        // They end in any order, each in its own box.
        service.go_on("blog");
        wait(&mut app, "blog's message", |a| !a.is_generating_message(&blog));
        assert_eq!(messages(&app), ["", "Message for blog"]);
        assert_eq!(toast(&app), l("Commit message written by small-1", "small-1 写好了提交说明"));
        assert!(app.is_generating_message(&shop));
        service.go_on("shop");
        wait(&mut app, "shop's message", |a| !a.is_generating_message(&shop));
        assert_eq!(messages(&app), ["Message for shop", "Message for blog"]);
        assert_eq!(toast(&app), l("Commit message for shop written by small-1", "small-1 写好了 shop 的提交说明"), "the one not on screen is named");
    }

    #[test]
    fn a_second_press_stops_that_projects_run_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, service) = two_projects(dir.path());
        let (shop, blog) = (MessageTarget::Project(1), MessageTarget::Project(2));
        start_both(&mut app, &service);
        app.generate_commit_message();
        assert!(!app.is_generating_message(&blog) && app.is_generating_message(&shop));
        wait(&mut app, "the end of blog's request", |_| service.was_stopped("blog"));
        assert!(!service.was_stopped("shop"));
        // A project taken out of the list: nobody could stop its run any more.
        app.remove_project(1);
        assert!(!app.is_generating_message(&shop));
        wait(&mut app, "the end of shop's request", |_| service.was_stopped("shop"));
        go_on_for(&mut app, 50);
        assert_eq!(messages(&app), [""]);
        assert!(app.dialog.is_none() && app.message_generations.is_empty());
    }

    /// Both have more to send than goes without asking: each is asked about, one after the other, and an answer is for
    /// that one alone.
    #[test]
    fn questions_wait_for_one_another() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, service) = two_projects(dir.path());
        let (shop, blog) = (MessageTarget::Project(1), MessageTarget::Project(2));
        for name in ["shop", "blog"] {
            let lines: String = (0..4000).map(|n| format!("line {n} of notes\n")).collect();
            std::fs::write(dir.path().join(name).join("notes.txt"), format!("this is {name}\n{lines}")).unwrap();
        }
        // A popup the user has open is not taken away.
        app.select(1);
        app.generate_commit_message();
        // While the changes are read, and while the user is asked how much of them to send, nothing is written yet.
        let reading = l("Reading the changes…", "正在读取改动…");
        assert_eq!(app.message_generation(&shop).unwrap().status(), reading);
        app.select(2);
        app.generate_commit_message();
        app.present(Popup::Keymap);
        wait(&mut app, "both questions", |a| a.waiting_questions.len() == 2);
        go_on_for(&mut app, 50);
        assert_eq!(app.popup, Some(Popup::Keymap));
        app.dismiss_popup(true);
        assert!(app.asks_next());
        app.tick();
        // Nor one question by the other.
        let first = asked(&app).to_string();
        go_on_for(&mut app, 50);
        assert_eq!(asked(&app), first);
        assert!(!first.is_empty() && !first.contains("blog"), "{first}");
        assert!(app.is_generating_message(&shop) && app.is_generating_message(&blog));
        assert_eq!(app.message_generation(&shop).unwrap().status(), reading);
        // Whichever came first: the one for the project that is not on screen says which it is.
        let shop_asks = first.contains("shop");
        app.answer_dialog(false);
        assert_eq!(app.is_generating_message(&shop), !shop_asks, "Cancel is for the one that asked");
        assert_eq!(app.is_generating_message(&blog), shop_asks);
        app.tick();
        assert_eq!(asked(&app).contains("shop"), !shop_asks);
        app.answer_dialog(true);
        let other = if shop_asks { "blog" } else { "shop" };
        wait(&mut app, "the other request", |_| service.has_asked(other));
        service.go_on(other);
        wait(&mut app, "the other message", |a| a.message_generations.is_empty());
        assert_eq!(messages(&app), if shop_asks { ["", "Message for blog"] } else { ["Message for shop", ""] });
        assert!(!app.asks_next());
    }

    /// A command's newest line is there for the commit box while it runs (#169).
    #[test]
    fn a_command_shows_what_it_prints() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _service) = two_projects(dir.path());
        app.settings.ai_uses_api = false;
        let (tool, line) = if cfg!(windows) {
            ("echo", "echo **Reading the diff** 1>&2 & (for /l %i in (1,1,60) do @if not exist go ping -n 2 127.0.0.1 >nul) & echo Done")
        } else {
            ("cat", "cat > /dev/null; echo '**Reading the diff**' >&2; until [ -e go ]; do sleep 0.02; done; echo Done")
        };
        app.settings.ai_command = Some(line.into());
        let blog = MessageTarget::Project(2);
        app.select(2);
        app.generate_commit_message();
        wait(&mut app, "its newest line", |a| a.message_generation(&blog).is_some_and(|g| g.newest_line().is_some()));
        assert_eq!(app.message_generation(&blog).unwrap().newest_line().as_deref(), Some("Reading the diff"));
        let status = app.message_generation(&blog).unwrap().status();
        assert!(status.starts_with(&lf!("{tool} is writing · ", "{tool} 正在写 · ")), "{status}");
        std::fs::write(dir.path().join("blog/go"), "").unwrap();
        wait(&mut app, "the message", |a| !a.is_generating_message(&blog));
        assert_eq!(messages(&app), ["", "Done"]);
    }

    /// A failure says whose it is, waits until a question on screen is answered, and leaves the other run alone.
    #[test]
    fn a_failure_is_named_and_waits_its_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, service) = two_projects(dir.path());
        let (shop, blog) = (MessageTarget::Project(1), MessageTarget::Project(2));
        start_both(&mut app, &service);
        let answered = std::rc::Rc::new(std::cell::Cell::new(false));
        let mark = answered.clone();
        app.ask(DialogRequest::new(DialogStyle::Info, Icon::Folder, "Something else?", "Yes").confirm(move |_| mark.set(true)));
        service.fails.lock().unwrap().push("shop");
        service.go_on("shop");
        wait(&mut app, "the failure", |a| !a.is_generating_message(&shop));
        go_on_for(&mut app, 50);
        assert_eq!(asked(&app), "Something else?");
        app.answer_dialog(true);
        assert!(answered.get());
        app.tick();
        assert_eq!(asked(&app), l("small-1 could not write a commit message for shop", "small-1 没能写出 shop 的提交说明"));
        assert!(app.is_generating_message(&blog));
        app.answer_dialog(false);
        service.go_on("blog");
        wait(&mut app, "blog's message", |a| !a.is_generating_message(&blog));
        assert_eq!(messages(&app), ["", "Message for blog"]);
    }

    /// A service set up in the dialog (#123), then ✨: the message in the box is the service's, the prompt is the
    /// command's, and the key is in its store alone.
    #[test]
    fn the_service_writes_the_message_for_what_is_ticked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Test Author"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("notes.txt"), "one\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "Light the first lantern"]);
        std::fs::write(root.join("notes.txt"), "two\nAPI_KEY=9f8e7d6c5b4a\n").unwrap();
        let file = dir.path().join("settings.ini");
        let mut app = App::new(Settings::load(&file));
        app.projects = vec![Project::new(1, root)];
        app.next_project_id = 2;
        app.selected = Some(1);
        app.projects[0].refresh();
        wait(&mut app, "the changes", |a| a.projects[0].included_changes().len() == 1);

        // Each request: where to, its key, its body.
        type Sent = (String, Option<String>, String);
        let sent: Arc<Mutex<Vec<Sent>>> = Arc::default();
        let log = sent.clone();
        let post: HttpPost = Arc::new(move |request, _| {
            let key = request.key.as_ref().map(|k| k.expose().to_string());
            log.lock().unwrap().push((request.url.text(), key, String::from_utf8(request.body.clone()).unwrap()));
            Ok((200, br#"{"choices":[{"message":{"content":"```\nAdd a lantern\n```"}}]}"#.to_vec()))
        });
        let keys = Arc::new(MemoryKeys::default());
        app.ai_web = Some(AiWeb { post: Some(post), keys: keys.clone() });

        // The first press asks for a command, or the other way, for a service.
        app.generate_commit_message();
        app.answer_dialog_alternate();
        let dialog = app.dialog.as_mut().expect("the service's dialog");
        dialog.input.as_mut().unwrap().field.set_text("https://api.example.com/v1");
        dialog.second_input.as_mut().unwrap().field.set_text("small-1");
        assert!(dialog.more_inputs[0].field.masked);
        dialog.more_inputs[0].field.set_text("sk-test-1");
        assert!(sent.lock().unwrap().is_empty(), "nothing is sent before it is set up");
        app.answer_dialog(true);
        wait(&mut app, "the message", |a| a.projects[0].commit_message.text == "Add a lantern");
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!((sent[0].0.as_str(), sent[0].1.as_deref()), ("https://api.example.com/v1/chat/completions", Some("sk-test-1")));
            assert!(sent[0].2.contains("- Light the first lantern") && sent[0].2.contains("+two"), "{}", sent[0].2);
            // A key in the change stays here (#149).
            assert!(sent[0].2.contains("+API_KEY=[left out]") && !sent[0].2.contains("9f8e7d6c5b4a"), "{}", sent[0].2);
        }

        // The key is not in the settings; where it is, is.
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(saved.contains("aiKey=system") && saved.contains("aiModel=small-1") && !saved.contains("sk-test"), "{saved}");
        assert_eq!(keys.read("https://api.example.com"), Ok(ApiKey::new("sk-test-1")));
        // With only a service there is no review; a command chosen before brings it back.
        assert!(app.review_item("abc", "abc", 1).is_none());
        assert!(!crate::app::commands::commands(&app).iter().any(|c| c.id == "git.reviewHead"));
        app.settings.ai_command = Some("claude -p".into());
        assert!(app.review_item("abc", "abc", 1).is_some());
        assert_eq!(app.ai_name(), "small-1");

        // Another model at the same address keeps the key; another address does not get it.
        app.set_ai_api("https://api.example.com/v1/", "small-2", None, None);
        assert_eq!(app.settings.ai_key_place, Some(KeyPlace::System));
        app.set_ai_api("https://api.example.org/v1", "small-2", None, None);
        wait(&mut app, "the other service", |a| a.settings.ai_api.as_ref().is_some_and(|api| api.host() == "api.example.org"));
        assert_eq!(app.settings.ai_key_place, None);
        assert_eq!(keys.read("https://api.example.com"), Ok(None));
        // Cleared: gone, and the command is used again.
        app.set_ai_api("", "small-2", None, None);
        assert_eq!(app.settings.ai_api, None);
        assert_eq!(app.settings.ai_tool(), Some(AiTool::Command("claude -p".into())));
        assert_eq!(sent.lock().unwrap().len(), 1, "nothing but the click sends anything");
    }
}
