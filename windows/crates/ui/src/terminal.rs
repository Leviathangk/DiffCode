//! One terminal: a shell on a pseudo-console (ConPTY on Windows, a pty elsewhere), its screen kept by
//! alacritty_terminal, and how keys, the mouse and pasted text reach the program.
//!
//! The screen lives behind a lock the reading thread also takes; the interface locks it only to draw and to act.

use std::path::{Path, PathBuf};
use std::cell::Cell;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::event::{EventListener, Notify, OnResize, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, Msg, Notifier};
pub use alacritty_terminal::grid::{Dimensions, Scroll};
pub use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
pub use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
pub use alacritty_terminal::term::cell::Flags;
pub use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty;
pub use alacritty_terminal::vte::ansi::{Color as TermColor, CursorShape, NamedColor, Rgb};
use alacritty_terminal::vte::ansi::{CursorStyle, Handler, Processor, StdSyncHandler};

use crate::app::project::ProjectId;
use crate::core::lf;
use crate::input::{Key, Modifiers, MouseButton};
use crate::platform::Waker;
use crate::terminal_calls::{clean, cut, CallWatch, Listened};
use crate::theme_file::{Colors, Slot};

pub type SessionId = u64;

/// Lines of history per terminal: each costs memory for every column whether used or not.
pub const SCROLLBACK_LINES: usize = 2000;

/// What a terminal tells the interface.
pub enum News {
    Screen(TermEvent),
    /// A program asks for a notification with this text (#190).
    Said(String),
}

/// Hands the reading thread's news to the interface, and wakes it.
#[derive(Clone)]
pub struct Listener {
    id: SessionId,
    tx: mpsc::Sender<(SessionId, News)>,
    waker: Option<Waker>,
}

impl Listener {
    fn send(&self, news: News) {
        let _ = self.tx.send((self.id, news));
        if let Some(wake) = &self.waker {
            wake();
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        // Nothing is done about it, and it comes of our own scrolling too: a drag held past the terminal's edge scrolls
        // in every frame, and a wake for each would bring the next frame at once, without end (#137).
        if matches!(event, TermEvent::MouseCursorDirty) {
            return;
        }
        self.send(News::Screen(event));
    }
}

struct GridSize {
    columns: usize,
    lines: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

// MARK: - Shell

/// Which shell runs, for its name and how it wants paths quoted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
    pub kind: ShellKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    PowerShell,
    Cmd,
    Posix,
}

/// Settings › Tools › Terminal shell (#92): the command a new terminal in a folder of this computer runs; None for
/// the usual shell.
static CHOSEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Sets the shell every later terminal here starts (#92); None: the usual one. Terminals already open keep theirs.
pub fn set_chosen_shell(command: Option<&str>) {
    if let Ok(mut chosen) = CHOSEN.lock() {
        *chosen = command.map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
    }
}

impl Shell {
    /// The shell a terminal in a folder of this computer runs: the one chosen in Settings (#92), else the usual one.
    pub fn default_shell() -> Shell {
        let chosen = CHOSEN.lock().ok().and_then(|c| c.clone());
        chosen.and_then(|command| Shell::from_command(&command)).unwrap_or_else(Shell::usual)
    }

    /// The shell `command` runs (#92): its program, looked for on the PATH when it has no folder, with the arguments
    /// as written. Elsewhere than Windows a program alone starts as a login shell, as the usual one does. None when the
    /// command has no words or a quote left open.
    pub fn from_command(command: &str) -> Option<Shell> {
        let mut words = crate::core::external_editor::split(command)?.into_iter();
        let program = words.next()?;
        let mut args: Vec<String> = words.collect();
        if args.is_empty() && !cfg!(windows) {
            args.push("-l".into());
        }
        let program = crate::core::external_editor::locate(&program).map_or(program, |p| p.to_string_lossy().into_owned());
        Some(Shell { kind: kind_of(&program), program, args })
    }

    /// PowerShell 7 when it is installed, else Windows PowerShell, else the command prompt. Elsewhere the user's shell.
    pub fn usual() -> Shell {
        if cfg!(windows) {
            for (exe, kind) in [("pwsh.exe", ShellKind::PowerShell), ("powershell.exe", ShellKind::PowerShell)] {
                if let Some(path) = find_on_path(exe) {
                    return Shell { program: path.to_string_lossy().into_owned(), args: vec!["-NoLogo".into()], kind };
                }
            }
            let cmd = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
            Shell { program: cmd, args: Vec::new(), kind: ShellKind::Cmd }
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
            Shell { program: shell, args: vec!["-l".into()], kind: ShellKind::Posix }
        }
    }

    /// The shell for a terminal in `directory`: inside WSL, the distro's own shell, started in that folder.
    /// On another computer (#13), ssh to it, landing in that folder with the login shell there.
    pub fn for_directory(directory: &Path) -> Shell {
        if let Some(at) = crate::core::ssh::location(directory) {
            let mut args = crate::core::ssh::config_arguments();
            args.push("-t".into());
            args.extend(at.target.arguments());
            args.push(crate::core::ssh::terminal_command(&at));
            return Shell { program: crate::core::ssh::program().to_string_lossy().into_owned(), args, kind: ShellKind::Posix };
        }
        match crate::core::wsl::location(directory) {
            Some(at) => Shell { program: "wsl.exe".into(), args: vec!["-d".into(), at.distro, "--cd".into(), at.linux], kind: ShellKind::Posix },
            None => Shell::default_shell(),
        }
    }

    /// The program's name without its folder or `.exe`; a distro's shell goes by the distro, which says more than "wsl".
    pub fn name(&self) -> String {
        let name = process_name(&self.program);
        // ssh goes by the computer it logs in to: the argument before the command.
        if name.eq_ignore_ascii_case("ssh") && self.args.len() >= 2 {
            return self.args[self.args.len() - 2].clone();
        }
        if name.eq_ignore_ascii_case("wsl") {
            if let [flag, distro, ..] = self.args.as_slice() {
                if flag == "-d" {
                    return distro.clone();
                }
            }
        }
        name
    }

    /// `path` as this shell names it (#92): Git Bash and the other MSYS shells call `D:\Git` `/d/Git`, and WSL's
    /// `/mnt/d/Git`. Paths of no drive, and every path for the other shells, stay as they are.
    pub fn native_path(&self, path: &str) -> String {
        let name = process_name(&self.program).to_lowercase();
        if self.kind != ShellKind::Posix || name == "ssh" {
            return path.to_string();
        }
        let b = path.as_bytes();
        let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/');
        if !drive {
            return path.to_string();
        }
        // WSL's own launcher, or the bash.exe Windows keeps in System32 for it.
        let wsl = name == "wsl" || self.program.to_lowercase().replace('/', "\\").ends_with("\\system32\\bash.exe");
        let letter = (b[0] as char).to_ascii_lowercase();
        let rest = path[2..].replace('\\', "/");
        if wsl { format!("/mnt/{letter}{rest}") } else { format!("/{letter}{rest}") }
    }

    /// Quotes `text` so this shell reads it back as one word. Plain paths are left as they are.
    pub fn quote(&self, text: &str) -> String {
        let safe = |c: char| c.is_ascii_alphanumeric() || "_./\\-+@:,%=".contains(c);
        if !text.is_empty() && text.chars().all(safe) {
            return text.to_string();
        }
        match self.kind {
            ShellKind::PowerShell => format!("'{}'", text.replace('\'', "''")),
            ShellKind::Cmd => format!("\"{}\"", text.replace('"', "")),
            ShellKind::Posix => format!("'{}'", text.replace('\'', "'\\''")),
        }
    }
}

/// How a shell wants paths quoted, by its program's name: PowerShell's and the command prompt's ways, else a POSIX
/// shell's (bash, zsh, fish, Git Bash, WSL).
fn kind_of(program: &str) -> ShellKind {
    match process_name(program).to_lowercase().as_str() {
        "pwsh" | "powershell" => ShellKind::PowerShell,
        "cmd" => ShellKind::Cmd,
        _ => ShellKind::Posix,
    }
}

/// What Settings calls the shell `command` runs (#92): the shells it lists by their names, any other by its command.
pub fn shell_title(command: &str) -> String {
    let program = crate::core::external_editor::split(command).and_then(|w| w.into_iter().next()).unwrap_or_default();
    let lower = program.to_lowercase().replace('/', "\\");
    match process_name(&program).to_lowercase().as_str() {
        "pwsh" => "PowerShell 7".into(),
        "powershell" => "Windows PowerShell".into(),
        "cmd" => crate::core::lang::l("Command Prompt", "命令提示符"),
        "bash" if lower.ends_with("\\git\\bin\\bash.exe") || lower.ends_with("\\git\\usr\\bin\\bash.exe") => "Git Bash".into(),
        _ => command.trim().to_string(),
    }
}

/// The usual shell's name, for Settings' "Automatic (zsh)": looked for once. On Windows it is named as the list
/// names it, "Automatic (Windows PowerShell)" rather than by its program.
pub fn usual_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| automatic_name(&Shell::usual()))
}

