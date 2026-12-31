//! `DiffCode terminal` (#226): a program, or the user at a prompt, has the main window open a terminal tab and run a
//! command in it. Off until allowed in Settings › Tools, as other programs run commands that way.

use std::path::{Path, PathBuf};

use super::project::ProjectId;
use super::launch::is_within;
use super::project_scripts::{launch, Launch, Run};
use super::{project_tree, App};
use crate::core::lang::l;
use crate::core::{lf, script, ssh, wsl};
use crate::terminal::Shell;

/// A tab in a folder, and what it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalRequest {
    pub directory: PathBuf,
    /// The tab's name; none for what runs in it.
    pub title: Option<String>,
    /// Close the tab once the command is over, instead of leaving the user's shell in it.
    pub closes: bool,
    /// Open the tab without bringing anything forward: the window, the project and the tab on screen stay, and so does
    /// the keyboard.
    pub background: bool,
    /// One word: a command as typed at the prompt. Several: a program and its arguments, as they are.
    pub words: Vec<String>,
}

/// The longest title a tab takes.
const LONGEST_TITLE: usize = 200;

/// Has a DiffCode started for it take a request, its parts following.
pub const ARGUMENT: &str = "--new-terminal";

/// What `DiffCode terminal …` comes to.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Help,
    /// It cannot be: why, and whether that is for how it was written.
    Wrong(String, bool),
    Open(TerminalRequest),
}

/// A tab's name out of what was given: one line, nothing a terminal would act on, not longer than a tab may take.
fn title_of(text: &str) -> Option<String> {
    let shown: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let title: String = shown.trim().chars().take(LONGEST_TITLE).collect();
    (!title.is_empty()).then_some(title)
}

/// Reads the arguments after the program's name; `None` when they are none of this. Where something has that name,
/// `terminal` before anything but an option is it: a folder, or a side of a comparison.
pub fn asked(args: &[String], cwd: Option<&Path>) -> Option<Asked> {
    let after = args.strip_prefix(&["terminal".to_string()])?;
    if !after.first().is_some_and(|next| next.starts_with('-')) && cwd.is_some_and(|cwd| cwd.join("terminal").exists()) {
        return None;
    }
    let wrong = |text: String| Some(Asked::Wrong(text, true));
    let (mut directory, mut title, mut closes, mut background) = (cwd.map(Path::to_path_buf).unwrap_or_default(), None, false, false);
    let mut rest = after.iter();
    let words: Vec<String> = loop {
        let Some(argument) = rest.next() else { break Vec::new() };
        let (name, value) = match argument.split_once('=') {
            Some((name @ ("--cwd" | "--title"), value)) => (name, Some(value.to_string())),
            _ => (argument.as_str(), None),
        };
        match name {
            "--" => break rest.cloned().collect(),
            "--cwd" | "--title" => {
                let Some(value) = value.or_else(|| rest.next().cloned()) else {
                    return wrong(lf!("{name} needs a value", "{name} 后面要写内容"));
                };
                if name == "--cwd" {
                    directory = super::launch::clean(&directory.join(value));
                } else {
                    title = title_of(&value);
                }
            }
            "--close" => closes = true,
            "--background" => background = true,
            "-h" | "--help" => return Some(Asked::Help),
            _ if name.starts_with('-') => return wrong(lf!("unknown option: {name}", "没有这个选项：{name}")),
            _ => return wrong(l("write -- before the command", "命令前面要写 --")),
        }
    };
    if words.first().is_none_or(|w| w.trim().is_empty()) {
        return wrong(l("no command after --", "-- 后面没有命令"));
    }
    // Its name goes to the main window as text.
    if !directory.is_dir() || directory.to_str().is_none() {
        let folder = directory.display().to_string();
        return Some(Asked::Wrong(lf!("no such folder: {folder}", "没有这个文件夹：{folder}"), false));
    }
    Some(Asked::Open(TerminalRequest { directory, title, closes, background, words }))
}

