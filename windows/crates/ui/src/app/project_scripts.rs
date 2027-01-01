//! Project scripts (#121): commands a project's right-click menu runs in a terminal ("Dev server", `npm run dev`), and ▶
//! beside the first line of a script file. Some are one project's, others every project's (#136). They are kept in
//! DiffCode's own settings: nothing is written to the repository. A project's own stay when it leaves the list, for when it
//! is added again.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::dialog::{DialogChoice, DialogItem, DialogItemAction, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{project_tree, App, MenuItem, Popup};
use crate::core::lang::l;
use crate::core::script::{self, Job, Place, WindowsFile};
use crate::core::{ai, lf, ssh, wsl};
use crate::icons::Icon;
use crate::platform::Platform;
use crate::terminal::{Session, Shell, ShellKind};

pub const SCRIPTS_DIALOG_TAG: &str = "scripts";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectScript {
    pub name: String,
    pub command: String,
}

impl ProjectScript {
    /// One line of text each, as the settings file keeps them.
    pub fn new(name: &str, command: &str) -> ProjectScript {
        let line = |text: &str| text.replace(['\r', '\n'], " ").trim().to_string();
        ProjectScript { name: line(&name.replace('\t', " ")), command: line(command) }
    }
}

/// Which projects have a script (#136): all of them, or the one it was added in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptScope {
    EveryProject,
    ThisProject,
}

impl ScriptScope {
    /// In the order they are asked for.
    const ALL: [ScriptScope; 2] = [ScriptScope::EveryProject, ScriptScope::ThisProject];

    fn title(self) -> String {
        match self {
            ScriptScope::EveryProject => l("All projects", "所有项目"),
            ScriptScope::ThisProject => l("This project only", "仅此项目"),
        }
    }
}

/// Whether scripts run in a repository's folder: not on a Windows computer over SSH, whose shell takes none of this.
pub fn can_run(root: &Path) -> bool {
    !ssh::location(root).is_some_and(|at| ssh::is_drive_path(&at.path))
}

/// The repository of a worktree whose git directory is `…/shop/.git/worktrees/feature` (`…/shop`, or a bare repository's
/// own folder); None for any other.
fn main_repository(git_directory: &Path) -> Option<PathBuf> {
    let folder = git_directory.parent().filter(|f| f.file_name().is_some_and(|n| n == "worktrees"))?;
    let shared = folder.parent()?;
    let is_dot_git = shared.file_name().is_some_and(|n| n == ".git");
    Some(if is_dot_git { shared.parent()? } else { shared }.to_path_buf())
}

/// Why a script cannot go by this name.
fn name_problem(name: &str, taken: &[String]) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return Some(l("Name the script", "请填写名称"));
    }
    taken.iter().any(|t| t == name).then(|| l("There is already a script with this name", "已经有同名的脚本"))
}

/// A script on its way to a terminal tab.
pub struct ScriptRun {
    launch: Launch,
    name: String,
    /// Which one it is among the project's.
    script: String,
    project: ProjectId,
}

/// What a terminal tab runs for a script, or for `diffcode terminal` (#226).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Launch {
    pub(super) shell: Shell,
    /// The arguments go on the command line as they are, for `cmd.exe`.
    raw_args: bool,
    /// The shell that comes after the script as the script's own child rather than in its place, by its process's name:
    /// on its own it counts as no running program.
    then: Option<String>,
    /// The script's own program goes by that name too: it is that shell only once the script is over.
    then_once_over: bool,
}

impl Launch {
    fn new(program: impl Into<String>, args: Vec<String>, kind: ShellKind) -> Launch {
        Launch { shell: Shell { program: program.into(), args, kind }, raw_args: false, then: None, then_once_over: false }
    }

    /// Has the terminal, not started yet, run this.
    pub(super) fn give(self, session: &mut Session) {
        session.process_name = self.shell.name();
        session.shell = self.shell;
        session.raw_args = self.raw_args;
        (session.then, session.then_once_over) = (self.then, self.then_once_over);
        session.is_given = true;
    }
}

/// What ▶ was clicked for, a script of the list, or what `diffcode terminal` was given.
#[derive(Clone, Debug)]
pub(super) enum Run {
    Command(String),
    File { path: String, first_line: String },
    /// A program and its arguments, each handed over as it is (#226).
    Words(Vec<String>),
}

impl Run {
    /// Which script of its project it is: the one called `name`, or the file.
    fn script(&self, name: &str) -> String {
        match self {
            Run::Command(_) => format!("script {name}"),
            Run::File { path, .. } => format!("file {path}"),
            Run::Words(words) => format!("words {}", script::sh_words(words)),
        }
    }
}

/// The terminal's program for `run` in `dir`: in a distro, over SSH and on Linux through `sh`, on Windows through the
/// shell terminals here use, which comes after it unless the terminal `closes` then (never over SSH). Err with what is
/// missing.
pub(super) fn launch(run: &Run, dir: &Path, usual: &Shell, banner: &str, closes: bool) -> Result<Launch, String> {
    let job = match run {
        Run::Command(command) => Job::Command(command.clone()),
        Run::Words(words) if Place::of(dir) == Place::Unix => Job::File(script::sh_words(words)),
        Run::Words(words) => return Ok(windows_words(words, dir, usual, &WindowsPrograms::command_prompt(), banner, closes)),
        Run::File { path, first_line } if Place::of(dir) == Place::Unix => match script::file_line(path, first_line) {
            Some(line) => Job::File(line),
            None => return Err(l("This file is no script", "这个文件不是脚本")),
        },
        Run::File { path, first_line } => {
            return match script::windows_file(path, first_line) {
                Some(file) => windows_file(&file, usual, &WindowsPrograms::find(), banner),
                None => Err(l("This file is no script", "这个文件不是脚本")),
            }
        }
    };
    if let Some(at) = ssh::location(dir) {
        let mut args = ssh::config_arguments();
        args.push("-t".into());
        args.extend(at.target.arguments());
        args.push(script::remote_command(&job, &at.path, banner));
        return Ok(Launch::new(ssh::program().to_string_lossy(), args, ShellKind::Posix));
    }
    if let Some(at) = wsl::location(dir) {
        let line = script::wsl_line(&job, ai::login_path(Some(&at.distro)).as_deref(), banner, closes);
        let args = ["-d", &at.distro, "--cd", &at.linux, "--exec", "sh", "-c", &line].iter().map(|s| s.to_string()).collect();
        return Ok(Launch::new("wsl.exe", args, ShellKind::Posix));
    }
    match job {
        Job::Command(command) if cfg!(windows) => Ok(windows_command(&command, usual, &WindowsPrograms::command_prompt(), banner, closes)),
        job => {
            let shell: Vec<String> = std::iter::once(usual.program.clone()).chain(usual.args.iter().cloned()).collect();
            let line = script::local_line(&job, &shell, ai::login_path(None).as_deref(), banner, closes);
            Ok(Launch::new("/bin/sh", vec!["-c".into(), line], ShellKind::Posix))
        }
    }
}