fn automatic_name(shell: &Shell) -> String {
    if cfg!(windows) {
        shell_title(&crate::core::external_editor::quote(&shell.program))
    } else {
        shell.name()
    }
}

/// The shells Settings offers (#92), with the command each runs: on Windows PowerShell 7, Windows PowerShell, the
/// command prompt and Git Bash, those installed; elsewhere the shells `/etc/shells` lists that are there.
pub fn installed_shells() -> Vec<(String, String)> {
    if !cfg!(windows) {
        let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
        return listed_shells(&listed, |p| crate::core::external_editor::locate(p).is_some()).into_iter().map(|p| (p.clone(), p)).collect();
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let quote = |p: &Path| crate::core::external_editor::quote(&p.to_string_lossy());
    let mut found = Vec::new();
    let pwsh = find_on_path("pwsh.exe").or_else(|| env("ProgramFiles").map(|p| p.join(r"PowerShell\7\pwsh.exe")).filter(|p| p.is_file()));
    if let Some(p) = pwsh {
        found.push(("PowerShell 7".to_string(), format!("{} -NoLogo", quote(&p))));
    }
    let windows = env("SystemRoot").map(|r| r.join(r"System32\WindowsPowerShell\v1.0\powershell.exe")).filter(|p| p.is_file());
    if let Some(p) = find_on_path("powershell.exe").or(windows) {
        found.push(("Windows PowerShell".to_string(), format!("{} -NoLogo", quote(&p))));
    }
    let cmd = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    found.push((crate::core::lang::l("Command Prompt", "命令提示符"), quote(Path::new(&cmd))));
    if let Some(bash) = git_bash() {
        found.push(("Git Bash".to_string(), format!("{} --login -i", quote(&bash))));
    }
    found
}

/// The shells in `/etc/shells` (its text) that `exists` finds, each once.
fn listed_shells(text: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if !line.starts_with('/') || !exists(line) {
            continue;
        }
        // `/bin/bash` and `/usr/bin/bash` are one shell where /bin is a link to /usr/bin.
        let real = std::fs::canonicalize(line).unwrap_or_else(|_| PathBuf::from(line));
        if !seen.contains(&real) {
            seen.push(real);
            out.push(line.to_string());
        }
    }
    out
}

/// Git for Windows' bash: where its installer puts it, for everyone or for one user, else beside the git on the PATH,
/// for Git installed anywhere else (`D:\Git`).
pub fn git_bash() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut tries: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"].iter().filter_map(|k| env(k)).map(|p| p.join(r"Git\bin\bash.exe")).collect();
    if let Some(local) = env("LOCALAPPDATA") {
        tries.push(local.join(r"Programs\Git\bin\bash.exe"));
    }
    if let Some(git) = find_on_path("git.exe") {
        tries.extend(git_bash_beside(&git));
    }
    tries.into_iter().find(|p| p.is_file())
}

/// Where Git's bash would be for `git`: Git's `cmd\git.exe`, `bin\git.exe` or `mingw64\bin\git.exe` sit one or two
/// folders below its `bin\bash.exe`.
fn git_bash_beside(git: &Path) -> Vec<PathBuf> {
    git.ancestors().skip(1).take(3).map(|dir| dir.join("bin").join("bash.exe")).collect()
}

/// `C:\Program Files\PowerShell\7\pwsh.exe` → `pwsh`.
pub fn process_name(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name);
    name.trim_start_matches('-').to_string()
}

fn find_on_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(exe)).find(|p| p.is_file())
}

// MARK: - Session

/// Whether a program is at work, told from what it prints: an agent waiting for its next task keeps running, but goes
/// quiet.
#[derive(Clone, Copy, Debug, Default)]
pub struct Activity {
    poked: Option<Instant>,
    printed: Option<Instant>,
}

impl Activity {
    /// Quiet this long, a program is waiting rather than at work.
    pub const QUIET: Duration = Duration::from_millis(2500);
    /// Output this soon after a key, a resize or a focus report is the program answering it (an echo, a redraw).
    pub const ECHO: Duration = Duration::from_millis(1000);

    /// Something was sent to the program, or its screen changed size.
    pub fn poke(&mut self, now: Instant) {
        self.poked = Some(now);
    }

    /// The program printed something. True when that counts as work.
    pub fn printed(&mut self, now: Instant) -> bool {
        if self.poked.is_some_and(|t| now.saturating_duration_since(t) < Self::ECHO) {
            return false;
        }
        self.printed = Some(now);
        true
    }

    pub fn is_recent(&self, now: Instant) -> bool {
        self.printed.is_some_and(|t| now.saturating_duration_since(t) < Self::QUIET)
    }
}