pub fn usage() -> String {
    l(
        "usage: DiffCode terminal [options] -- command...
Runs the command in a new terminal tab in DiffCode's main window.

  --cwd <folder>    where to run it (the current folder otherwise)
  --title <title>   the tab's name
  --close           close the tab once the command is over; otherwise your shell stays in it
  --background      leave the window, the project and the tab on screen as they are

One word after -- is a command as typed at the prompt: DiffCode terminal -- \"npm run build && npm test\"
Several are a program and its arguments, handed over as they are: DiffCode terminal -- npm run dev
It has to be allowed first in DiffCode: Settings > Tools > Allow DiffCode terminal.",
        "用法：DiffCode terminal [选项] -- 命令...
在 DiffCode 主窗口里新开一个终端标签，运行这条命令。

  --cwd <文件夹>    在哪里运行（默认是当前文件夹）
  --title <标题>    标签的名字
  --close           命令结束后关闭标签；不加时留在你的 shell 里
  --background      窗口、当前项目和当前标签都保持原样

-- 后面只有一个词时，它是一条在提示符后输入的命令：DiffCode terminal -- \"npm run build && npm test\"
有几个词时，它们是程序和它的参数，原样传过去：DiffCode terminal -- npm run dev
要先在 DiffCode 里允许：设置 → 工具 → 允许 DiffCode terminal。",
    )
}

pub fn not_allowed() -> String {
    l(
        "not allowed yet. Turn it on in DiffCode: Settings > Tools > Allow DiffCode terminal",
        "还没有允许。请在 DiffCode 里打开：设置 → 工具 → 允许 DiffCode terminal",
    )
}

/// Runs `DiffCode terminal …` as far as that goes without a window: the exit code, or `None` when the arguments are none
/// of this. `say` prints a text, an error or not; `hand_over` has the main window take the request, or says why not.
pub fn command(args: &[String], cwd: Option<&Path>, is_allowed: bool, say: &dyn Fn(&str, bool), hand_over: &dyn Fn(&TerminalRequest) -> Result<(), String>) -> Option<i32> {
    let wrong = |text: &str| say(&format!("DiffCode terminal: {text}"), true);
    Some(match asked(args, cwd)? {
        Asked::Help => {
            say(&usage(), false);
            0
        }
        Asked::Wrong(text, true) => {
            wrong(&format!("{text}\n{}", usage()));
            2
        }
        Asked::Wrong(text, false) => {
            wrong(&text);
            1
        }
        // The window looks too.
        Asked::Open(_) if !is_allowed => {
            wrong(&not_allowed());
            1
        }
        Asked::Open(request) => match hand_over(&request) {
            Ok(()) => 0,
            Err(text) => {
                wrong(&text);
                1
            }
        },
    })
}

/// The main window that is there would not take the request.
pub fn not_taken() -> String {
    l(
        "the DiffCode that is running did not take it. If DiffCode was updated meanwhile, restart it",
        "正在运行的 DiffCode 没有接收。如果刚更新过，请重启它",
    )
}

impl TerminalRequest {
    /// Its parts, for another DiffCode: as arguments after `ARGUMENT`, or with a zero byte after each.
    pub fn parts(&self) -> Vec<String> {
        let flag = |on: bool| if on { "1" } else { "0" }.to_string();
        let mut parts = vec![self.directory.to_string_lossy().into_owned(), self.title.clone().unwrap_or_default(), flag(self.closes), flag(self.background)];
        parts.extend(self.words.iter().cloned());
        parts
    }

    pub fn from_parts(parts: &[String]) -> Option<TerminalRequest> {
        let [directory, title, closes, background, words @ ..] = parts else { return None };
        let flag = |text: &String| match text.as_str() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        let directory = PathBuf::from(directory);
        let request = TerminalRequest { title: title_of(title), closes: flag(closes)?, background: flag(background)?, words: words.to_vec(), directory };
        (words.first().is_some_and(|w| !w.trim().is_empty()) && request.directory.is_dir()).then_some(request)
    }

    pub fn encode(&self) -> Vec<u8> {
        self.parts().iter().flat_map(|part| part.bytes().filter(|b| *b != 0).chain([0])).collect()
    }