/// The programs of this Windows computer that run script files.
struct WindowsPrograms {
    cmd: String,
    bash: Option<String>,
    python: String,
    powershell: String,
}

impl WindowsPrograms {
    fn command_prompt() -> String {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }

    fn find() -> WindowsPrograms {
        let found = |exe: &str| crate::core::external_editor::locate(exe).map(|p| p.to_string_lossy().into_owned());
        WindowsPrograms {
            cmd: Self::command_prompt(),
            bash: crate::terminal::git_bash().map(|p| p.to_string_lossy().into_owned()),
            // The launcher comes with Python, and follows the file's `#!` line; a Python from elsewhere may have none.
            python: found("py.exe").unwrap_or_else(|| "python".into()),
            powershell: found("pwsh.exe").unwrap_or_else(|| "powershell.exe".into()),
        }
    }
}

fn has_argument(shell: &Shell, words: &[&str]) -> bool {
    shell.args.iter().any(|a| words.iter().any(|w| a.eq_ignore_ascii_case(w)))
}

/// Whether the shell is a bash that takes a command, which it would not with one of its own.
fn is_free_bash(shell: &Shell) -> bool {
    shell.kind == ShellKind::Posix && shell.name().eq_ignore_ascii_case("bash") && !has_argument(shell, &["-c"])
}

/// A program and its arguments, on Windows (#226): a bash hands them over as they are, and so does the command prompt for
/// every other shell. PowerShell does not: what it makes of a quote inside an argument depends on its version.
fn windows_words(words: &[String], dir: &Path, usual: &Shell, cmd: &str, banner: &str, closes: bool) -> Launch {
    if is_free_bash(usual) {
        return windows_command(&script::sh_words(words), usual, cmd, banner, closes);
    }
    let program = words[0].rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let alike = program.strip_suffix(".exe").unwrap_or(&program) == usual.name().to_ascii_lowercase();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let line = script::cmd_words(words, script::is_exe(&words[0], dir, &path, &exts));
    through_cmd(&line, usual, alike, cmd, banner, closes)
}

/// A command typed for a script, on Windows: read by the shell terminals here use, which stays after it.
fn windows_command(command: &str, usual: &Shell, cmd: &str, banner: &str, closes: bool) -> Launch {
    let has = |words: &[&str]| has_argument(usual, words);
    let with = |more: Vec<String>| usual.args.iter().cloned().chain(more).collect::<Vec<_>>();
    match usual.kind {
        // Chosen with a command or a file of its own (a developer prompt, say), it cannot take another: the command prompt
        // reads the script then.
        ShellKind::PowerShell if !has(&["-c", "-command", "-f", "-file", "-e", "-ec", "-encodedcommand"]) => {
            let stays = (!closes).then(|| "-NoExit".to_string());
            let args = with(stays.into_iter().chain(["-Command".into(), script::powershell_line(command, banner, closes)]).collect());
            Launch::new(usual.program.clone(), args, ShellKind::PowerShell)
        }
        ShellKind::Cmd if !has(&["/k", "/c"]) => {
            let args = with(vec!["/s".into(), if closes { "/c" } else { "/k" }.into(), script::cmd_line(command, None, banner, closes)]);
            Launch { raw_args: true, ..Launch::new(usual.program.clone(), args, ShellKind::Cmd) }
        }
        ShellKind::Posix if is_free_bash(usual) => {
            let shell: Vec<String> = std::iter::once(usual.program.clone()).chain(usual.args.iter().cloned()).collect();
            let args = vec!["--login".into(), "-c".into(), script::bash_line(command, (!closes).then_some(&shell[..]), banner)];
            // The bash that ran the command waits for the one after it.
            Launch { then: (!closes).then(|| usual.name()), then_once_over: !closes, ..Launch::new(usual.program.clone(), args, ShellKind::Posix) }
        }
        _ => through_cmd(command, usual, false, cmd, banner, closes),
    }
}

/// `line` by the command prompt, then the usual shell. `alike`: both go by the same name.
fn through_cmd(line: &str, usual: &Shell, alike: bool, cmd: &str, banner: &str, closes: bool) -> Launch {
    if closes {
        let args = vec!["/d".into(), "/s".into(), "/c".into(), script::cmd_line(line, None, banner, true)];
        return Launch { raw_args: true, ..Launch::new(cmd, args, ShellKind::Cmd) };
    }
    // The command prompt itself goes on; but with a command of its own it is started again for it.
    let stays = usual.kind == ShellKind::Cmd && usual.args.is_empty();
    let then = (!stays).then(|| std::iter::once(script::cmd_quote(&usual.program)).chain(usual.args.iter().map(|a| word(a))).collect::<Vec<_>>().join(" "));
    let args = vec!["/d".into(), "/s".into(), "/k".into(), script::cmd_line(line, then.as_deref(), banner, false)];
    Launch { raw_args: true, then: then.map(|_| usual.name()), then_once_over: alike, ..Launch::new(cmd, args, ShellKind::Cmd) }
}

/// An argument of the command prompt's line, quoted only if it has to be.
fn word(text: &str) -> String {
    if !text.is_empty() && !text.contains([' ', '\t', '&', '(', ')', '^', '|', '<', '>', '"', ';', ',', '=']) {
        text.to_string()
    } else {
        script::cmd_quote(text)
    }
}