/// A terminal tab: a shell running in a project directory (or, for a tab of no project, the home folder), and the
/// screen that shows it.
pub struct Session {
    pub id: SessionId,
    /// The project the tab belongs to; None for a tab opened in the home folder.
    pub project: Option<ProjectId>,
    pub directory: PathBuf,
    pub shell: Shell,
    /// What a tab opened for a script goes by (#121), whatever runs in it.
    pub name: Option<String>,
    /// Set by the running program (OSC 0/2); empty until one does.
    pub title: String,
    /// The program in the foreground: the shell itself, or whatever it is running.
    pub process_name: String,
    /// Something other than the shell is in the foreground.
    pub is_busy: bool,
    /// The bell rang while the terminal was not being looked at.
    pub needs_attention: bool,
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub pid: Option<u32>,
    pub is_started: bool,
    pub has_ended: bool,
    /// Columns and lines the program was told.
    pub grid: (usize, usize),
    /// A drag that selects is under way.
    pub selecting: bool,
    /// The left button went down on a link, which it opened: its release is no click (#106).
    pub link_pressed: bool,
    /// Typed in before the shell started; sent once it has.
    pub pending_input: String,
    /// An input method's composition, shown at the cursor until it is committed.
    pub preedit: String,
    /// Wheel movement not yet worth a whole line.
    pub wheel_rest: f32,
    /// Where the scrollbar's thumb was grabbed, while it is dragged.
    pub scrollbar_grab: Option<f32>,
    /// The cell last reported to a program following the mouse.
    pub mouse_cell: Option<(usize, usize)>,
    /// The arguments go on the command line as they are, for `cmd.exe /s /k "…"`, which reads its own quotes.
    pub raw_args: bool,
    /// The shell that comes after a script as a child of what ran it (#121), by its process's name: it is no program the
    /// shell is busy with.
    pub then: Option<String>,
    /// What runs the script goes by that name too: until the script is over, it is the program running.
    pub then_once_over: bool,
    /// Which script of the project the tab was opened for: run again, it takes the place of a run that is over (#153).
    pub script: Option<String>,
    /// That script is over: what ran it gave the terminal a title that says so.
    script_is_over: bool,
    /// It was opened to run something: a script, or what `DiffCode terminal` was given (#226).
    pub is_given: bool,
    /// The tab goes with what it was opened to run, however that ended (#226).
    pub closes_at_end: bool,
    /// Something was typed since then.
    used_since: Cell<bool>,
    /// Ctrl+C was typed.
    interrupted: Cell<bool>,
    /// What the notification of a finished command goes by (#134).
    pub watch: crate::app::command_watch::CommandWatch,
    /// What the notification of a program that calls for the user goes by (#190).
    calls: Cell<CallWatch>,
    /// A notification was about this terminal, and it was not looked at since.
    pub has_note: bool,
    /// It is in a distro or on another computer: what runs there is out of sight.
    is_elsewhere: bool,
    notifier: Option<Notifier>,
    listener: Listener,
    started_at: Instant,
    activity: Cell<Activity>,
    /// The cursor's shape while the program chooses none.
    cursor_shape: Cell<CursorShape>,
}

/// How a terminal keeps its screen: its history, and the cursor's shape until the program chooses one.
fn term_config(cursor: CursorShape) -> Config {
    Config {
        scrolling_history: SCROLLBACK_LINES,
        default_cursor_style: CursorStyle { shape: cursor, blinking: false },
        ..Config::default()
    }
}

impl Session {
    pub fn new(id: SessionId, project: Option<ProjectId>, directory: PathBuf, tx: mpsc::Sender<(SessionId, News)>, waker: Option<Waker>) -> Session {
        let listener = Listener { id, tx, waker };
        let term = Term::new(term_config(CursorShape::Block), &GridSize { columns: 80, lines: 24 }, listener.clone());
        let shell = Shell::for_directory(&directory);
        let is_elsewhere = crate::core::wsl::location(&directory).is_some() || crate::core::ssh::location(&directory).is_some();
        Session {
            id,
            project,
            directory,
            process_name: shell.name(),
            shell,
            name: None,
            title: String::new(),
            is_busy: false,
            needs_attention: false,
            term: Arc::new(FairMutex::new(term)),
            pid: None,
            is_started: false,
            has_ended: false,
            grid: (80, 24),
            selecting: false,
            link_pressed: false,
            pending_input: String::new(),
            preedit: String::new(),
            wheel_rest: 0.0,
            scrollbar_grab: None,
            mouse_cell: None,
            raw_args: false,
            then: None,
            then_once_over: false,
            script: None,
            script_is_over: false,
            is_given: false,
            closes_at_end: false,
            used_since: Cell::new(false),
            interrupted: Cell::new(false),
            watch: Default::default(),
            calls: Default::default(),
            has_note: false,
            is_elsewhere,
            notifier: None,
            listener,
            started_at: Instant::now(),
            activity: Cell::new(Activity::default()),
            cursor_shape: Cell::new(CursorShape::Block),
        }
    }

    /// The cursor's shape chosen in Settings (#121). A program that chose its own keeps it until it gives it back
    /// (DECSCUSR 0, or a full reset).
    pub fn set_cursor_shape(&self, shape: CursorShape) {
        let before = self.cursor_shape.replace(shape);
        if before == shape {
            return;
        }
        let mut term = self.term.lock();
        // Programs that only say whether the cursor blinks, as many do on leaving, hold on to the shape it had then;
        // that is no choice of theirs.
        if term.cursor_style().shape == before {
            Handler::set_cursor_style(&mut *term, None);
        }
        term.set_options(term_config(shape));
    }

    /// A program in the foreground that printed something of its own lately: at work, not waiting for you.
    pub fn is_working(&self) -> bool {
        self.is_busy && self.activity.get().is_recent(Instant::now())
    }

    /// Output arrived from the program.
    pub fn printed(&self) {
        let (mut activity, now) = (self.activity.get(), Instant::now());
        if activity.printed(now) && self.has_program() {
            self.calls(|calls| calls.printed(now));
        }
        self.activity.set(activity);
    }

    /// Asks or tells the watch of a program that calls for the user.
    pub fn calls<T>(&self, act: impl FnOnce(&mut CallWatch) -> T) -> T {
        let mut calls = self.calls.get();
        let answer = act(&mut calls);
        self.calls.set(calls);
        answer
    }

    /// Something runs in it that may call for the user. In a distro or on another computer that is out of sight: there,
    /// the shell counts too.
    pub fn has_program(&self) -> bool {
        self.is_busy || self.is_elsewhere
    }

    pub fn is_elsewhere(&self) -> bool {
        self.is_elsewhere
    }