    pub fn decode(bytes: &[u8]) -> Option<TerminalRequest> {
        let text = std::str::from_utf8(bytes.strip_suffix(&[0])?).ok()?;
        TerminalRequest::from_parts(&text.split('\0').map(str::to_string).collect::<Vec<_>>())
    }

    /// What the tab says it runs, at its top.
    fn banner(&self) -> String {
        let shown = match &self.words[..] {
            [command] => command.clone(),
            words if cfg!(windows) => words.join(" "),
            words => script::sh_words(words),
        };
        let shown: String = shown.chars().map(|c| if c.is_control() && c != '\n' { ' ' } else { c }).collect();
        format!("$ {shown}")
    }
}

/// The requests the window took, opened in the order they came, each once it is known what runs it and whose it is.
#[derive(Default)]
pub struct AskedTerminals {
    waiting: Vec<AskedTerminal>,
    last: u64,
}

struct AskedTerminal {
    number: u64,
    request: TerminalRequest,
    found: Option<(Result<Launch, String>, Option<ProjectId>)>,
}

/// The project whose tab it is: the innermost that holds the folder. For one in a group's folder but in none of its
/// projects, the group's project on screen, else its first. `None` when no project and no group holds it.
fn owner(directory: &Path, projects: &[(ProjectId, PathBuf)], groups: &[(PathBuf, Vec<ProjectId>)], current: Option<ProjectId>) -> Option<ProjectId> {
    // The command names the folder with or without the links that the list has; looked up only when the names as they are
    // do not tell, and not in a distro, which that would start.
    let real = |path: &Path| wsl::location(path).is_none().then(|| path.canonicalize().ok()).flatten();
    let resolved = std::cell::OnceCell::new();
    let holds = |folder: &Path, links: bool| {
        if links {
            let directory = resolved.get_or_init(|| real(directory)).as_ref();
            directory.zip(real(folder)).is_some_and(|(directory, folder)| is_within(directory, &folder))
        } else {
            is_within(directory, folder)
        }
    };
    let depth = |folder: &Path| folder.components().count();
    let project = |links| projects.iter().filter(|(_, folder)| holds(folder, links)).max_by_key(|(_, folder)| depth(folder)).map(|(id, _)| *id);
    if let Some(id) = project(false).or_else(|| project(true)) {
        return Some(id);
    }
    let group = |links| groups.iter().filter(|(folder, members)| !members.is_empty() && holds(folder, links)).max_by_key(|(folder, _)| depth(folder));
    let (_, members) = group(false).or_else(|| group(true))?;
    current.filter(|id| members.contains(id)).or(members.first().copied())
}

impl App {
    /// Another DiffCode, started with a request, handed it to this window; or this one was started with it.
    pub fn take_terminal_request(&mut self, request: TerminalRequest) {
        if !self.started {
            self.pending_terminals.push(request);
            return;
        }
        if !self.settings.read_terminal_from_command_line() {
            // The command says so itself; a program that asks without it is told nothing.
            self.show_toast(l("A program asked for a terminal, which Settings › Tools does not allow", "有程序要新开终端标签，但「设置 → 工具」里没有允许"));
            return;
        }
        if self.needs_missing_git() {
            self.show_toast(l("DiffCode needs Git", "DiffCode 需要 Git"));
            return;
        }
        if self.selected.is_none() {
            // With no project there is only the start page, and no place for terminals.
            self.show_toast(l("Add a project first: terminals open beside it", "请先添加一个项目，终端才有地方打开"));
            return;
        }
        let run = match &request.words[..] {
            [command] => Run::Command(command.clone()),
            words => Run::Words(words.to_vec()),
        };
        let is_here = |id: &ProjectId| self.project(*id).is_some_and(|p| !ssh::is_remote(&p.url));
        let projects: Vec<(ProjectId, PathBuf)> = self.projects.iter().filter(|p| is_here(&p.id)).map(|p| (p.id, p.url.clone())).collect();
        let folders = self.settings.groups.iter().filter(|g| !project_tree::is_own_group(&project_tree::key(g)) && !ssh::is_remote(g));
        let groups: Vec<(PathBuf, Vec<ProjectId>)> =
            folders.map(|g| (g.clone(), self.group_projects(g).into_iter().filter(|id| is_here(id)).collect())).collect();
        let (directory, banner, closes, current) = (request.directory.clone(), request.banner(), request.closes, self.selected);
        self.terminals.asked.last += 1;
        let number = self.terminals.asked.last;
        self.terminals.asked.waiting.push(AskedTerminal { number, request, found: None });
        // Asking for the login shell's PATH takes a moment, the first time.
        self.jobs.spawn(
            move || (launch(&run, &directory, &Shell::default_shell(), &banner, closes), owner(&directory, &projects, &groups, current)),
            move |app: &mut App, found| {
                if let Some(asked) = app.terminals.asked.waiting.iter_mut().find(|a| a.number == number) {
                    asked.found = Some(found);
                }
            },
        );
    }