/// A script file of a folder of this Windows computer.
fn windows_file(file: &WindowsFile, usual: &Shell, programs: &WindowsPrograms, banner: &str) -> Result<Launch, String> {
    let mut alike = false;
    let line = match file {
        WindowsFile::Bash(args) => match &programs.bash {
            Some(bash) => {
                alike = usual.name().eq_ignore_ascii_case("bash");
                std::iter::once(bash).chain(args).map(|w| word(w)).collect::<Vec<_>>().join(" ")
            }
            None => {
                return Err(l(
                    "Running this script needs Git Bash, which comes with Git for Windows",
                    "运行这个脚本需要 Git Bash，它随 Git for Windows 一起安装",
                ))
            }
        },
        WindowsFile::Python(file) => format!("{} {}", word(&programs.python), word(file)),
        WindowsFile::PowerShell(file) => {
            let program = if usual.kind == ShellKind::PowerShell { &usual.program } else { &programs.powershell };
            alike = usual.kind == ShellKind::PowerShell;
            format!("{} -NoLogo -ExecutionPolicy RemoteSigned -File {}", word(program), word(file))
        }
        // In a command prompt of its own: an `exit` in it ends only that.
        WindowsFile::Batch(file) => {
            alike = usual.kind == ShellKind::Cmd;
            format!("{} /d /c call {}", word(&programs.cmd), script::cmd_quote(file))
        }
    };
    Ok(through_cmd(&line, usual, alike, &programs.cmd, banner, false))
}

impl App {
    /// Whether the project's menu offers scripts.
    pub fn can_run_scripts(&self, id: ProjectId) -> bool {
        self.has_terminal() && self.project(id).is_some_and(|p| can_run(&p.url))
    }

    /// Whose scripts a project has: its own, or for a worktree those of its repository, listed or not.
    fn scripts_owner(&self, id: ProjectId) -> Option<PathBuf> {
        let project = self.project(id)?;
        if let Some(main) = project.worktree_of.and_then(|main| self.project(main)) {
            return Some(main.url.clone());
        }
        Some(project.git_directory().and_then(main_repository).unwrap_or_else(|| project.url.clone()))
    }

    /// What the project can run: its own scripts, then those of every project.
    pub fn scripts(&self, id: ProjectId) -> Vec<ProjectScript> {
        let Some(owner) = self.scripts_owner(id) else { return Vec::new() };
        [ScriptScope::ThisProject, ScriptScope::EveryProject].iter().flat_map(|scope| self.scripts_of(*scope, &owner)).cloned().collect()
    }

    fn scripts_of(&self, scope: ScriptScope, owner: &Path) -> &[ProjectScript] {
        match scope {
            ScriptScope::EveryProject => &self.settings.global_scripts,
            ScriptScope::ThisProject => self.settings.project_scripts.get(&project_tree::key(owner)).map_or(&[], |s| s.as_slice()),
        }
    }

    fn set_scripts(&mut self, scripts: Vec<ProjectScript>, scope: ScriptScope, owner: &Path) {
        let key = project_tree::key(owner);
        match scope {
            ScriptScope::EveryProject => self.settings.global_scripts = scripts,
            ScriptScope::ThisProject if scripts.is_empty() => {
                self.settings.project_scripts.remove(&key);
            }
            ScriptScope::ThisProject => {
                self.settings.project_scripts.insert(key, scripts);
            }
        }
        self.settings.save();
    }

    // MARK: Running

    /// Run Script ▸ in a project's menu: its own scripts, those of every project and Edit Scripts…, in a menu beside it.
    /// With no scripts yet, Edit Scripts… itself.
    pub fn run_script_item(&self, id: ProjectId) -> Option<MenuItem> {
        if !self.can_run_scripts(id) {
            return None;
        }
        let edit = move || MenuItem::new(l("Edit Scripts…", "编辑脚本…"), move |app: &mut App| app.edit_scripts(id));
        if self.scripts(id).is_empty() {
            return Some(edit());
        }
        let scripts = move |app: &mut App| {
            let Some(owner) = app.scripts_owner(id) else { return Vec::new() };
            let mut items: Vec<MenuItem> = Vec::new();
            for scope in [ScriptScope::ThisProject, ScriptScope::EveryProject] {
                let scripts = app.scripts_of(scope, &owner).to_vec();
                if !scripts.is_empty() {
                    items.extend(scripts.into_iter().map(|s| MenuItem::new(s.name.clone(), move |app: &mut App| app.run_script(&s, id))));
                    items.push(MenuItem::separator());
                }
            }
            items.push(edit());
            items
        };
        Some(MenuItem::with_menu(l("Run Script", "运行脚本"), scripts))
    }

    /// Runs a script in a terminal tab of its own, named after it, in the project's folder. Run again, it takes the tab of
    /// its last run if that is over (#153).
    pub fn run_script(&mut self, script: &ProjectScript, id: ProjectId) {
        self.run(script.name.clone(), script.command.clone(), Run::Command(script.command.clone()), id);
    }

    /// ▶ beside the first line of a script: the file runs the same way, from the project's folder.
    pub fn run_file(&mut self, path: String, first_line: String, id: ProjectId) {
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        self.run(name, script::file_word(&path), Run::File { path, first_line }, id);
    }

    fn run(&mut self, name: String, shown: String, run: Run, id: ProjectId) {
        // What was typed goes to the file first: it may be the script, or what the script builds.
        if !self.can_run_scripts(id) || !self.viewer.save_edits() {
            return;
        }
        self.run_once_saved(name, shown, run, id, Instant::now() + Duration::from_secs(10));
    }

    /// Over SSH the file may still be on its way there.
    fn run_once_saved(&mut self, name: String, shown: String, run: Run, id: ProjectId, deadline: Instant) {
        let waits = !self.viewer.remote_writes_on_their_way().is_empty() && Instant::now() < deadline;
        let Some(dir) = self.project(id).map(|p| p.url.clone()) else { return };
        let banner = format!("$ {shown}");
        let script = run.script(&name);
        self.jobs.spawn(
            move || {
                if waits {
                    std::thread::sleep(Duration::from_millis(50));
                    return Err((name, shown, run));
                }
                // Asking for the login shell's PATH takes a moment, the first time.
                Ok((launch(&run, &dir, &Shell::default_shell(), &banner, false), name))
            },
            move |app: &mut App, result| match result {
                Err((name, shown, run)) => app.run_once_saved(name, shown, run, id, deadline),
                Ok((Ok(launch), name)) => app.terminals.scripts_to_run.push(ScriptRun { launch, name, script, project: id }),
                Ok((Err(missing), _)) => app.show_toast(missing),
            },
        );
    }

    /// Starts the scripts asked for: each in the tab of its last run once that is over, afresh and with the old output gone
    /// (#153); else in a tab of its own.
    pub fn start_scripts(&mut self, platform: &mut dyn Platform) {
        for ScriptRun { launch, name, script, project } in std::mem::take(&mut self.terminals.scripts_to_run) {
            let Some(directory) = self.project(project).map(|p| p.url.clone()) else { continue };
            if self.selected != Some(project) {
                self.select(project);
            }
            let terminal = match self.terminal_free_for(&script, project, platform) {
                Some(last) => self.replace_terminal(last, directory),
                None => self.open_terminal(project, None),
            };
            if let Some(session) = terminal.and_then(|id| self.terminals.session_mut(id)) {
                launch.give(session);
                session.name = Some(name);
                session.script = Some(script);
            }
        }
    }