    /// The program takes text that is typed or pasted, as agents do and shells at their prompt. A build does not.
    pub fn takes_text(&self) -> bool {
        self.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Something goes on here whose end is waited for.
    pub fn is_watched(&self) -> bool {
        self.watch.is_open() || self.calls.get().is_open()
    }

    /// What a program that calls for the user goes by: the name on the tab, which an agent gives its task.
    pub fn call_name(&self) -> String {
        cut(&clean(self.display_title()).unwrap_or_else(|| self.process_name.clone()), 60)
    }

    fn poke(&self) {
        let mut activity = self.activity.get();
        activity.poke(Instant::now());
        self.activity.set(activity);
    }

    /// The program gave the terminal a title.
    pub fn set_title(&mut self, title: String) {
        // Windows puts words of its own around it ("Administrator:", the program the command prompt runs next).
        if self.is_given && title.contains(crate::core::script::OVER_TITLE) {
            self.script_is_over = true;
            self.title.clear();
        } else {
            self.title = title;
        }
    }

    /// What it was opened to run is not over yet.
    pub fn is_given_running(&self) -> bool {
        self.is_given && self.is_started && !self.has_ended && !self.script_is_over
    }

    /// Whether the program running, `name`, is only the shell that came after the script.
    pub fn is_shell_after(&self, name: &str) -> bool {
        (self.script_is_over || !self.then_once_over) && self.then.as_ref().is_some_and(|then| then.eq_ignore_ascii_case(name))
    }

    /// Whether the script it was opened for may run here again (#153): the last run is over, and nothing else goes on in
    /// the terminal. Where that is out of sight, only one nothing was typed in since will do.
    pub fn can_run_again(&self) -> bool {
        if self.has_ended {
            return true;
        }
        if !self.script_is_over {
            // PowerShell and the command prompt drop the rest of the line at Ctrl+C, the word that the script is over with it.
            return cfg!(windows) && self.shell.kind != ShellKind::Posix && self.interrupted.get() && !self.is_busy;
        }
        if self.is_elsewhere {
            return !self.used_since.get();
        }
        // The programs of Git Bash and its like (vim, say) are to Windows no children of the shell.
        let shell = self.then.clone().unwrap_or_else(|| self.shell.name());
        let hidden = cfg!(windows) && ["bash", "sh", "zsh", "fish"].iter().any(|s| shell.eq_ignore_ascii_case(s));
        !self.is_busy && !(hidden && self.used_since.get())
    }

    pub fn display_title(&self) -> &str {
        if let Some(name) = &self.name {
            name
        } else if self.title.is_empty() {
            &self.process_name
        } else {
            &self.title
        }
    }

    /// What the program says it is doing, when that adds something to its name; a script's tab keeps the script's name.
    pub fn subtitle(&self) -> &str {
        if let Some(name) = &self.name {
            name
        } else if self.title == self.process_name {
            ""
        } else {
            &self.title
        }
    }

    /// Launches the shell, sized for the pane it is in, so the first prompt is laid out for it.
    /// A path as this terminal's shell reaches it: a Windows path is put as the distro sees it in a WSL terminal.
    pub fn shell_path(&self, path: &str) -> String {
        // A file on another computer (#13), as the shell there knows it.
        if let Some(at) = crate::core::ssh::location(Path::new(path)) {
            return at.path;
        }
        crate::core::wsl::location(&self.directory).and_then(|at| at.linux_path(path)).unwrap_or_else(|| self.shell.native_path(path))
    }

    pub fn start(&mut self, columns: usize, lines: usize, cell: (f32, f32)) {
        if self.is_started {
            return;
        }
        self.is_started = true;
        self.started_at = Instant::now();
        self.resize_grid(columns, lines);
        let directory = if self.directory.is_dir() { self.directory.clone() } else { home_dir() };
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".to_string(), "xterm-256color".to_string());
        env.insert("COLORTERM".to_string(), "truecolor".to_string());
        env.insert("TERM_PROGRAM".to_string(), "DiffCode".to_string());
        env.insert("TERM_PROGRAM_VERSION".to_string(), env!("CARGO_PKG_VERSION").to_string());
        if cfg!(windows) && crate::core::ssh::location(&self.directory).is_none() {
            // A login bash of Git for Windows (#92) stays in the folder it starts in rather than going home, also when
            // it comes after an AI review in the command prompt. The other shells pay it no mind.
            env.insert("CHERE_INVOKING".to_string(), "1".to_string());
        }
        if crate::core::wsl::location(&self.directory).is_some() {
            // A distro's shell sees only the variables WSLENV names.
            let names = ["TERM", "COLORTERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION"];
            env.insert("WSLENV".to_string(), crate::core::wsl::environment_list(std::env::var("WSLENV").ok().as_deref(), &names));
        }
        let options = tty::Options {
            shell: Some(tty::Shell::new(self.shell.program.clone(), self.shell.args.clone())),
            working_directory: Some(directory),
            drain_on_exit: false,
            env,
            #[cfg(windows)]
            escape_args: !self.raw_args,
        };
        let size = window_size(columns, lines, cell);
        let pty = match tty::new(&options, size, self.id) {
            Ok(pty) => pty,
            Err(e) => return self.could_not_start(&e.to_string()),
        };
        self.pid = pty_pid(&pty);
        let listener = self.listener.clone();
        let pty = Listened::new(pty, move |text| listener.send(News::Said(text)));
        match EventLoop::new(self.term.clone(), self.listener.clone(), pty, false, false) {
            Ok(event_loop) => {
                self.notifier = Some(Notifier(event_loop.channel()));
                event_loop.spawn();
                let pending = std::mem::take(&mut self.pending_input);
                self.write(pending.into_bytes());
            }
            Err(e) => self.could_not_start(&e.to_string()),
        }
    }

    fn could_not_start(&mut self, reason: &str) {
        self.has_ended = true;
        let program = self.shell.program.clone();
        let text = lf!("Could not start {program}: {reason}", "无法启动 {program}：{reason}");
        self.feed(format!("{text}\r\n").as_bytes());
    }

    /// When the shell was started.
    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    /// The shell exited. True when the pane should close; false when it failed to start and stays up to say so.
    pub fn exited(&mut self, success: bool) -> bool {
        if self.has_ended {
            return false;
        }
        self.has_ended = true;
        self.notifier = None;
        if !success && !self.closes_at_end && self.started_at.elapsed().as_secs_f32() < 1.5 {
            let program = self.shell.program.clone();
            let text = lf!("{program} ended as soon as it started.", "{program} 一启动就退出了。");
            self.feed(format!("\r\n{text}\r\n").as_bytes());
            return false;
        }
        true
    }

    /// Ends the shell and everything it started.
    pub fn terminate(&mut self) {
        self.has_ended = true;
        if let Some(n) = self.notifier.take() {
            let _ = n.0.send(Msg::Shutdown);
        }
    }

    /// Writes to the program: keys, pasted text, the terminal's own replies.
    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        if let Some(n) = &self.notifier {
            let bytes: Vec<u8> = bytes.into();
            if !bytes.is_empty() {
                self.poke();
                n.notify(bytes);
            }
        }
    }

    /// Typing goes to the bottom of the history, where the prompt is.
    pub fn write_input(&self, bytes: impl Into<Vec<u8>>) {
        {
            let mut term = self.term.lock();
            if term.grid().display_offset() != 0 {
                term.scroll_display(Scroll::Bottom);
            }
            term.selection = None;
        }
        let bytes: Vec<u8> = bytes.into();
        self.used_since.set(self.used_since.get() || self.script_is_over);
        self.interrupted.set(self.interrupted.get() || bytes == [3]);
        self.calls(|calls| calls.saw(Instant::now()));
        self.write(bytes);
    }

    /// Text as if the program had printed it.
    pub fn feed(&self, bytes: &[u8]) {
        let mut parser: Processor<StdSyncHandler> = Processor::new();
        let mut term = self.term.lock();
        parser.advance(&mut *term, bytes);
    }

    fn resize_grid(&mut self, columns: usize, lines: usize) {
        self.grid = (columns, lines);
        self.term.lock().resize(GridSize { columns, lines });
    }

    /// The pane changed size: the screen reflows and the program is told.
    pub fn resize(&mut self, columns: usize, lines: usize, cell: (f32, f32)) {
        let (columns, lines) = (columns.max(2), lines.max(1));
        if (columns, lines) == self.grid {
            return;
        }
        self.resize_grid(columns, lines);
        self.poke();
        if let Some(n) = &mut self.notifier {
            n.on_resize(window_size(columns, lines, cell));
        }
    }