    /// Opens the tabs asked for that are ready.
    pub(super) fn open_asked_terminals(&mut self) {
        while self.terminals.asked.waiting.first().is_some_and(|a| a.found.is_some()) {
            let asked = self.terminals.asked.waiting.remove(0);
            match asked.found {
                Some((Ok(launch), owner)) => {
                    let owner = owner.filter(|id| self.project(*id).is_some());
                    self.open_asked_terminal(asked.request, launch, owner);
                }
                Some((Err(missing), _)) => self.show_toast(missing),
                None => {}
            }
        }
    }

    fn open_asked_terminal(&mut self, request: TerminalRequest, launch: Launch, owner: Option<ProjectId>) {
        let id = if request.background {
            self.add_terminal_out_of_sight(owner, request.directory)
        } else {
            if let Some(owner) = owner.filter(|id| self.selected != Some(*id)) {
                self.select(owner);
            }
            // What is being answered, in a dialog or a popup, keeps the keyboard.
            self.add_terminal(owner, request.directory, self.popup.is_none())
        };
        let size = self.usual_terminal_size(owner);
        let Some(session) = self.terminals.session_mut(id) else { return };
        launch.give(session);
        session.name = request.title;
        session.closes_at_end = request.closes;
        if request.background {
            // Out of sight nothing lays it out, which is when the others start.
            session.start(size.0, size.1, (8.0, 16.0));
        }
    }

    /// What has to go on for these requests while the window draws nothing. False once there is nothing left to do.
    pub(super) fn serve_asked_terminals(&mut self) -> bool {
        if !self.started {
            return true;
        }
        super::jobs::Jobs::run(self, |app| &mut app.jobs);
        self.open_asked_terminals();
        self.drain_terminal_events();
        !self.terminals.asked.waiting.is_empty() || self.terminals.sessions.iter().any(|s| s.is_given_running())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::app::Popup;
    use crate::terminal::SessionId;
    use std::cell::RefCell;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn request(directory: &Path, command: &[&str]) -> TerminalRequest {
        TerminalRequest { directory: directory.to_path_buf(), title: None, closes: false, background: false, words: words(command) }
    }

    #[test]
    fn the_command_is_read_with_its_options() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("app")).unwrap();
        let read = |args: &[&str]| asked(&words(args), Some(dir.path()));
        assert_eq!(read(&["terminal", "--", "npm", "run", "a b"]), Some(Asked::Open(request(dir.path(), &["npm", "run", "a b"]))));
        let all = read(&["terminal", "--cwd", "app", "--title", " Dev\n\u{1b}]2;x ", "--close", "--background", "--", "ls", "--", "--close"]);
        let full = TerminalRequest { title: Some("Dev  ]2;x".into()), closes: true, background: true, ..request(&dir.path().join("app"), &["ls", "--", "--close"]) };
        assert_eq!(all, Some(Asked::Open(full)));
        let apart = TerminalRequest { title: Some("a=b".into()), ..request(&dir.path().join("app"), &["ls"]) };
        assert_eq!(read(&["terminal", "--cwd=./app/../app", "--title=a=b", "--", "ls"]), Some(Asked::Open(apart)));
        assert_eq!(read(&["terminal", "--help"]), Some(Asked::Help));