    // MARK: Editing

    fn is_showing_scripts(&self) -> bool {
        self.popup == Some(Popup::Dialog) && self.dialog.as_ref().is_some_and(|d| d.tag == Some(SCRIPTS_DIALOG_TAG))
    }

    /// Edit Project Scripts…, in Find Action.
    pub fn edit_current_scripts(&mut self) {
        if let Some(id) = self.selected {
            self.edit_scripts(id);
        }
    }

    /// Edit Scripts…: the project's own scripts and those of every project (#136), each with buttons to run it, move it,
    /// edit it and delete it.
    pub fn edit_scripts(&mut self, id: ProjectId) {
        let Some(owner) = self.scripts_owner(id).filter(|_| self.can_run_scripts(id)) else { return };
        self.settings.read_global_scripts();
        let of = owner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::Play, lf!("Scripts of “{of}”", "“{of}”的脚本"), l("Done", "完成")).notice();
        request.tag = Some(SCRIPTS_DIALOG_TAG);
        request.width = Some(580.0);
        let button = |icon, help: String, enabled, destructive| DialogItemAction { icon, help, destructive, enabled };
        // The list's lines: a heading over each kind there is, and which script each other line is.
        let mut lines: Vec<Option<(ScriptScope, usize)>> = Vec::new();
        for scope in [ScriptScope::ThisProject, ScriptScope::EveryProject] {
            let scripts = self.scripts_of(scope, &owner);
            if scripts.is_empty() {
                continue;
            }
            let title = if scope == ScriptScope::EveryProject { scope.title() } else { lf!("“{of}” only", "仅“{of}”") };
            lines.push(None);
            request.items.push(DialogItem { title, is_header: true, ..Default::default() });
            for (i, script) in scripts.iter().enumerate() {
                lines.push(Some((scope, i)));
                request.items.push(DialogItem {
                    title: script.name.clone(),
                    detail: script.command.clone(),
                    icon: Some(Icon::WindowConsole),
                    actions: vec![
                        button(Icon::Play, l("Run", "运行"), true, false),
                        button(Icon::ArrowUp, l("Move Up", "上移"), i > 0, false),
                        button(Icon::ArrowDown, l("Move Down", "下移"), i + 1 < scripts.len(), false),
                        button(Icon::Edit, l("Edit…", "编辑…"), true, false),
                        button(Icon::SubtractCircle, l("Delete", "删除"), true, true),
                    ],
                    ..Default::default()
                });
            }
        }
        request.message = if lines.is_empty() {
            l(
                "None yet. Add a command you run often, such as a build or a dev server, and run it from the project's right-click menu. Scripts are kept in DiffCode's settings, not in the repository.",
                "还没有脚本。把常用的命令（编译、启动开发服务器……）加进来，就能从项目的右键菜单运行。脚本保存在 DiffCode 的设置里，不会写进仓库。",
            )
        } else {
            l(
                "Each runs in a terminal tab of its own, in the folder of the project it is run for. Run again, it uses the same tab if the last run is over. They are kept in DiffCode's settings, not in the repository.",
                "每个脚本在自己的终端标签里运行，位置是所选项目的文件夹。再次运行时，如果上一次已经结束，就在原来的标签里重新运行。脚本保存在 DiffCode 的设置里，不会写进仓库。",
            )
        };
        request.alternate_title = Some(l("Add Script…", "添加脚本…"));
        let of_owner = owner.clone();
        request.on_alternate = Some(Box::new(move |app: &mut App| app.ask_script(None, of_owner, id)));
        self.ask(request.item_action(move |app, line, action| {
            let Some((scope, index)) = lines.get(line).copied().flatten() else { return };
            let scripts = app.scripts_of(scope, &owner).to_vec();
            let Some(script) = scripts.get(index) else { return };
            let mut changed = scripts.clone();
            match action {
                0 => return app.run_script(script, id),
                1 if index > 0 => changed.swap(index, index - 1),
                2 if index + 1 < scripts.len() => changed.swap(index, index + 1),
                3 => return app.ask_script(Some((scope, index)), owner, id),
                4 => {
                    let gone = changed.remove(index).name;
                    let back = owner.clone();
                    app.show_toast_action(lf!("Deleted the script {gone}", "已删除脚本 {gone}"), l("Undo", "撤销"), move |app| {
                        app.set_scripts(scripts, scope, &back);
                        if app.is_showing_scripts() {
                            app.edit_scripts(id);
                        }
                    });
                }
                _ => {}
            }
            app.set_scripts(changed, scope, &owner);
            app.edit_scripts(id);
        }));
    }

    /// The name, the command and the projects of a new script, or of `edited`; the list comes back after it. A new one is
    /// for all projects unless said otherwise (#136).
    fn ask_script(&mut self, edited: Option<(ScriptScope, usize)>, owner: PathBuf, id: ProjectId) {
        let script = edited.and_then(|(scope, i)| self.scripts_of(scope, &owner).get(i)).cloned();
        // Both kinds are in one menu: a name stands for one script there.
        let mut taken: Vec<String> = Vec::new();
        for scope in ScriptScope::ALL {
            let others = self.scripts_of(scope, &owner).iter().enumerate().filter(|(i, _)| edited != Some((scope, *i)));
            taken.extend(others.map(|(_, s)| s.name.clone()));
        }
        let is_new = script.is_none();
        let (name, command) = script.map(|s| (s.name, s.command)).unwrap_or_default();
        let (icon, title, confirm) = if is_new {
            (Icon::Add, l("Add a script", "添加脚本"), l("Add", "添加"))
        } else {
            (Icon::Edit, lf!("Edit the script “{name}”", "编辑脚本“{name}”"), l("Save", "保存"))
        };
        let message = if ssh::is_remote(&owner) {
            l("The command is run on that computer, by your login shell there, in the project's folder.", "命令在那台电脑上由你的登录 shell 运行，位置是项目的文件夹。")
        } else {
            l("The command is run as if typed in a terminal, in the project's folder.", "命令就像在终端里输入一样运行，位置是项目的文件夹。")
        };
        let of = owner.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut request = DialogRequest::new(DialogStyle::Info, icon, title, confirm)
            .message(message)
            .with_two_inputs(
                (&l("Name", "名称"), &l("Dev server", "开发服务器"), &name),
                (&l("Command", "命令"), "npm run dev", &command),
                move |s| name_problem(s, &taken),
                |s| s.trim().is_empty().then(|| l("Type the command", "请填写命令")),
            )
            .answer(move |app, answer| {
                let new = ProjectScript::new(&answer.text, &answer.second_text);
                let scope = ScriptScope::ALL.get(answer.choice).copied().unwrap_or(ScriptScope::EveryProject);
                let mut changed = app.scripts_of(scope, &owner).to_vec();
                match edited {
                    Some((was, i)) if was == scope && i < changed.len() => changed[i] = new,
                    _ => {
                        // For other projects than it was: it leaves the ones it was with.
                        if let Some((was, i)) = edited.filter(|(was, _)| *was != scope) {
                            let mut left = app.scripts_of(was, &owner).to_vec();
                            if i < left.len() {
                                left.remove(i);
                            }
                            app.set_scripts(left, was, &owner);
                        }
                        changed.push(new);
                    }
                }
                app.set_scripts(changed, scope, &owner);
                app.edit_scripts(id);
            })
            .cancel(move |app| app.edit_scripts(id));
        let detail = |scope| match scope {
            ScriptScope::EveryProject => l("In the menu of every project", "出现在每个项目的菜单里"),
            ScriptScope::ThisProject => lf!("In the menu of “{of}” and its worktrees", "只出现在“{of}”和它的 worktree 的菜单里"),
        };
        request.choices = ScriptScope::ALL.map(|scope| DialogChoice { title: scope.title(), detail: detail(scope), destructive: false }).into();
        request.choice = edited.map_or(0, |(scope, _)| ScriptScope::ALL.iter().position(|s| *s == scope).unwrap_or(0));
        request.width = Some(520.0);
        self.ask(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::platform::desk::Desk;
    use crate::terminal::{Session, SessionId};
    use std::cell::Cell;

    fn shell(program: &str, args: &[&str], kind: ShellKind) -> Shell {
        Shell { program: program.into(), args: args.iter().map(|a| a.to_string()).collect(), kind }
    }

    fn app(dir: &Path) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        app.projects = vec![Project::new(1, dir.join("shop")), Project::new(2, dir.join("shop-night")), Project::new(3, dir.join("blog"))];
        app.next_project_id = 4;
        app.selected = Some(1);
        app
    }

    #[test]
    fn a_command_is_read_by_the_shell_terminals_use_on_windows() {
        let run = |usual: &Shell| windows_command("npm run dev", usual, "C:\\Windows\\cmd.exe", "$ x", false);
        let pwsh = run(&shell("C:\\PS 7\\pwsh.exe", &["-NoLogo"], ShellKind::PowerShell));
        assert_eq!((pwsh.shell.program.as_str(), pwsh.raw_args, &pwsh.then), ("C:\\PS 7\\pwsh.exe", false, &None));
        assert_eq!(pwsh.shell.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        assert!(pwsh.shell.args[3].contains("; npm run dev\n"));

        let cmd = run(&shell("C:\\Windows\\cmd.exe", &[], ShellKind::Cmd));
        assert_eq!((cmd.shell.args[..2].join(" "), cmd.raw_args, &cmd.then), ("/s /k".into(), true, &None));
        assert!(cmd.shell.args[2].ends_with("& npm run dev & title DiffCode: the script is over\""));

        let bash = run(&shell("C:\\Git\\bin\\bash.exe", &["--login", "-i"], ShellKind::Posix));
        assert_eq!(bash.shell.args[..2], ["--login", "-c"]);
        assert!(bash.shell.args[2].contains("(eval 'npm run dev'); trap - INT; "), "{:?}", bash.shell.args);
        assert!(bash.shell.args[2].ends_with("; exec 'C:\\Git\\bin\\bash.exe' --login -i"), "{:?}", bash.shell.args);
        assert_eq!((bash.then.as_deref(), bash.then_once_over), (Some("bash"), true), "the first waits for the second");

        // Shells that cannot take it: the command prompt reads it, and they come after.
        let developer = run(&shell("powershell.exe", &["-NoExit", "-File", "C:\\dev tools\\init.ps1"], ShellKind::PowerShell));
        assert_eq!((developer.shell.program.as_str(), developer.raw_args, developer.then.as_deref()), ("C:\\Windows\\cmd.exe", true, Some("powershell")));
        assert!(developer.shell.args[3].ends_with("npm run dev & title DiffCode: the script is over & \"powershell.exe\" -NoExit -File \"C:\\dev tools\\init.ps1\"\""), "{:?}", developer.shell.args);
        let nu = run(&shell("C:\\nu.exe", &[], ShellKind::Posix));
        assert!(nu.shell.args[3].ends_with("npm run dev & title DiffCode: the script is over & \"C:\\nu.exe\"\""));
        let vcvars = run(&shell("cmd.exe", &["/k", "C:\\vcvars.bat"], ShellKind::Cmd));
        assert!(vcvars.shell.args[3].ends_with("npm run dev & title DiffCode: the script is over & \"cmd.exe\" /k C:\\vcvars.bat\""), "{:?}", vcvars.shell.args);
    }

    #[test]
    fn a_file_runs_by_its_program_on_windows_and_the_usual_shell_comes_after() {
        let programs = |bash: Option<&str>| WindowsPrograms {
            cmd: "C:\\Windows\\cmd.exe".into(),
            bash: bash.map(str::to_string),
            python: "C:\\py.exe".into(),
            powershell: "pwsh.exe".into(),
        };
        let pwsh = shell("C:\\PS 7\\pwsh.exe", &["-NoLogo"], ShellKind::PowerShell);
        let cmd = shell("cmd.exe", &[], ShellKind::Cmd);
        let run = |path: &str, first: &str, usual: &Shell| {
            let file = script::windows_file(path, first).unwrap();
            let launch = windows_file(&file, usual, &programs(Some("C:\\Program Files\\Git\\bin\\bash.exe")), "$ x").unwrap();
            assert_eq!((launch.shell.program.as_str(), launch.raw_args), ("C:\\Windows\\cmd.exe", true));
            let line = launch.shell.args[3].split_once("& echo.& ").unwrap().1.replace(" & title DiffCode: the script is over", "");
            (line.strip_suffix('"').unwrap().to_string(), launch.then.map(|then| if launch.then_once_over { format!("{then}, once over") } else { then }))
        };
        let after = " & \"C:\\PS 7\\pwsh.exe\" -NoLogo";
        assert_eq!(
            run("scripts/build map.sh", "#!/bin/sh", &pwsh),
            (format!("\"C:\\Program Files\\Git\\bin\\bash.exe\" \"./scripts/build map.sh\"{after}"), Some("pwsh".into()))
        );
        assert_eq!(run("tools/报告.py", "", &cmd), ("C:\\py.exe .\\tools\\报告.py".into(), None));
        assert_eq!(run("a & b.cmd", "", &cmd).0, "C:\\Windows\\cmd.exe /d /c call \".\\a & b.cmd\"");
        // The same program runs the file and comes after it: which of the two runs is told by the script's end.
        assert_eq!(
            run("run it.ps1", "", &pwsh),
            (format!("\"C:\\PS 7\\pwsh.exe\" -NoLogo -ExecutionPolicy RemoteSigned -File \".\\run it.ps1\"{after}"), Some("pwsh, once over".into()))
        );
        assert!(run("run.ps1", "", &cmd).0.starts_with("pwsh.exe -NoLogo"));
        let bash = script::windows_file("build.sh", "").unwrap();
        assert!(windows_file(&bash, &cmd, &programs(None), "$ x").unwrap_err().contains("Git"));
    }

    #[test]
    fn over_ssh_the_line_goes_to_the_computer() {
        let at = Path::new("ssh://tester@example.com:2222/srv/my app");
        let run = Run::File { path: "build.sh".into(), first_line: String::new() };
        let launch = launch(&run, at, &Shell::usual(), "$ x", false).unwrap();
        let args = &launch.shell.args;
        assert_eq!(args[args.len() - 4..args.len() - 1], ["-p", "2222", "tester@example.com"]);
        assert!(args.contains(&"-t".to_string()) && args.last().unwrap().starts_with("exec sh -c '") && args.last().unwrap().contains("/srv/my app"));
        assert_eq!(launch.shell.name(), "tester@example.com");
        assert!(can_run(at) && !can_run(Path::new("ssh://tester@example.com/E:/work/app")), "no sh on a Windows computer");
    }

    #[test]
    fn a_worktree_has_its_repositorys_scripts() {
        let main = |p: &str| main_repository(Path::new(p));
        assert_eq!(main("/w/shop/.git/worktrees/night"), Some("/w/shop".into()));
        assert_eq!(main("/w/shop.git/worktrees/night"), Some("/w/shop.git".into()), "a bare repository");
        assert_eq!(main("/w/shop/.git"), None);
        assert_eq!(main("/w/shop/.git/modules/lib"), None);

        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.projects[1].worktree_of = Some(1);
        let dev = ProjectScript::new("Dev", "npm run dev");
        app.set_scripts(vec![dev.clone()], ScriptScope::ThisProject, &dir.path().join("shop"));
        assert_eq!((app.scripts(1), app.scripts(2), app.scripts(3)), (vec![dev.clone()], vec![dev.clone()], vec![]));
        // Those of every project come after its own (#136).
        let pull = ProjectScript::new("Pull", "git pull");
        app.set_scripts(vec![pull.clone()], ScriptScope::EveryProject, &dir.path().join("shop"));
        assert_eq!((app.scripts(1), app.scripts(2), app.scripts(3)), (vec![dev.clone(), pull.clone()], vec![dev, pull.clone()], vec![pull]));
    }

    #[test]
    fn scripts_are_added_moved_edited_and_deleted_in_their_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let names = |app: &App| app.scripts(1).iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(",");
        let fill = |app: &mut App, name: &str, command: &str| {
            let dialog = app.dialog.as_mut().unwrap();
            dialog.input.as_mut().unwrap().field.text = name.into();
            dialog.second_input.as_mut().unwrap().field.text = command.into();
            dialog.choice = 1; // This project only.
            app.answer_dialog(true);
        };
        app.edit_scripts(1);
        assert!(app.dialog.as_ref().unwrap().items.is_empty());
        for (name, command) in [("Dev", "npm run dev"), ("Build", "npm run build -- --out 'a b'")] {
            app.answer_dialog_alternate();
            fill(&mut app, name, command);
            assert!(app.is_showing_scripts(), "back to the list");
        }
        assert_eq!(names(&app), "Dev,Build");
        // A name is used once; the question stays.
        app.answer_dialog_alternate();
        fill(&mut app, "Dev", "x");
        assert!(!app.is_showing_scripts() && app.dialog.is_some());
        app.answer_dialog(false);

        let enabled = |app: &App, i: usize| app.dialog.as_ref().unwrap().items[i].actions.iter().map(|a| a.enabled).collect::<Vec<_>>();
        assert!(enabled(&app, 0).is_empty(), "the heading");
        assert_eq!((enabled(&app, 1), enabled(&app, 2)), (vec![true, false, true, true, true], vec![true, true, false, true, true]));
        app.answer_dialog_item_action(1, 1);
        assert!(app.is_showing_scripts(), "a dimmed button does nothing");
        app.answer_dialog_item_action(2, 1);
        assert_eq!(names(&app), "Build,Dev");
        app.answer_dialog_item_action(2, 3);
        assert_eq!(app.dialog.as_ref().unwrap().choice, 1, "as it is");
        fill(&mut app, "Dev server", "npm run dev");
        assert_eq!(names(&app), "Build,Dev server");
        // As another window, or the next launch, reads them.
        assert_eq!(Settings::load(&dir.path().join("settings.ini")).project_scripts, app.settings.project_scripts);

        app.answer_dialog_item_action(1, 4);
        assert_eq!(names(&app), "Dev server");
        let undo = app.toast.take().and_then(|t| t.action).unwrap();
        (undo.handler)(&mut app);
        assert_eq!(names(&app), "Build,Dev server");
        assert_eq!(app.dialog.as_ref().unwrap().items.len(), 3, "the list follows");
        app.answer_dialog(true);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn a_script_is_for_every_project_unless_said_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let shop = dir.path().join("shop");
        app.set_scripts(vec![ProjectScript::new("Dev", "npm run dev")], ScriptScope::ThisProject, &shop);
        let names = |app: &App, id| app.scripts(id).iter().map(|s| s.name.clone()).collect::<Vec<_>>().join(",");
        let fill = |app: &mut App, name: &str, command: &str, choice: Option<usize>| {
            let dialog = app.dialog.as_mut().unwrap();
            dialog.input.as_mut().unwrap().field.text = name.into();
            dialog.second_input.as_mut().unwrap().field.text = command.into();
            dialog.choice = choice.unwrap_or(dialog.choice);
            app.answer_dialog(true);
        };
        app.edit_scripts(1);
        app.answer_dialog_alternate();
        fill(&mut app, "Pull", "git pull", None);
        app.answer_dialog_alternate();
        fill(&mut app, "Log", "git log -5", None);
        assert_eq!((names(&app, 1), names(&app, 3)), ("Dev,Pull,Log".into(), "Pull,Log".into()));
        let rows = |app: &App| app.dialog.as_ref().unwrap().items.iter().map(|i| (i.is_header, i.title.clone())).collect::<Vec<_>>();
        let listed = rows(&app);
        assert_eq!(listed.iter().map(|r| r.0).collect::<Vec<_>>(), [true, false, true, false, false]);
        assert!(listed[0].1.contains("shop") && listed[3].1 == "Pull");
        // A name stands for one script in the menu, whichever kind it is.
        app.answer_dialog_alternate();
        fill(&mut app, "Dev", "x", None);
        assert!(!app.is_showing_scripts());
        app.answer_dialog(false);

        // Each kind has its own order.
        app.answer_dialog_item_action(3, 1);
        assert_eq!(names(&app, 3), "Pull,Log", "the first of its kind");
        app.answer_dialog_item_action(4, 1);
        assert_eq!((names(&app, 1), names(&app, 3)), ("Dev,Log,Pull".into(), "Log,Pull".into()));

        // The project's own for all of them, and one of theirs for this project only.
        app.answer_dialog_item_action(1, 3);
        fill(&mut app, "Dev", "npm run dev", Some(0));
        assert_eq!((names(&app, 1), names(&app, 3)), ("Log,Pull,Dev".into(), "Log,Pull,Dev".into()));
        assert!(app.settings.project_scripts.is_empty());
        app.answer_dialog_item_action(1, 3);
        fill(&mut app, "Log here", "git log -5", Some(1));
        assert_eq!((names(&app, 1), names(&app, 3)), ("Log here,Pull,Dev".into(), "Pull,Dev".into()));
        let read = Settings::load(&dir.path().join("settings.ini"));
        assert_eq!((read.global_scripts, read.project_scripts), (app.settings.global_scripts.clone(), app.settings.project_scripts.clone()));

        // Undo brings one back to every project.
        app.answer_dialog_item_action(3, 4);
        assert_eq!(names(&app, 3), "Dev");
        let undo = app.toast.take().and_then(|t| t.action).unwrap();
        (undo.handler)(&mut app);
        assert_eq!(names(&app, 3), "Pull,Dev");
    }

    #[test]
    fn the_menu_offers_the_scripts_in_a_menu_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        assert!(!app.run_script_item(1).unwrap().title.contains("Run"), "no scripts yet");
        let shop = dir.path().join("shop");
        app.set_scripts(vec![ProjectScript::new("Dev", "npm run dev"), ProjectScript::new("Build", "make")], ScriptScope::ThisProject, &shop);
        let titles = |app: &mut App, id| -> Vec<String> {
            let scripts = app.run_script_item(id).unwrap().submenu.unwrap();
            scripts(app).into_iter().map(|i| i.title).collect()
        };
        let shown = titles(&mut app, 1);
        assert_eq!(shown.len(), 4);
        assert_eq!(shown[..2], ["Dev", "Build"]);
        // Its own first, then every project's (#136), a line between.
        app.set_scripts(vec![ProjectScript::new("Pull", "git pull")], ScriptScope::EveryProject, &shop);
        let shown = titles(&mut app, 1);
        assert_eq!(shown[..shown.len() - 1], ["Dev", "Build", "", "Pull", ""]);
        assert_eq!(titles(&mut app, 3)[..2], ["Pull", ""]);
        app.projects.push(Project::new(9, "ssh://tester@example.com/E:/work/app".into()));
        assert!(app.run_script_item(9).is_none());
    }

    /// Runs the script `name` in a project, with `program` in the foreground of every terminal; the terminal it got.
    fn start(app: &mut App, name: &str, project: ProjectId, program: Option<&str>) -> SessionId {
        let launch = Launch::new("/bin/sh", vec!["-c".into(), "x".into()], ShellKind::Posix);
        let script = Run::Command("x".into()).script(name);
        app.terminals.scripts_to_run.push(ScriptRun { launch, name: name.into(), script, project });
        app.start_scripts(&mut Desk { running: program.map(str::to_string), ..Default::default() });
        let session = app.terminals.sessions.last_mut().unwrap();
        session.pid = Some(1);
        session.id
    }

    /// What ran the script says that it is over.
    fn end(app: &mut App, id: SessionId) {
        app.terminals.session(id).unwrap().feed(format!("\x1b]2;{}\x07", script::OVER_TITLE).as_bytes());
        app.drain_terminal_events();
    }

    fn tab(app: &App, id: SessionId) -> Option<SessionId> {
        app.terminals.tab_of(id).map(|t| t.id)
    }

    #[test]
    fn a_run_opens_a_tab_named_after_the_script_in_the_projects_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("blog")).unwrap();
        let mut app = app(dir.path());
        start(&mut app, "Dev", 3, None);
        assert_eq!(app.selected, Some(3));
        let session = app.terminals.sessions.last().unwrap();
        assert_eq!((session.display_title(), session.subtitle()), ("Dev", "Dev"));
        assert_eq!((session.project, &session.directory), (Some(3), &dir.path().join("blog")));
        start(&mut app, "Dev", 77, None);
        assert_eq!(app.terminals.sessions.len(), 1, "a project that has gone");
    }

    /// Run again, a script takes the tab of its last run once that is over and nothing else runs there, and only then (#153).
    #[test]
    fn run_again_a_script_takes_the_tab_of_a_run_that_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let first = start(&mut app, "Dev", 1, None);
        let second = start(&mut app, "Dev", 1, None);
        assert_eq!(app.terminals.tabs.len(), 2, "not known to be over, though nothing is seen to run");
        end(&mut app, second);
        assert_eq!(app.terminals.session(second).unwrap().title, "", "not for the user to read");
        let (row, busy) = (tab(&app, second), start(&mut app, "Dev", 1, Some("vim")));
        assert_eq!((app.terminals.tabs.len(), app.terminals.session(second).is_some()), (3, true), "something else runs there now");
        // Over, and back at the prompt: the same tab, a new terminal in it, and the keyboard there.
        end(&mut app, busy);
        let (row_of_busy, again) = (tab(&app, busy), start(&mut app, "Dev", 1, None));
        assert_eq!((tab(&app, again), app.terminals.tabs.len(), app.terminals.sessions.len()), (row_of_busy, 3, 3), "the tab on screen before others");
        assert!(app.terminals.session(busy).is_none() && !app.terminals.session(again).unwrap().is_started);
        assert_eq!(app.focus_request, Some(crate::app::ids::terminal(again)));
        // That one runs: the next takes the other tab whose run is over.
        let next = start(&mut app, "Dev", 1, None);
        assert_eq!((tab(&app, next), app.terminals.tabs.len()), (row, 3));
        assert!(app.terminals.session(first).is_some());

        // Another script, a file of that name and another project have tabs of their own.
        end(&mut app, next);
        start(&mut app, "Build", 1, None);
        start(&mut app, "Dev", 3, None);
        assert_eq!(app.terminals.tabs.len(), 5);
        assert_ne!(Run::File { path: "Dev".into(), first_line: String::new() }.script("Dev"), Run::Command("x".into()).script("Dev"));

        // The pane beside it stays; a terminal that could not start is no loss.
        let last = start(&mut app, "Pull", 3, None);
        let beside = app.split_terminal(crate::pane_tree::PaneAxis::Row).unwrap();
        app.terminals.session_mut(last).unwrap().has_ended = true;
        let pull = start(&mut app, "Pull", 3, None);
        assert_eq!(app.terminals.tab_of(beside).unwrap().panes.panes(), [pull, beside]);
        assert_eq!(app.terminals.tab_of(beside).unwrap().active, pull);
    }

    /// PowerShell runs the script file and comes after it: a program running, then a shell at its prompt.
    #[test]
    fn a_shell_like_the_scripts_own_program_is_free_once_the_script_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let first = start(&mut app, "run.ps1", 1, None);
        let session = app.terminals.session_mut(first).unwrap();
        (session.then, session.then_once_over) = (Some("pwsh".into()), true);
        start(&mut app, "run.ps1", 1, Some("pwsh"));
        assert_eq!((app.terminals.tabs.len(), app.terminals.session(first).unwrap().is_busy), (2, true));
        end(&mut app, first);
        start(&mut app, "run.ps1", 1, Some("pwsh"));
        assert_eq!((app.terminals.tabs.len(), app.terminals.session(first).is_none()), (2, true));
    }

    /// The shells there are here, for real: whatever ran the script says when it is over, and the terminal is free for the
    /// next run (#153).
    #[test]
    fn real_shells_say_when_the_script_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let mut shells = Vec::new();
        if cfg!(windows) {
            // The third takes no script of ours: the command prompt runs it, and that shell comes after.
            let known = ["cmd.exe", "powershell.exe -NoLogo", "powershell.exe -NoLogo -NoExit -Command Write-Host"];
            shells.extend(known.iter().filter_map(|c| Shell::from_command(c)));
            shells.extend(crate::core::external_editor::locate("pwsh.exe").and_then(|_| Shell::from_command("pwsh.exe -NoLogo")));
            shells.extend(crate::terminal::git_bash().map(|p| shell(&p.to_string_lossy(), &["--login", "-i"], ShellKind::Posix)));
        } else {
            shells.push(shell("/bin/sh", &[], ShellKind::Posix));
        }
        // Runs `command` until `done` says so, given the terminal and what is on its screen.
        let until = |usual: &Shell, command: &str, done: &dyn Fn(&Session, &str) -> bool| {
            let mut app = app(dir.path());
            let run = Run::Command(command.into());
            let (launch, script) = (launch(&run, dir.path(), usual, "$ x", false).unwrap(), run.script("Dev"));
            app.terminals.scripts_to_run.push(ScriptRun { launch, name: "Dev".into(), script, project: 1 });
            app.start_scripts(&mut Desk::default());
            let id = app.terminals.sessions[0].id;
            app.terminals.session_mut(id).unwrap().start(80, 24, (8.0, 16.0));
            let deadline = Instant::now() + crate::PATIENCE;
            loop {
                app.drain_terminal_events();
                let session = app.terminals.session(id).unwrap_or_else(|| panic!("{command} by {usual:?}: ended"));
                let shown = {
                    use alacritty_terminal::index::{Column, Line, Point};
                    session.term.lock().bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(23), Column(79)))
                };
                if done(session, &shown) {
                    break;
                }
                assert!(!session.has_ended && Instant::now() < deadline, "{command} by {usual:?}: {shown}");
                std::thread::sleep(Duration::from_millis(20));
            }
            app.terminals.terminate_all();
        };
        let has = |shown: &str, line: &str| shown.lines().any(|l| l.trim() == line);
        for usual in &shells {
            until(usual, "echo ran", &|session, shown| session.can_run_again() && has(shown, "ran"));
            if usual.kind != ShellKind::Cmd && !usual.args.iter().any(|a| a == "-Command") {
                until(usual, "echo ran # and a comment", &|session, shown| session.can_run_again() && has(shown, "ran"));
            }
            // Stopped with Ctrl+C; the shells of Windows itself say nothing then, the key is what counts.
            if usual.kind == ShellKind::Posix {
                let stopped = Cell::new(false);
                until(usual, "echo runs; sleep 50; echo not reached", &|session, shown| {
                    assert!(stopped.get() || !session.can_run_again(), "{usual:?}: {shown}");
                    if !stopped.get() && has(shown, "runs") {
                        session.write_input([3]);
                        stopped.set(true);
                    }
                    stopped.get() && session.can_run_again() && !has(shown, "not reached")
                });
            }
        }
    }

    /// Over SSH what runs is out of sight: once something was typed after the script, the terminal is left alone.
    #[test]
    fn over_ssh_a_terminal_typed_in_since_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.projects.push(Project::new(9, "ssh://tester@example.com/srv/app".into()));
        let first = start(&mut app, "Dev", 9, None);
        app.terminals.session(first).unwrap().write_input("\x03");
        end(&mut app, first);
        // The terminal's answers to the shell's questions are nobody's typing.
        app.terminals.session(first).unwrap().write("\x1b[1;1R");
        let second = start(&mut app, "Dev", 9, Some("nc"));
        assert_eq!((app.terminals.tabs.len(), app.terminals.session(first).is_none()), (1, true));
        end(&mut app, second);
        app.terminals.session(second).unwrap().write_input("top\r");
        start(&mut app, "Dev", 9, None);
        assert_eq!((app.terminals.tabs.len(), app.terminals.session(second).is_some()), (2, true));
    }
}