    /// Wipes the screen and history, then asks the shell to draw its prompt again.
    pub fn clear(&self) {
        {
            let mut term = self.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        self.feed(b"\x1b[H\x1b[2J\x1b[3J");
        match self.shell.kind {
            ShellKind::Cmd => self.write("cls\r"),
            _ => self.write("\x0c"),
        }
    }

    pub fn paste(&self, text: &str) {
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write_input(paste_bytes(text, bracketed));
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }
}

fn window_size(columns: usize, lines: usize, cell: (f32, f32)) -> WindowSize {
    WindowSize { num_lines: lines as u16, num_cols: columns as u16, cell_width: cell.0.round().max(1.0) as u16, cell_height: cell.1.round().max(1.0) as u16 }
}

#[cfg(windows)]
fn pty_pid(pty: &tty::Pty) -> Option<u32> {
    pty.child_watcher().pid().map(|p| p.get())
}

#[cfg(unix)]
fn pty_pid(pty: &tty::Pty) -> Option<u32> {
    Some(pty.child().id())
}

fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Whether `path` is inside `root` (for the folder chip on a pane opened elsewhere).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(x, y)| x == y)
}

/// The program in the foreground under a shell, from a list of running processes (id, parent id, executable):
/// the deepest of the shell's descendants, the newest of equals, leaving out console hosts. None when the shell has
/// nothing running.
///
/// A distro's shell (`wsl.exe`) never counts as busy: under it are only WSL's own processes (a second `wsl.exe`, then
/// `wslhost.exe`), and what runs inside the distro is no Windows process at all.
///
/// Git Bash is two processes: `bin\bash.exe` only starts the shell, `usr\bin\bash.exe`, and waits for it.
///
/// `born` tells when a process started, where a process keeps the id of a parent that has gone and another process may go
/// by that id since: what is older than its parent is no child of it.
pub fn foreground_among(processes: &[(u32, u32, String)], shell: u32, born: &dyn Fn(u32) -> Option<u64>) -> Option<String> {
    let is_wsl = processes.iter().any(|(pid, _, name)| *pid == shell && name.eq_ignore_ascii_case("wsl.exe"));
    if is_wsl {
        return None;
    }
    // `wslhost.exe`: WSL's helper under a `wsl` the user ran from another shell, which then goes by "wsl".
    let host = |name: &str| {
        let n = name.to_ascii_lowercase();
        n == "conhost.exe" || n == "openconsole.exe" || n == "wslhost.exe"
    };
    let is_child = |pid: u32, parent: u32| match (born(pid), born(parent)) {
        (Some(child), Some(parent)) => child >= parent,
        _ => true,
    };
    let bash = |pid: u32| processes.iter().any(|(p, _, name)| *p == pid && (name.eq_ignore_ascii_case("bash.exe") || name.eq_ignore_ascii_case("sh.exe")));
    let mut below = processes.iter().filter(|(pid, parent, name)| *parent == shell && !host(name) && is_child(*pid, shell)).map(|(pid, ..)| *pid);
    let shell = match (below.next(), below.next()) {
        (Some(only), None) if bash(shell) && bash(only) => only,
        _ => shell,
    };
    let mut best: Option<(usize, usize)> = None;
    let mut level: Vec<u32> = vec![shell];
    let mut depth = 0;
    let mut seen = std::collections::HashSet::from([shell]);
    while !level.is_empty() && depth < 32 {
        depth += 1;
        let mut next = Vec::new();
        for (i, (pid, parent, name)) in processes.iter().enumerate() {
            if level.contains(parent) && !host(name) && is_child(*pid, *parent) && seen.insert(*pid) {
                next.push(*pid);
                if best.is_none_or(|(d, j)| depth > d || (depth == d && i > j)) {
                    best = Some((depth, i));
                }
            }
        }
        level = next;
    }
    let name = &processes[best?.1].2;
    let lower = name.to_ascii_lowercase();
    Some(if lower.ends_with(".exe") { name[..name.len() - 4].to_string() } else { name.clone() })
}

// MARK: - Input

/// What a key press sends to the program, xterm style. None for keys whose text arrives as typed text.
pub fn key_bytes(key: Key, mods: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    // xterm's modifier parameter: 1 + Shift + 2·Alt + 4·Ctrl.
    let m = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
    let cursor = |c: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let tilde = |n: u8| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[{n};{m}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };
    let alt = |bytes: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        out
    };
    Some(match key {
        Key::Up => cursor('A'),
        Key::Down => cursor('B'),
        Key::Right => cursor('C'),
        Key::Left => cursor('D'),
        Key::Home => cursor('H'),
        Key::End => cursor('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F(n @ 1..=4) => {
            let c = (b'P' + n - 1) as char;
            if m > 1 {
                format!("\x1b[1;{m}{c}").into_bytes()
            } else {
                format!("\x1bO{c}").into_bytes()
            }
        }
        Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize]),
        Key::F(_) => return None,
        Key::Enter => alt(b"\r"),
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => alt(b"\t"),
        Key::Backspace => alt(if mods.ctrl { b"\x08" } else { b"\x7f" }),
        Key::Escape => alt(b"\x1b"),
        Key::Space if mods.ctrl => alt(b"\x00"),
        Key::Space if mods.alt => b"\x1b ".to_vec(),
        Key::Space => return None,
        Key::Char(c) if mods.ctrl && !mods.alt => {
            let byte = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0,
                '[' | '3' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '-' | '/' | '7' => 31,
                '8' => 127,
                _ => return None,
            };
            vec![byte]
        }
        Key::Char(c) if mods.alt && !mods.ctrl => {
            let c = if mods.shift { c.to_ascii_uppercase() } else { c };
            let mut out = vec![0x1b];
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            out
        }
        Key::Char(_) | Key::Shift => return None,
    })
}