        // Written wrong, each with a word on what is.
        let wrong = |args: &[&str]| match read(args) {
            Some(Asked::Wrong(text, usage)) => (text, usage),
            other => panic!("{args:?}: {other:?}"),
        };
        for (args, says) in [
            (&["terminal", "--closee", "--", "ls"][..], "--closee"),
            (&["terminal", "--title"], "--title"),
            (&["terminal", "--close", "ls"], "--"),
            (&["terminal", "--"], "--"),
            (&["terminal", "--", " "], "--"),
            (&["terminal", "--close"], "--"),
            (&["terminal"], "--"),
        ] {
            let (text, usage) = wrong(args);
            assert!(usage && text.contains(says), "{args:?}: {text}");
        }
        let (text, usage) = wrong(&["terminal", "--cwd", "gone", "--", "ls"]);
        assert!(!usage && text.contains("gone"));
    }

    #[test]
    fn a_folder_called_terminal_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let read = |args: &[&str]| asked(&words(args), Some(dir.path()));
        assert_eq!((read(&[]), read(&["app"]), read(&["other", "terminal"]), read(&["--in-main", "terminal"])), (None, None, None, None));
        assert!(read(&["terminal"]).is_some() && read(&["terminal", "other"]).is_some());
        std::fs::create_dir(dir.path().join("terminal")).unwrap();
        assert_eq!((read(&["terminal"]), read(&["terminal", "other"])), (None, None));
        assert!(read(&["terminal", "--", "ls"]).is_some());
    }

    #[test]
    fn a_request_comes_through_whole() {
        let dir = tempfile::tempdir().unwrap();
        let full = TerminalRequest { title: Some("开发".into()), closes: true, background: true, ..request(dir.path(), &["a\nb; $(x) \"%PATH%\"", "", "-n"]) };
        for request in [request(dir.path(), &["ls"]), full] {
            assert_eq!(TerminalRequest::decode(&request.encode()), Some(request.clone()));
            let args: Vec<String> = [ARGUMENT.to_string()].into_iter().chain(request.parts()).collect();
            let launch = |args: &[String]| crate::app::launch::decide(args, Some(dir.path()), None, &[], 3);
            assert_eq!(launch(&args), crate::app::launch::Launch::Terminal(request));
            // As one launch, however many words there are.
            assert_eq!(crate::app::launch::Shares::of(&args, Some(dir.path())).own, args);
        }
        let folder = dir.path().to_str().unwrap();
        for bad in ["", "\0", "x\0y", &format!("{folder}\0\00\00\0"), &format!("{folder}\0\02\00\0ls\0"), &format!("{folder}\0\00\00\0ls"), &format!("{folder}/gone\0\00\00\0ls\0")] {
            assert_eq!(TerminalRequest::decode(bad.as_bytes()), None, "{bad:?}");
        }
    }

    #[test]
    fn the_command_hands_over_only_what_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str], is_allowed: bool, taken: Result<(), String>| {
            let (said, handed) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
            let say = |text: &str, is_error: bool| said.borrow_mut().push((text.lines().next().unwrap().to_string(), is_error));
            let hand_over = |request: &TerminalRequest| {
                handed.borrow_mut().push(request.words.join(" "));
                taken.clone()
            };
            let code = command(&words(args), Some(dir.path()), is_allowed, &say, &hand_over);
            (code, said.into_inner(), handed.into_inner())
        };
        let ls = ["terminal", "--", "ls"];
        assert_eq!(run(&ls, true, Ok(())), (Some(0), vec![], words(&["ls"])));
        assert_eq!(run(&ls, true, Err("no".into())), (Some(1), vec![("DiffCode terminal: no".into(), true)], words(&["ls"])));
        let (code, said, handed) = run(&ls, false, Ok(()));
        assert!(code == Some(1) && handed.is_empty() && said[0].1 && said[0].0.contains("Allow DiffCode terminal"), "{said:?}");
        for args in [&["terminal", "ls"][..], &["terminal", "npm", "run", "dev"]] {
            let (code, said, handed) = run(args, true, Ok(()));
            assert!(code == Some(2) && said[0].0.contains("write -- before the command") && handed.is_empty(), "{said:?}");
        }
        let (code, said, _) = run(&["terminal", "--x"], true, Ok(()));
        assert!(code == Some(2) && said[0].0.contains("--x") && said[0].1);
        let (code, said, _) = run(&["terminal", "-h"], false, Ok(()));
        assert!(code == Some(0) && said[0].0.starts_with("usage: DiffCode terminal") && !said[0].1);
    }

    #[test]
    fn the_tab_goes_to_the_project_that_holds_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        for folder in ["app/src", "app-old", "other", "group/api", "group/docs"] {
            std::fs::create_dir_all(at(folder)).unwrap();
        }
        let projects = [(1, dir.path().to_path_buf()), (2, at("app")), (3, at("app-old"))];
        let of = |path: &str| owner(&at(path), &projects, &[], None);
        assert_eq!(["app", "app/src", "app-old", "other", ""].map(of), [Some(2), Some(2), Some(3), Some(1), Some(1)]);
        assert_eq!(owner(dir.path().parent().unwrap(), &projects, &[], None), None);
        // Between a group's projects: the one on screen, if it is one of them.
        let of = |path: &str, current| owner(&at(path), &[(4, at("group/api")), (9, at("app"))], &[(at("group"), vec![4, 5]), (at("other"), vec![])], current);
        assert_eq!((of("group/docs", Some(5)), of("group/docs", Some(9)), of("group/docs", None)), (Some(5), Some(4), Some(4)));
        assert_eq!((of("group/api", Some(5)), of("other", Some(5))), (Some(4), None));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(at("app"), at("link")).unwrap();
            assert_eq!(owner(&at("link/src"), &[(2, at("app"))], &[], None), Some(2));
            assert_eq!(owner(&at("app/src"), &[(6, at("link"))], &[], None), Some(6));
        }
    }

    /// Two projects, shop on screen, and a folder of neither.
    fn app(dir: &Path) -> App {
        for folder in ["shop", "blog/posts", "notes"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        app.projects = vec![Project::new(1, dir.join("shop")), Project::new(2, dir.join("blog"))];
        app.next_project_id = 3;
        app.selected = Some(1);
        app.started = true;
        app.set_terminal_from_command_line(true);
        app
    }

    /// Has the app take the request, and waits until its tab is open.
    fn open(app: &mut App, request: TerminalRequest) -> SessionId {
        let before = app.terminals.sessions.len();
        app.take_terminal_request(request);
        for _ in crate::patience() {
            app.serve_asked_terminals();
            if app.terminals.sessions.len() > before {
                return app.terminals.sessions.last().unwrap().id;
            }
        }
        panic!("no tab: {:?}", app.toast.as_ref().map(|t| &t.text));
    }

    #[test]
    fn a_tab_opens_in_its_project_and_takes_the_keyboard() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let mut dev = request(&dir.path().join("blog/posts"), &["echo", "hi"]);
        (dev.title, dev.closes) = (Some("Dev".into()), true);
        let id = open(&mut app, dev);
        assert_eq!((app.selected, app.terminals.visible, app.shown_terminal(), app.focus_request), (Some(2), true, Some(id), Some(crate::app::ids::terminal(id))));
        let session = app.terminals.session(id).unwrap();
        assert_eq!((session.display_title(), session.project, &session.directory), ("Dev", Some(2), &dir.path().join("blog/posts")));
        assert!(session.closes_at_end && session.is_given && !session.is_started, "started when it is laid out");
        // What is being answered keeps the keyboard.
        app.focus_request = None;
        app.popup = Some(Popup::Settings);
        let id = open(&mut app, request(&dir.path().join("blog"), &["ls"]));
        assert_eq!((app.shown_terminal(), app.focus_request), (Some(id), None));
    }

    #[test]
    fn a_folder_of_no_project_has_a_tab_that_the_list_shows() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let id = open(&mut app, request(&dir.path().join("notes"), &["ls"]));
        assert_eq!((app.selected, app.shown_terminal(), app.terminal_list_shown()), (Some(1), Some(id), false), "the only one, on screen");
        app.select(2);
        assert_ne!(app.shown_terminal(), Some(id));
        assert!(app.terminal_list_shown(), "the only way back to it");
        app.select_terminal(app.terminals.tab_of(id).unwrap().id);
        assert_eq!((app.selected, app.shown_terminal()), (Some(2), Some(id)));
        // The home folder's brings no list (#76).
        let mut app = super::tests::app(dir.path());
        app.open_terminal_home();
        app.select(2);
        assert!(!app.terminal_list_shown());
    }

    /// Nothing the user looks at changes, and the command runs all the same.
    #[test]
    fn a_tab_in_the_background_leaves_the_screen_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let mine = app.open_terminal_with(1, None, false).unwrap();
        let other = app.open_terminal_with(2, None, false).unwrap();
        app.select_terminal(app.terminals.tab_of(mine).unwrap().id);
        app.focus_request = None;
        let screen = |app: &App| (app.selected, app.terminals.visible, app.shown_terminal(), app.focus_request);
        let made = dir.path().join("blog/made here");
        let make = |closes| TerminalRequest { background: true, closes, ..request(&dir.path().join("blog"), &["git", "init", "-q", "made here"]) };
        for (visible, folder) in [(true, "blog"), (false, "blog"), (false, "notes")] {
            app.terminals.visible = visible;
            let before = screen(&app);
            let id = open(&mut app, TerminalRequest { directory: dir.path().join(folder), ..make(false) });
            assert_eq!(screen(&app), before);
            assert!(app.terminals.session(id).unwrap().is_started);
            app.select(2);
            assert_eq!(app.shown_terminal(), Some(other), "the one used last there stays that");
            app.select(1);
        }
        for _ in crate::patience() {
            if !app.serve_asked_terminals() && made.is_dir() && dir.path().join("notes/made here").is_dir() {
                break;
            }
        }
        assert!(made.is_dir() && dir.path().join("notes/made here").is_dir());
        // With `--close` the tab goes, however its command ended.
        for (closes, words) in [(true, words(&["git", "no-such-command"])), (true, words(&["git", "--version"]))] {
            let id = open(&mut app, TerminalRequest { words, ..make(closes) });
            for _ in crate::patience() {
                app.serve_asked_terminals();
                if app.terminals.session(id).is_none() {
                    break;
                }
            }
            assert!(app.terminals.session(id).is_none());
        }
        assert!(!app.serve_asked_terminals(), "nothing left to do");
        app.terminals.terminate_all();
    }

    #[test]
    fn nothing_opens_until_it_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        assert!(!Settings::load(&dir.path().join("none.ini")).terminal_from_command_line, "off by itself");
        app.set_terminal_from_command_line(false);
        let ls = || request(&dir.path().join("shop"), &["ls"]);
        app.take_terminal_request(ls());
        assert!(app.toast.take().is_some() && app.terminals.asked.waiting.is_empty());
        // Allowed in another window meanwhile; saving here keeps it.
        let mut other = Settings::load(&dir.path().join("settings.ini"));
        other.terminal_from_command_line = true;
        other.save();
        open(&mut app, ls());
        app.settings.save();
        assert!(Settings::load(&dir.path().join("settings.ini")).terminal_from_command_line);

        // With no project there is no place for it; before the window is up it waits.
        let mut empty = App::new(Settings::load(&dir.path().join("settings.ini")));
        empty.take_terminal_request(ls());
        assert_eq!((empty.pending_terminals.len(), empty.toast.is_none(), empty.serve_asked_terminals()), (1, true, true));
        empty.started = true;
        empty.take_terminal_request(ls());
        assert!(empty.toast.is_some() && empty.terminals.asked.waiting.is_empty());
    }

    /// Several come in the order they were asked for, whichever is ready first.
    #[test]
    fn requests_open_in_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        for title in ["one", "two", "three"] {
            app.take_terminal_request(TerminalRequest { title: Some(title.into()), ..request(&dir.path().join("shop"), &["ls"]) });
        }
        for _ in crate::patience() {
            app.serve_asked_terminals();
            if app.terminals.sessions.len() == 3 {
                break;
            }
        }
        assert_eq!(app.terminals.sessions.iter().map(|s| s.display_title().to_string()).collect::<Vec<_>>(), ["one", "two", "three"]);
    }
}