/// Pasted text: line breaks as Enter, and fenced when the program asked to tell a paste from typing.
pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        // The fence's own markers cannot come from inside the paste.
        let clean = text.replace("\x1b[201~", "").replace('\x1b', "");
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// A mouse report for a program that asked for the mouse. `button`: None for movement with nothing held.
#[allow(clippy::too_many_arguments)]
pub fn mouse_report(mode: TermMode, button: Option<MouseButton>, wheel: Option<bool>, pressed: bool, motion: bool, column: usize, line: usize, mods: Modifiers) -> Option<Vec<u8>> {
    let mut code: u8 = match (wheel, button) {
        (Some(up), _) => {
            if up {
                64
            } else {
                65
            }
        }
        (None, Some(MouseButton::Left)) => 0,
        (None, Some(MouseButton::Middle)) => 1,
        (None, Some(MouseButton::Right)) => 2,
        (None, None) => 3,
        _ => return None,
    };
    if motion {
        code += 32;
    }
    code += 4 * u8::from(mods.shift) + 8 * u8::from(mods.alt) + 16 * u8::from(mods.ctrl);
    let (x, y) = (column + 1, line + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed || wheel.is_some() { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // The original encoding: one byte each, and no telling which button went up.
    if x > 222 || y > 222 {
        return None;
    }
    let code = if !pressed && wheel.is_none() { 3 + (code & !3) } else { code };
    Some(vec![0x1b, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8])
}

// MARK: - Colours

/// The terminal's palette: a background, a foreground and the 16 ANSI colours, from one side of the colour scheme.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub selection: (u32, f32),
    pub ansi: [u32; 16],
}

impl Palette {
    /// One side of a scheme. The terminal's colours are opaque: alpha only counts for the selection.
    pub fn of(colors: &Colors) -> Palette {
        let rgb = |slot: Slot| colors[slot] >> 8;
        let mut ansi = [0; 16];
        for (i, slot) in [
            Slot::AnsiBlack,
            Slot::AnsiRed,
            Slot::AnsiGreen,
            Slot::AnsiYellow,
            Slot::AnsiBlue,
            Slot::AnsiMagenta,
            Slot::AnsiCyan,
            Slot::AnsiWhite,
            Slot::AnsiBrightBlack,
            Slot::AnsiBrightRed,
            Slot::AnsiBrightGreen,
            Slot::AnsiBrightYellow,
            Slot::AnsiBrightBlue,
            Slot::AnsiBrightMagenta,
            Slot::AnsiBrightCyan,
            Slot::AnsiBrightWhite,
        ]
        .into_iter()
        .enumerate()
        {
            ansi[i] = rgb(slot);
        }
        let selection = colors[Slot::TerminalSelection];
        Palette {
            background: rgb(Slot::TerminalBackground),
            foreground: rgb(Slot::TerminalForeground),
            cursor: rgb(Slot::TerminalCursor),
            selection: (selection >> 8, (selection & 0xFF) as f32 / 255.0),
            ansi,
        }
    }

    /// Colour `index` of the 256: the 16 above, then xterm's 6×6×6 cube and grey ramp.
    pub fn indexed(&self, index: u8) -> u32 {
        match index {
            0..=15 => self.ansi[index as usize],
            16..=231 => {
                let i = index - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v as u32 };
                (level(i / 36) << 16) | (level((i / 6) % 6) << 8) | level(i % 6)
            }
            _ => {
                let v = 8 + 10 * (index - 232) as u32;
                (v << 16) | (v << 8) | v
            }
        }
    }

    /// A cell colour as RGB, with colours the program set (OSC 4/10/11) taking precedence.
    pub fn resolve(&self, color: TermColor, overrides: &alacritty_terminal::term::color::Colors) -> u32 {
        let rgb = |c: Rgb| ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32;
        match color {
            TermColor::Spec(c) => rgb(c),
            TermColor::Indexed(i) => overrides[i as usize].map(rgb).unwrap_or_else(|| self.indexed(i)),
            TermColor::Named(n) => {
                if let Some(c) = overrides[n as usize] {
                    return rgb(c);
                }
                let idx = n as usize;
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
                    NamedColor::Background => self.background,
                    NamedColor::Cursor => self.cursor,
                    NamedColor::DimForeground => mix(self.foreground, self.background, 0.35),
                    _ if idx < 16 => self.ansi[idx],
                    // Dim black … dim white follow the cursor in the enum.
                    _ => {
                        let base = idx.saturating_sub(NamedColor::DimBlack as usize).min(7);
                        mix(self.ansi[base], self.background, 0.35)
                    }
                }
            }
        }
    }

    /// The reply to a program asking for colour `index` (OSC 4/10/11/12).
    pub fn rgb(&self, index: usize) -> Rgb {
        let c = match index {
            0..=255 => self.indexed(index as u8),
            256 => self.foreground,
            257 => self.background,
            258 => self.cursor,
            _ => self.foreground,
        };
        Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
    }
}

/// `a` moved `t` of the way to `b`.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

/// A character from the Private Use Area: the icons shell prompts such as oh-my-posh and Starship draw from Nerd
/// Fonts (#117).
pub fn is_icon(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// The size to draw an icon `width` wide at `size` in, so it fits `room`; `None` when it fits as it is. Some Nerd
/// Font cuts are wider than the terminal's cells (Symbols Nerd Font Mono's icons are a square em): left as they are,
/// they would cover the next character.
pub fn fitted_icon_size(size: f32, width: f32, room: f32) -> Option<f32> {
    (width > room + 0.5 && width > 0.0).then(|| ((size * room / width) * 4.0).floor() / 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nerd_font_icon_wider_than_its_room_is_drawn_smaller() {
        assert!(is_icon('\u{E0B0}') && is_icon('\u{F418}') && is_icon('\u{F0A1}') && is_icon('\u{F0001}'));
        assert!(!is_icon('A') && !is_icon('中') && !is_icon('→') && !is_icon('😀'));
        // A square-em icon at 13 pt in one 7.6-wide cell, then with the blank after it as well.
        assert_eq!(fitted_icon_size(13.0, 13.0, 7.6), Some(7.5));
        assert_eq!(fitted_icon_size(13.0, 13.0, 15.2), None);
        assert_eq!(fitted_icon_size(13.0, 7.8, 7.6), None);
    }

    #[test]
    fn a_terminal_for_a_folder_on_another_computer_logs_in_there() {
        let shell = Shell::for_directory(Path::new("ssh://me@server:2222/srv/my app/src"));
        assert_eq!(shell.kind, ShellKind::Posix);
        assert_eq!(process_name(&shell.program), "ssh");
        let n = shell.args.len();
        assert_eq!(&shell.args[n - 5..n - 1], ["-t", "-p", "2222", "me@server"]);
        assert_eq!(shell.args[n - 1], "cd -- '/srv/my app/src' 2>/dev/null; exec \"${SHELL:-/bin/sh}\" -l");
        assert_eq!(shell.name(), "me@server");
        // One that runs Windows (#168): a line for its command prompt, which starts Git Bash; the rest is the same.
        let shell = Shell::for_directory(Path::new("ssh://me@pc/D:/my app"));
        assert_eq!((shell.kind, shell.name().as_str()), (ShellKind::Posix, "me@pc"));
        assert!(shell.args.last().unwrap().contains("& cd /d \"D:\\my app\" & "), "{:?}", shell.args);
    }

    #[test]
    fn a_shell_that_fails_at_once_stays_to_say_so_but_not_a_command_with_close() {
        let ends = |closes, success| {
            let mut session = Session::new(1, None, std::env::temp_dir(), mpsc::channel().0, None);
            session.closes_at_end = closes;
            session.exited(success)
        };
        assert!(!ends(false, false) && ends(false, true));
        // `--close` (#226): on Windows the shell ends with what the command ended with.
        assert!(ends(true, false) && ends(true, true));
    }

    #[test]
    fn foreground_is_the_deepest_child() {
        let foreground_among = |list: &[(u32, u32, String)], shell| super::foreground_among(list, shell, &|_| None);
        let p = |pid: u32, parent: u32, name: &str| (pid, parent, name.to_string());
        let list = vec![p(10, 1, "pwsh.exe"), p(11, 1, "conhost.exe"), p(20, 10, "node.exe"), p(30, 20, "git.exe"), p(31, 10, "OpenConsole.exe")];
        assert_eq!(foreground_among(&list, 10).as_deref(), Some("git"));
        assert_eq!(foreground_among(&list[..2], 10), None);
        let list = vec![p(10, 1, "cmd.exe"), p(20, 10, "a.exe"), p(21, 10, "b.EXE")];
        assert_eq!(foreground_among(&list, 10).as_deref(), Some("b"));
        // As WSL 3 starts a distro's shell, seen on a real PC.
        let list = vec![p(10, 1, "wsl.exe"), p(11, 10, "conhost.exe"), p(20, 10, "wsl.exe"), p(30, 20, "wslhost.exe"), p(40, 30, "conhost.exe")];
        assert_eq!(foreground_among(&list, 10), None, "a WSL terminal");
        let mut from_pwsh = vec![p(5, 1, "pwsh.exe")];
        from_pwsh.extend(list.iter().map(|(pid, parent, name)| (*pid, if *parent == 1 { 5 } else { *parent }, name.clone())));
        assert_eq!(foreground_among(&from_pwsh, 5).as_deref(), Some("wsl"), "wsl run from PowerShell");
        // Git Bash at its prompt, with a program of Windows', and with a script.
        let mut list = vec![p(10, 1, "bash.exe"), p(20, 10, "bash.exe"), p(30, 20, "bash.exe"), p(40, 30, "PING.EXE")];
        assert_eq!(foreground_among(&list[..2], 10), None);
        assert_eq!(foreground_among(&list, 10).as_deref(), Some("PING"));
        assert_eq!(foreground_among(&list[..3], 10).as_deref(), Some("bash"));
        list[0].2 = "pwsh.exe".into();
        assert_eq!(foreground_among(&list[..2], 10).as_deref(), Some("bash"), "bash run from PowerShell");
        // Its parent has gone, and the shell has that id now: older than the shell, it is no child of it.
        let list = vec![p(10, 1, "pwsh.exe"), p(20, 10, "browser.exe"), p(30, 20, "browser.exe"), p(40, 10, "node.exe")];
        let born = |pid: u32| Some(if pid == 20 || pid == 30 { 5 } else { u64::from(pid) });
        assert_eq!(super::foreground_among(&list, 10, &born).as_deref(), Some("node"));
        assert_eq!(super::foreground_among(&list[..3], 10, &born), None);
    }

    #[test]
    fn a_distro_shell_is_named_after_the_distro() {
        let wsl = Shell { program: "wsl.exe".into(), args: vec!["-d".into(), "Ubuntu-24.04".into(), "--cd".into(), "/home/me".into()], kind: ShellKind::Posix };
        assert_eq!(wsl.name(), "Ubuntu-24.04");
        let pwsh = Shell { program: r"C:\Program Files\PowerShell\7\pwsh.exe".into(), args: vec!["-NoLogo".into()], kind: ShellKind::PowerShell };
        assert_eq!(pwsh.name(), "pwsh");
    }

    #[test]
    fn keys_follow_xterm() {
        let normal = TermMode::empty();
        assert_eq!(key_bytes(Key::Up, Modifiers::NONE, normal), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes(Key::Up, Modifiers::NONE, TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
        assert_eq!(key_bytes(Key::Left, Modifiers::CTRL, normal), Some(b"\x1b[1;5D".to_vec()));
        assert_eq!(key_bytes(Key::Char('c'), Modifiers::CTRL, normal), Some(vec![3]));
        assert_eq!(key_bytes(Key::Char('b'), Modifiers::ALT, normal), Some(b"\x1bb".to_vec()));
        assert_eq!(key_bytes(Key::F(5), Modifiers::NONE, normal), Some(b"\x1b[15~".to_vec()));
        assert_eq!(key_bytes(Key::Tab, Modifiers::SHIFT, normal), Some(b"\x1b[Z".to_vec()));
        assert_eq!(key_bytes(Key::Char('a'), Modifiers::NONE, normal), None);
    }

    #[test]
    fn pastes_are_fenced_when_asked() {
        assert_eq!(paste_bytes("a\nb", false), b"a\rb".to_vec());
        assert_eq!(paste_bytes("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~".to_vec());
    }

    #[test]
    fn shells_quote_their_own_way() {
        let ps = Shell { program: "pwsh.exe".into(), args: vec![], kind: ShellKind::PowerShell };
        let cmd = Shell { program: "cmd.exe".into(), args: vec![], kind: ShellKind::Cmd };
        let sh = Shell { program: "/bin/zsh".into(), args: vec![], kind: ShellKind::Posix };
        assert_eq!(ps.quote("src/main.rs"), "src/main.rs");
        assert_eq!(ps.quote("a b's"), "'a b''s'");
        assert_eq!(cmd.quote("a b"), "\"a b\"");
        assert_eq!(sh.quote("a b's"), "'a b'\\''s'");
        assert_eq!(process_name(r"C:\Program Files\PowerShell\7\pwsh.exe"), "pwsh");
        assert_eq!(process_name("-zsh"), "zsh");
    }

    #[test]
    fn mouse_reports() {
        let sgr = TermMode::SGR_MOUSE | TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(mouse_report(sgr, Some(MouseButton::Left), None, true, false, 4, 2, Modifiers::NONE), Some(b"\x1b[<0;5;3M".to_vec()));
        assert_eq!(mouse_report(sgr, Some(MouseButton::Left), None, false, false, 4, 2, Modifiers::NONE), Some(b"\x1b[<0;5;3m".to_vec()));
        assert_eq!(mouse_report(sgr, None, Some(true), true, false, 0, 0, Modifiers::NONE), Some(b"\x1b[<64;1;1M".to_vec()));
    }

    #[test]
    fn palette_cube() {
        let p = Palette::of(&crate::theme_file::standard().dark);
        assert_eq!(p.indexed(16), 0x000000);
        assert_eq!(p.indexed(231), 0xFFFFFF);
        assert_eq!(p.indexed(232), 0x080808);
    }

    #[test]
    fn solarized_terminals_share_the_sixteen_and_swap_the_background() {
        let solarized = crate::theme_file::builtin("solarized").unwrap();
        let (light, dark) = (Palette::of(&solarized.light), Palette::of(&solarized.dark));
        assert_eq!(light.ansi, dark.ansi);
        assert_eq!((light.background, light.foreground), (0xFDF6E3, 0x657B83));
        assert_eq!((dark.background, dark.foreground), (0x002B36, 0x839496));
        assert_eq!(light.indexed(4), 0x268BD2);
        assert_eq!(Palette::of(&crate::theme_file::standard().light).background, 0xFFFFFF);
        let dracula = Palette::of(&crate::theme_file::builtin("dracula").unwrap().dark);
        assert_eq!((dracula.background, dracula.ansi[1], dracula.ansi[15]), (0x282A36, 0xFF5555, 0xFFFFFF));
    }

    /// A shell chosen in Settings (#92): its program and its arguments as written; a program alone elsewhere than on
    /// Windows starts as a login shell. Paths are quoted the way the program's name says.
    #[test]
    fn a_chosen_shell_runs_as_written() {
        let fish = Shell::from_command("fish -i").unwrap();
        assert_eq!((process_name(&fish.program), fish.args.clone(), fish.kind), ("fish".to_string(), vec!["-i".to_string()], ShellKind::Posix));
        let alone = Shell::from_command("zsh").unwrap();
        assert_eq!(alone.args, if cfg!(windows) { Vec::<String>::new() } else { vec!["-l".to_string()] });
        assert_eq!(Shell::from_command("pwsh -NoLogo").unwrap().kind, ShellKind::PowerShell);
        assert_eq!(Shell::from_command("cmd.exe").unwrap().kind, ShellKind::Cmd);
        let spaced = Shell::from_command("\"C:/Program Files/Git/bin/bash.exe\" --login -i").unwrap();
        assert_eq!((spaced.program.as_str(), spaced.args.len()), ("C:/Program Files/Git/bin/bash.exe", 2));
        assert!(Shell::from_command("").is_none());
        assert!(Shell::from_command("\"bash").is_none(), "a quote left open");
    }

    /// Git Bash names `D:\Git` `/d/Git`, WSL `/mnt/d/Git` (#92); other shells, and paths of no drive, keep theirs.
    #[test]
    fn paths_are_given_as_the_shell_names_them() {
        let shell = |program: &str, kind| Shell { program: program.into(), args: vec![], kind };
        let git_bash = shell(r"D:\Git\bin\bash.exe", ShellKind::Posix);
        assert_eq!(git_bash.native_path(r"E:\work\my app\a.txt"), "/e/work/my app/a.txt");
        assert_eq!(git_bash.native_path("C:"), "/c");
        assert_eq!(git_bash.native_path("src/main.rs"), "src/main.rs");
        assert_eq!(git_bash.quote(&git_bash.native_path(r"E:\my app")), "'/e/my app'");
        assert_eq!(shell("wsl.exe", ShellKind::Posix).native_path(r"D:\Git"), "/mnt/d/Git");
        assert_eq!(shell(r"C:\Windows\System32\bash.exe", ShellKind::Posix).native_path(r"D:\Git"), "/mnt/d/Git");
        assert_eq!(shell("pwsh.exe", ShellKind::PowerShell).native_path(r"D:\Git"), r"D:\Git");
        assert_eq!(shell("ssh", ShellKind::Posix).native_path(r"D:\Git"), r"D:\Git");
        assert_eq!(shell("/bin/zsh", ShellKind::Posix).native_path("/Users/me/a b"), "/Users/me/a b");
    }

    /// Settings shows the shells it lists by name, any other by its command (#92).
    #[test]
    fn shells_have_names_in_settings() {
        assert_eq!(shell_title("pwsh -NoLogo"), "PowerShell 7");
        assert_eq!(shell_title("\"C:/Windows/System32/WindowsPowerShell/v1.0/powershell.exe\" -NoLogo"), "Windows PowerShell");
        assert_eq!(shell_title("\"D:/Git/bin/bash.exe\" --login -i"), "Git Bash");
        assert_eq!(shell_title(" /usr/bin/fish "), "/usr/bin/fish");
        // Automatic names the shell it stands for as the list does on Windows, by its program elsewhere.
        let windows = Shell { program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(), args: Vec::new(), kind: ShellKind::PowerShell };
        let zsh = Shell { program: "/bin/zsh".into(), args: vec!["-l".into()], kind: ShellKind::Posix };
        if cfg!(windows) {
            assert_eq!(automatic_name(&windows), "Windows PowerShell");
        } else {
            assert_eq!(automatic_name(&zsh), "zsh");
        }
    }

    /// Git installed anywhere, `D:\Git` say: its bash is found from the git on the PATH (#92).
    #[test]
    fn git_bash_is_found_beside_git() {
        let root = PathBuf::from("D").join("Git");
        let bash = root.join("bin").join("bash.exe");
        assert!(git_bash_beside(&root.join("cmd").join("git.exe")).contains(&bash));
        assert!(git_bash_beside(&root.join("mingw64").join("bin").join("git.exe")).contains(&bash));
    }

    #[test]
    fn the_shells_listed_are_those_there_each_once() {
        let listed = "# List of acceptable shells\n/bin/zsh\n\n/bin/bash\n/bin/zsh\nfish\n/opt/gone/sh\n";
        assert_eq!(listed_shells(listed, |p| p != "/opt/gone/sh"), vec!["/bin/zsh", "/bin/bash"]);
    }

    /// The cursor has the shape chosen in Settings (#121) unless the program chose one, until it gives it back.
    #[test]
    fn the_cursor_is_the_settings_until_a_program_chooses_one() {
        let (tx, _rx) = mpsc::channel();
        let s = Session::new(1, None, std::env::temp_dir(), tx, None);
        let shape = || s.term.lock().cursor_style().shape;
        assert_eq!(shape(), CursorShape::Block);
        s.set_cursor_shape(CursorShape::Beam);
        assert_eq!(shape(), CursorShape::Beam);
        // A program's own shape stays when the setting changes, and goes back to the new one.
        s.feed(b"\x1b[4 q");
        assert_eq!(shape(), CursorShape::Underline);
        s.set_cursor_shape(CursorShape::Block);
        assert_eq!(shape(), CursorShape::Underline);
        s.feed(b"\x1b[0 q");
        assert_eq!(shape(), CursorShape::Block);
        s.feed(b"\x1b[6 q\x1bc");
        assert_eq!(shape(), CursorShape::Block, "a full reset");
        // Blinking turned off, as many programs do on leaving, chooses no shape.
        s.feed(b"\x1b[?12l");
        s.set_cursor_shape(CursorShape::Underline);
        assert_eq!(shape(), CursorShape::Underline);
        // The history is as long as it was.
        s.feed("line\r\n".repeat(60).as_bytes());
        s.set_cursor_shape(CursorShape::Beam);
        assert!(s.term.lock().grid().history_size() > 30);
    }

    /// A drag held past the terminal's edge scrolls in every frame: a wake for each would bring the next at once, and
    /// on Windows the button coming up would never have its turn (#137).
    #[test]
    fn scrolling_does_not_wake_the_window() {
        let (tx, rx) = mpsc::channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = wakes.clone();
        let waker: Waker = Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let s = Session::new(1, None, std::env::temp_dir(), tx, Some(waker));
        s.feed("line\r\n".repeat(60).as_bytes());
        let before = wakes.load(std::sync::atomic::Ordering::SeqCst);
        while rx.try_recv().is_ok() {}
        // Into the history, on past its top where nothing moves, and back.
        for lines in [1, 1, 500, 1, 1, -1, -500, -1] {
            s.scroll(lines);
        }
        assert_eq!(s.term.lock().grid().display_offset(), 0);
        s.scroll(3);
        assert_eq!(s.term.lock().grid().display_offset(), 3);
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), before);
        assert!(rx.try_recv().is_err());
        // What the program does still wakes it.
        s.feed(b"\x07");
        assert_eq!(wakes.load(std::sync::atomic::Ordering::SeqCst), before + 1);
    }

    #[test]
    fn a_program_is_at_work_while_it_prints_by_itself_and_waiting_once_quiet() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut a = Activity::default();
        assert!(!a.is_recent(t0));
        // A key and the echo right after it: not work.
        a.poke(at(0));
        a.printed(at(40));
        assert!(!a.is_recent(at(50)));
        // Printing on its own (a spinner, a timer): at work, until it has been quiet a while.
        a.printed(at(1500));
        assert!(a.is_recent(at(1600)));
        a.printed(at(3000));
        assert!(a.is_recent(at(5400)));
        assert!(!a.is_recent(at(5600)));
    }
}
