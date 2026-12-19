//! Every open terminal tab, and the panel that shows one of them beside the list of them all. Hiding the panel or
//! switching tabs or projects never restarts a shell.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::dialog::{DialogItem, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::settings::SavedTerminalTab;
use super::{ids, App, PlatformRequest};
use crate::core::lang::l;
use crate::geom::Rect;
use crate::icons::Icon;
use crate::platform::{Platform, Waker};
use crate::terminal::{Session, SessionId, TermEvent};
use crate::ui::Id;

/// The running program's name is checked this often while a terminal is on screen.
const POLL: Duration = Duration::from_millis(1500);
/// How long the panel takes to fill the window, and to go back.
pub const MAXIMIZE_SECS: f32 = 0.26;

pub struct Terminals {
    pub sessions: Vec<Session>,
    pub visible: bool,
    /// Where the terminal was drawn last frame, for files dropped on it.
    pub pane_rects: Vec<(SessionId, Rect)>,
    /// The tab picked last, in the list or by typing in it.
    pub selected: Option<SessionId>,
    /// The project that was current when a tab of no project was picked: outside the maximized panel, that tab shows
    /// while this project is current.
    home_tab_project: Option<ProjectId>,
    /// The panel fills the window, over everything else; back, it is where and as big as it was.
    pub maximized: bool,
    /// The panel is growing to fill the window (true) or shrinking back (false), since then. Its terminal keeps its size
    /// until the move ends, so the program in it redraws once.
    pub motion: Option<(Instant, bool)>,
    /// How far the tab list is scrolled.
    pub tab_scroll: crate::widgets::Scroll,
    last_active: HashMap<ProjectId, SessionId>,
    /// Tabs open when DiffCode last quit (#88), each opened again the first time its project's terminal shows, so
    /// projects not looked at start no shell.
    pub pending_tabs: Vec<SavedTerminalTab>,
    next_id: SessionId,
    tx: mpsc::Sender<(SessionId, TermEvent)>,
    rx: mpsc::Receiver<(SessionId, TermEvent)>,
    waker: Option<Waker>,
    next_poll: Option<Instant>,
    /// The terminal that had the keyboard last frame, for focus reports.
    had_focus: Option<SessionId>,
}

impl Default for Terminals {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Terminals {
            sessions: Vec::new(),
            visible: false,
            pane_rects: Vec::new(),
            selected: None,
            home_tab_project: None,
            maximized: false,
            motion: None,
            tab_scroll: Default::default(),
            last_active: HashMap::new(),
            pending_tabs: Vec::new(),
            next_id: 1,
            tx,
            rx,
            waker: None,
            next_poll: None,
            had_focus: None,
        }
    }
}

impl Terminals {
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn for_project(&self, project: ProjectId) -> impl Iterator<Item = &Session> {
        self.sessions.iter().filter(move |s| s.project == Some(project))
    }

    pub fn has_sessions(&self, project: ProjectId) -> bool {
        self.sessions.iter().any(|s| s.project == Some(project))
    }

    pub fn needs_attention(&self, project: ProjectId) -> bool {
        self.sessions.iter().any(|s| s.project == Some(project) && s.needs_attention)
    }

    /// The terminal a keyboard focus id stands for.
    pub fn focused(&self, focus: Option<Id>) -> Option<SessionId> {
        let focus = focus?;
        self.sessions.iter().find(|s| ids::terminal(s.id) == focus).map(|s| s.id)
    }

    /// Terminals with a program running in them, for the quit question.
    pub fn busy(&self) -> Vec<&Session> {
        self.sessions.iter().filter(|s| s.is_busy && !s.has_ended).collect()
    }

    pub fn terminate_all(&mut self) {
        for s in &mut self.sessions {
            s.terminate();
        }
    }

    /// How far the panel is between its place and the whole window: 0 at its place, 1 filling the window.
    pub fn maximized_amount(&self) -> f32 {
        match self.motion {
            Some((start, growing)) => {
                let t = (start.elapsed().as_secs_f32() / MAXIMIZE_SECS).min(1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                if growing {
                    eased
                } else {
                    1.0 - eased
                }
            }
            None if self.maximized => 1.0,
            None => 0.0,
        }
    }
}

/// Whether the shell has a program in the foreground, and its name.
fn check_foreground(s: &mut Session, platform: &mut dyn Platform) {
    let Some(pid) = s.pid else { return };
    match platform.foreground_process(pid) {
        Some(name) => {
            s.is_busy = !s.then.as_ref().is_some_and(|then| then.eq_ignore_ascii_case(&name));
            s.process_name = name;
        }
        None => {
            s.is_busy = false;
            s.process_name = s.shell.name();
        }
    }
}

/// A tab picked by its place in the list, or the one next to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabKey {
    Number(usize),
    Step(i32),
}

/// The keys that pick terminal tabs while a terminal has the keyboard: Alt+1 to Alt+9, Ctrl+Tab and Ctrl+Shift+Tab, and
/// on Linux, as in its terminals, Ctrl+PageDown and Ctrl+PageUp. Not Ctrl+Alt+digits: those are AltGr on many layouts.
pub fn tab_key(key: crate::input::Key, mods: crate::input::Modifiers) -> Option<TabKey> {
    use crate::input::Key;
    let (ctrl, alt, shift) = (mods.ctrl, mods.alt, mods.shift);
    match key {
        Key::Char(c @ '1'..='9') if alt && !ctrl && !shift => Some(TabKey::Number(c as usize - '0' as usize)),
        Key::Tab if ctrl && !alt => Some(TabKey::Step(if shift { -1 } else { 1 })),
        Key::PageDown if cfg!(target_os = "linux") && ctrl && !alt && !shift => Some(TabKey::Step(1)),
        Key::PageUp if cfg!(target_os = "linux") && ctrl && !alt && !shift => Some(TabKey::Step(-1)),
        _ => None,
    }
}

impl App {
    pub fn has_terminal(&self) -> bool {
        true
    }

    pub fn terminal_has_focus(&self) -> bool {
        self.terminals.focused(self.focus).is_some()
    }

    fn focused_terminal(&self) -> Option<SessionId> {
        self.terminals.focused(self.focus)
    }

    /// Every tab, in the order the sidebar lists their projects, those of no project last; a project's own in the order
    /// they were opened.
    pub fn terminal_tabs(&self) -> Vec<SessionId> {
        let order: HashMap<ProjectId, usize> = self.projects.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let mut tabs: Vec<(usize, usize, SessionId)> = self
            .terminals
            .sessions
            .iter()
            .enumerate()
            .map(|(i, s)| (s.project.and_then(|p| order.get(&p).copied()).unwrap_or(usize::MAX), i, s.id))
            .collect();
        tabs.sort();
        tabs.into_iter().map(|t| t.2).collect()
    }

    /// The tab the panel shows. Maximized, the one picked last, whatever it belongs to. Otherwise the one picked last
    /// while it belongs to the current project (a tab of no project: while the project it was picked in is current),
    /// else the current project's own.
    pub fn shown_terminal(&self) -> Option<SessionId> {
        let picked = self.terminals.selected.and_then(|id| self.terminals.session(id));
        if self.terminals.maximized {
            return picked.map(|s| s.id).or_else(|| self.terminal_tabs().first().copied());
        }
        if let Some(s) = picked {
            if s.project.or(self.terminals.home_tab_project).is_some_and(|p| Some(p) == self.selected) {
                return Some(s.id);
            }
        }
        self.selected.and_then(|p| self.active_terminal(p))
    }

    /// Whether the panel lists its tabs (#76). With one terminal in each project the list only repeats the sidebar's
    /// projects, so it goes; it comes back with a second terminal in a project. A home folder's tab doesn't bring it:
    /// people seldom work there. Maximized or with the sidebar hidden it always shows: there it is the way to the
    /// other tabs.
    pub fn terminal_list_shown(&self) -> bool {
        if self.terminals.maximized || !self.sidebar_visible {
            return true;
        }
        let mut seen = std::collections::HashSet::new();
        self.terminals.sessions.iter().any(|s| s.project.is_some_and(|p| !seen.insert(p)))
    }

    /// The terminal commands act on in a project: the focused one, else the one last used there.
    pub fn active_terminal(&self, project: ProjectId) -> Option<SessionId> {
        if let Some(id) = self.focused_terminal().filter(|id| self.terminals.session(*id).is_some_and(|s| s.project == Some(project))) {
            return Some(id);
        }
        if let Some(id) = self.terminals.last_active.get(&project).filter(|id| self.terminals.session(**id).is_some()) {
            return Some(*id);
        }
        self.terminals.for_project(project).last().map(|s| s.id)
    }

    /// Remembers the tab as the one picked, and as its project's last used.
    fn picked_terminal(&mut self, id: SessionId) {
        let Some(project) = self.terminals.session(id).map(|s| s.project) else { return };
        self.terminals.selected = Some(id);
        match project {
            Some(project) => {
                self.terminals.last_active.insert(project, id);
            }
            None if !self.terminals.maximized => self.terminals.home_tab_project = self.selected,
            None => {}
        }
    }

    /// What a project's saved tabs are filed under (#88): its folder, which stays the same from one run to the next.
    pub fn terminal_key(&self, project: ProjectId) -> Option<String> {
        self.project(project).map(|p| p.url.display().to_string())
    }

    /// Opens again the project's tabs that were open when DiffCode last quit (#88), each in its folder, the one used
    /// last there picked; tabs of the home folder come along with the first. The keyboard stays where it is. True when
    /// any opened.
    pub fn restore_terminal_tabs(&mut self, project: ProjectId) -> bool {
        if self.terminals.pending_tabs.is_empty() {
            return false;
        }
        let (Some(key), Some(url)) = (self.terminal_key(project), self.project(project).map(|p| p.url.clone())) else { return false };
        let (mut mine, mut home) = (Vec::new(), Vec::new());
        self.terminals.pending_tabs.retain(|t| {
            if t.project == key {
                mine.push(t.clone());
            } else if t.project.is_empty() {
                home.push(t.clone());
            } else {
                return true;
            }
            false
        });
        if mine.is_empty() && home.is_empty() {
            return false;
        }
        let before = self.terminals.selected;
        let (mut active, mut last) = (None, None);
        for tab in mine {
            let directory = if tab.directory.is_dir() { tab.directory } else { url.clone() };
            let id = self.add_terminal(Some(project), directory, false);
            last = Some(id);
            if tab.active {
                active = Some(id);
            }
        }
        for tab in home {
            let directory = if tab.directory.is_dir() { tab.directory } else { crate::core::util::home_dir() };
            self.add_terminal(None, directory, false);
        }
        match active.or(last) {
            Some(id) => {
                self.terminals.last_active.insert(project, id);
                self.terminals.selected = Some(id);
            }
            None => self.terminals.selected = before,
        }
        true
    }

    /// The tabs to open again next time (#88): every one open, in the list's order, and those not opened again yet.
    pub fn terminal_tabs_to_save(&self) -> Vec<SavedTerminalTab> {
        let mut tabs: Vec<SavedTerminalTab> = self
            .terminal_tabs()
            .into_iter()
            .filter_map(|id| {
                let s = self.terminals.session(id)?;
                let (project, active) = match s.project {
                    Some(p) => (self.terminal_key(p)?, self.terminals.last_active.get(&p) == Some(&id)),
                    None => (String::new(), self.terminals.selected == Some(id)),
                };
                Some(SavedTerminalTab { project, directory: s.directory.clone(), active })
            })
            .collect();
        tabs.extend(self.terminals.pending_tabs.iter().cloned());
        tabs
    }

    /// Alt+F12, as in the IDE: shows and focuses the terminal, or hides it when it already has the keyboard.
    pub fn toggle_terminal(&mut self) {
        let Some(project) = self.selected else { return };
        self.restore_terminal_tabs(project);
        let shown = self.shown_terminal();
        if self.terminals.visible && shown.is_some() && self.focused_terminal() == shown {
            // The last part on screen stays (#43).
            self.hide_terminals();
            return;
        }
        self.terminals.visible = true;
        match shown {
            Some(id) => self.focus_terminal_session(id),
            None => {
                self.open_terminal(project, None);
            }
        }
    }

    pub fn hide_terminal(&mut self) {
        if !self.terminals.visible {
            return;
        }
        let had_focus = self.terminal_has_focus();
        if self.terminals.maximized {
            self.restore_terminals(false);
        }
        self.terminals.visible = false;
        if had_focus {
            self.focus_after_hiding();
        }
    }

    /// Opens a new tab in the project and gives it the keyboard.
    pub fn open_terminal(&mut self, project: ProjectId, directory: Option<PathBuf>) -> Option<SessionId> {
        self.open_terminal_with(project, directory, true)
    }

    /// Opens a new tab in the project, giving it the keyboard if `take_focus`.
    pub fn open_terminal_with(&mut self, project: ProjectId, directory: Option<PathBuf>, take_focus: bool) -> Option<SessionId> {
        let directory = directory.or_else(|| self.project(project).map(|p| p.url.clone()))?;
        Some(self.add_terminal(Some(project), directory, take_focus))
    }

    /// A new tab in the folder of a project, from its row's menu (#121). The project comes on screen with it: the panel
    /// shows the current project's terminals.
    pub fn open_terminal_in_project(&mut self, project: ProjectId) {
        if self.selected != Some(project) {
            self.select(project);
        }
        self.open_terminal(project, None);
    }

    /// A new tab in a group's folder (#121). A tab belongs to a project, so this one goes to the group's repository on
    /// screen; from elsewhere the group's changes come on screen first.
    pub fn open_terminal_in_group(&mut self, folder: PathBuf) {
        let members = self.group_projects(&folder);
        if !self.selected.is_some_and(|id| members.contains(&id)) {
            self.select_group(folder.clone());
        }
        if let Some(id) = self.selected.filter(|id| members.contains(id)) {
            self.open_terminal(id, Some(folder));
        }
    }

    /// Opens a tab of no project, in the home folder.
    pub fn open_terminal_home(&mut self) -> SessionId {
        self.add_terminal(None, crate::core::util::home_dir(), true)
    }

    fn add_terminal(&mut self, project: Option<ProjectId>, directory: PathBuf, take_focus: bool) -> SessionId {
        // The project's tabs from last time come first, as they were (#88).
        if let Some(project) = project {
            self.restore_terminal_tabs(project);
        }
        let id = self.terminals.next_id;
        self.terminals.next_id += 1;
        let session = Session::new(id, project, directory, self.terminals.tx.clone(), self.terminals.waker.clone());
        session.set_cursor_shape(self.settings.terminal_cursor.shape());
        self.terminals.sessions.push(session);
        self.terminals.visible = true;
        self.picked_terminal(id);
        if take_focus {
            self.focus_terminal_session(id);
        }
        id
    }

    /// A terminal that runs `shell`: a command, then the usual shell in its place (#35).
    pub fn open_terminal_running(&mut self, project: ProjectId, shell: crate::terminal::Shell, raw_args: bool) -> Option<SessionId> {
        let id = self.open_terminal(project, None)?;
        let session = self.terminals.session_mut(id)?;
        session.process_name = shell.name();
        session.shell = shell;
        session.raw_args = raw_args;
        Some(id)
    }

    /// Ctrl+Shift+T or ＋: a new tab in the current project; maximized, in the project of the tab that shows (a tab of
    /// no project gets a sibling in the home folder), as a terminal opens a new tab where the current one is.
    pub fn open_terminal_in_current_project(&mut self) {
        if self.terminals.maximized {
            if let Some(shown) = self.shown_terminal().and_then(|id| self.terminals.session(id)) {
                match shown.project.filter(|p| self.project(*p).is_some()) {
                    Some(project) => {
                        self.open_terminal(project, None);
                    }
                    None => {
                        self.open_terminal_home();
                    }
                }
                return;
            }
        }
        if let Some(project) = self.selected {
            self.open_terminal(project, None);
        }
    }

    pub fn focus_terminal_session(&mut self, id: SessionId) {
        let Some(s) = self.terminals.session_mut(id) else { return };
        s.needs_attention = false;
        self.picked_terminal(id);
        self.focus_request = Some(ids::terminal(id));
    }

    /// Focus Terminal: the tab that shows, showing the panel if need be.
    pub fn focus_terminal(&mut self) {
        let Some(project) = self.selected else { return };
        self.terminals.visible = true;
        match self.shown_terminal() {
            Some(id) => self.focus_terminal_session(id),
            None => {
                self.open_terminal(project, None);
            }
        }
    }

    /// A tab was picked in the list, by its number or by stepping. Outside the maximized panel, a tab of another project
    /// shows that project, as picking it in the sidebar would; maximized, that waits until the panel goes back.
    pub fn select_terminal(&mut self, id: SessionId) {
        let Some(project) = self.terminals.session(id).map(|s| s.project) else { return };
        if !self.terminals.maximized {
            match project {
                Some(p) if Some(p) != self.selected && self.project(p).is_some() => self.select(p),
                None => self.terminals.home_tab_project = self.selected,
                _ => {}
            }
        }
        self.focus_terminal_session(id);
    }

    /// Alt+1 to Alt+9 in a terminal: the tab at that place in the list.
    pub fn select_terminal_number(&mut self, number: usize) {
        if let Some(id) = number.checked_sub(1).and_then(|i| self.terminal_tabs().get(i).copied()) {
            self.select_terminal(id);
        }
    }

    /// With a terminal focused, Ctrl+Tab (and Alt+Left/Right) walks the tabs. Returns whether one had the keyboard.
    pub fn cycle_terminal(&mut self, delta: i32) -> bool {
        let Some(focused) = self.focused_terminal() else { return false };
        let tabs = self.terminal_tabs();
        if let Some(index) = tabs.iter().position(|id| *id == focused) {
            if tabs.len() > 1 {
                let next = (index as i32 + delta).rem_euclid(tabs.len() as i32) as usize;
                self.select_terminal(tabs[next]);
            }
        }
        true
    }

    /// Ctrl+Shift+' or the panel's button: the terminals fill the window, and go back. Back, the project of the tab
    /// picked meanwhile becomes the current one.
    pub fn toggle_maximized_terminal(&mut self) {
        if self.terminals.motion.is_some() {
            return;
        }
        let Some(project) = self.selected else { return };
        if self.terminals.maximized {
            self.restore_terminals(true);
            return;
        }
        self.restore_terminal_tabs(project);
        let was_visible = self.terminals.visible;
        if self.shown_terminal().is_none() {
            self.open_terminal_with(project, None, false);
        }
        if let Some(id) = self.shown_terminal() {
            self.terminals.selected = Some(id);
        }
        self.terminals.visible = true;
        self.terminals.maximized = true;
        if was_visible {
            self.terminals.motion = Some((Instant::now(), true));
        }
        if let Some(id) = self.shown_terminal() {
            self.focus_terminal_session(id);
        }
    }

    fn restore_terminals(&mut self, animated: bool) {
        if !self.terminals.maximized {
            return;
        }
        let picked = self.terminals.selected.and_then(|id| self.terminals.session(id)).map(|s| (s.id, s.project));
        match picked {
            Some((_, Some(p))) if Some(p) != self.selected && self.project(p).is_some() => self.select(p),
            Some((_, None)) => self.terminals.home_tab_project = self.selected,
            _ => {}
        }
        self.terminals.maximized = false;
        if animated {
            self.terminals.motion = Some((Instant::now(), false));
            if let Some((id, _)) = picked {
                if self.focused_terminal().is_none_or(|f| f == id) {
                    self.focus_terminal_session(id);
                }
            }
        }
    }

    /// Called every frame: ends the panel's move once it has run its time.
    pub fn step_terminal_motion(&mut self) -> bool {
        match self.terminals.motion {
            Some((start, _)) if start.elapsed().as_secs_f32() >= MAXIMIZE_SECS => {
                self.terminals.motion = None;
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    /// Closes a terminal, asking first when that would end a running program.
    pub fn close_terminal_session(&mut self, id: SessionId) {
        let Some(s) = self.terminals.session(id) else { return };
        if !s.is_busy || s.has_ended {
            self.remove_terminal(id);
            return;
        }
        let item = DialogItem { title: s.process_name.clone(), detail: s.directory.display().to_string(), icon: Some(Icon::WindowConsole), ..Default::default() };
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::WindowConsole, l("Close this terminal?", "关闭这个终端？"), l("Close Terminal", "关闭终端"))
            .message(l("This program is still running and will be terminated.", "这个程序仍在运行，关闭终端会终止它。"))
            .confirm(move |app| app.remove_terminal(id));
        request.items = vec![item];
        self.ask(request);
    }

    /// Ctrl+Shift+W: closes the focused terminal.
    pub fn close_terminal(&mut self) {
        if let Some(id) = self.focused_terminal() {
            self.close_terminal_session(id);
        }
    }

    /// Clear Terminal (its menu, Find Action): wipes the screen and history, then has the shell draw its prompt again.
    pub fn clear_terminal(&mut self) {
        let id = self.focused_terminal().or_else(|| self.shown_terminal());
        if let Some(s) = id.and_then(|id| self.terminals.session(id)) {
            s.clear();
        }
    }

    /// Types `text` into the project's active terminal without running it.
    pub fn type_in_terminal(&mut self, text: &str, project: ProjectId) {
        self.restore_terminal_tabs(project);
        let id = match self.active_terminal(project) {
            Some(id) => id,
            None => match self.open_terminal(project, None) {
                Some(id) => id,
                None => return,
            },
        };
        self.terminals.visible = true;
        if let Some(s) = self.terminals.session_mut(id) {
            if s.is_started {
                s.write_input(text.as_bytes().to_vec());
            } else {
                s.pending_input.push_str(text);
            }
        }
        self.focus_terminal_session(id);
    }

    /// Settings › Git & Tools › Terminal shell (#92): the command new terminals run; None or nothing typed for the usual
    /// shell. Terminals already open keep the shell they have.
    pub fn set_terminal_shell(&mut self, command: Option<String>) {
        let line = command.map(|c| c.trim().to_string()).unwrap_or_default();
        self.settings.terminal_shell = (!line.is_empty()).then_some(line);
        crate::terminal::set_chosen_shell(self.settings.terminal_shell.as_deref());
        self.settings.save();
    }

    /// A shell command of the user's own (#92), typed in a dialog.
    pub fn edit_terminal_shell(&mut self) {
        let text = self.settings.terminal_shell.clone().unwrap_or_default();
        let (example, message) = if cfg!(windows) {
            (
                r#""D:\Git\bin\bash.exe" --login -i"#,
                l(
                    "The command new terminals run, such as \"D:\\Git\\bin\\bash.exe\" --login -i: a program, with the arguments it \
                     is given as written. Terminals of repositories in WSL or on another computer use the shell there.",
                    "新开的终端运行的命令，例如 \"D:\\Git\\bin\\bash.exe\" --login -i：程序和原样传给它的参数。\
                     WSL 里和其他电脑上的仓库，终端仍用那边的 shell。",
                ),
            )
        } else {
            (
                "/usr/bin/fish",
                l(
                    "The command new terminals run, such as /usr/bin/fish: a program alone starts as a login shell, else with the \
                     arguments as written. Terminals of repositories on another computer use the shell there.",
                    "新开的终端运行的命令，例如 /usr/bin/fish：只写程序时按登录 shell 启动，否则原样带上写的参数。\
                     其他电脑上的仓库，终端仍用那边的 shell。",
                ),
            )
        };
        let request = DialogRequest::new(DialogStyle::Info, Icon::WindowConsole, l("Terminal shell", "终端 shell"), l("Save", "保存"))
            .message(message)
            .with_input(example, &text, |text| {
                crate::core::external_editor::split(text).is_none().then(|| l("A quote is not closed", "有引号没有闭合"))
            })
            .answer(|app, answer| app.set_terminal_shell(Some(answer.text)));
        self.ask(request);
    }

    /// A path, quoted for the shell, typed into the terminal.
    pub fn insert_path_in_terminal(&mut self, path: &str, project: ProjectId) {
        let quoted = match self.active_terminal(project).and_then(|id| self.terminals.session(id)) {
            Some(s) => s.shell.quote(&s.shell_path(path)),
            None => {
                let shell = crate::terminal::Shell::default_shell();
                shell.quote(&shell.native_path(path))
            }
        };
        self.type_in_terminal(&format!("{quoted} "), project);
    }

    /// Ctrl+Alt+T: types the file on screen, with the selected lines if any, into the terminal, ready for an agent.
    pub fn insert_reference_in_terminal(&mut self) {
        let Some(project) = self.selected else { return };
        let Some(request) = self.viewer.request.as_ref() else { return };
        if self.project(project).is_none_or(|p| p.url != request.root) {
            return;
        }
        let mut text = match self.active_terminal(project).and_then(|id| self.terminals.session(id)) {
            Some(s) => s.shell.quote(&request.path),
            None => crate::terminal::Shell::default_shell().quote(&request.path),
        };
        if let Some((first, last)) = self.viewer.canvas.selected_line_range() {
            text += &if last > first { format!(":{first}-{last}") } else { format!(":{first}") };
        }
        self.type_in_terminal(&format!("{text} "), project);
    }

    fn remove_terminal(&mut self, id: SessionId) {
        if let Some(s) = self.terminals.session_mut(id) {
            s.terminate();
        }
        self.terminal_ended(id);
    }

    /// The shell exited, or the terminal was closed: the tab goes and the keyboard moves on. Maximized, to the tab below
    /// it in the list (above, for the last); otherwise to the project's next tab. With none the panel stays, empty for
    /// this project, while other projects' tabs are in its list (#75), and goes with the last tab.
    fn terminal_ended(&mut self, id: SessionId) {
        let Some(index) = self.terminals.sessions.iter().position(|s| s.id == id) else { return };
        let before = self.terminal_tabs();
        let was_shown = self.shown_terminal() == Some(id);
        let was_focused = self.focused_terminal() == Some(id);
        let project = self.terminals.sessions[index].project;
        self.terminals.sessions.remove(index);
        if let Some(project) = project {
            if self.terminals.last_active.get(&project) == Some(&id) {
                self.terminals.last_active.remove(&project);
            }
        }
        if self.terminals.selected == Some(id) {
            self.terminals.selected = None;
        }
        if self.terminals.maximized {
            if self.terminals.sessions.is_empty() {
                self.terminals.maximized = false;
                self.terminals.motion = None;
                self.terminals.visible = false;
                self.ensure_something_shows();
                if was_focused {
                    self.focus_after_hiding();
                }
                return;
            }
            if !was_shown {
                return;
            }
            let after = self.terminal_tabs();
            let place = before.iter().position(|t| *t == id).unwrap_or(0);
            let next = after[place.min(after.len() - 1)];
            self.terminals.selected = Some(next);
            if was_focused {
                self.focus_terminal_session(next);
            }
            return;
        }
        if !was_shown {
            return;
        }
        if let Some(next) = self.selected.and_then(|p| self.active_terminal(p)) {
            self.terminals.selected = Some(next);
            if was_focused {
                self.focus_terminal_session(next);
            }
        } else if !self.terminal_tabs().is_empty() {
            // Only the tab closed goes: the list keeps the others, and the panel offers a new tab here.
            if was_focused {
                self.focus_after_hiding();
            }
        } else {
            self.terminals.visible = false;
            // The terminals may have been all that showed (#43): then the viewer comes back.
            self.ensure_something_shows();
            if was_focused {
                self.focus_after_hiding();
            }
        }
    }

    /// A project is going: its terminals end with it.
    pub fn remove_terminals_for(&mut self, project: ProjectId) {
        if let Some(key) = self.terminal_key(project) {
            self.terminals.pending_tabs.retain(|t| t.project != key);
        }
        for s in self.terminals.sessions.iter_mut().filter(|s| s.project == Some(project)) {
            s.terminate();
        }
        self.terminals.sessions.retain(|s| s.project != Some(project));
        self.terminals.last_active.remove(&project);
        if self.terminals.selected.is_some_and(|id| self.terminals.session(id).is_none()) {
            self.terminals.selected = None;
        }
        if self.terminals.maximized && self.terminals.sessions.is_empty() {
            self.terminals.maximized = false;
            self.terminals.visible = false;
        }
    }

    /// A font family picked in Settings for terminals; None puts back the default face.
    pub fn choose_terminal_font(&mut self, family: Option<String>) {
        if family != self.settings.terminal_font {
            self.settings.terminal_font = family;
            self.settings.save();
        }
    }

    /// The cursor's shape in terminals (#121), those open included.
    pub fn set_terminal_cursor(&mut self, cursor: super::settings::TerminalCursor) {
        if cursor != self.settings.terminal_cursor {
            self.settings.terminal_cursor = cursor;
            self.settings.save();
            for s in &self.terminals.sessions {
                s.set_cursor_shape(cursor.shape());
            }
        }
    }

    pub fn change_terminal_font_size(&mut self, delta: f32) {
        let (lo, hi) = super::settings::TERMINAL_FONT_RANGE;
        let size = (self.settings.terminal_font_size + delta).clamp(lo, hi);
        if size != self.settings.terminal_font_size {
            self.settings.terminal_font_size = size;
            self.settings.save();
        }
    }

    /// News from the shells: output to show, titles, bells, clipboard requests, exits.
    pub fn drain_terminal_events(&mut self) {
        let focused = self.focused_terminal();
        while let Ok((id, event)) = self.terminals.rx.try_recv() {
            match event {
                TermEvent::Title(title) => {
                    if let Some(s) = self.terminals.session_mut(id) {
                        s.title = title;
                    }
                }
                TermEvent::ResetTitle => {
                    if let Some(s) = self.terminals.session_mut(id) {
                        s.title.clear();
                    }
                }
                TermEvent::Bell => {
                    let looked_at = focused == Some(id) && self.window_active;
                    if !looked_at {
                        if let Some(s) = self.terminals.session_mut(id) {
                            s.needs_attention = true;
                        }
                        // A bell is how a coding agent says "your turn": nudge the taskbar when DiffCode is behind.
                        if !self.window_active {
                            self.requests.push(PlatformRequest::Attention);
                        }
                    }
                }
                // A program put text on the clipboard (OSC 52): how an agent's "copy" works.
                TermEvent::ClipboardStore(_, text) => self.requests.push(PlatformRequest::Copy(text)),
                TermEvent::PtyWrite(text) => {
                    if let Some(s) = self.terminals.session(id) {
                        s.write(text.into_bytes());
                    }
                }
                TermEvent::ColorRequest(index, format) => {
                    let palette = crate::terminal::Palette::of(self.themes.spec().side(self.is_dark()));
                    if let Some(s) = self.terminals.session(id) {
                        s.write(format(palette.rgb(index)).into_bytes());
                    }
                }
                TermEvent::TextAreaSizeRequest(format) => {
                    if let Some(s) = self.terminals.session(id) {
                        let (columns, lines) = s.grid;
                        let size = alacritty_terminal::event::WindowSize { num_lines: lines as u16, num_cols: columns as u16, cell_width: 8, cell_height: 16 };
                        s.write(format(size).into_bytes());
                    }
                }
                TermEvent::ChildExit(status) => {
                    let close = self.terminals.session_mut(id).is_some_and(|s| s.exited(status.success()));
                    if close {
                        self.terminal_ended(id);
                    }
                }
                TermEvent::Exit => {
                    let close = self.terminals.session_mut(id).is_some_and(|s| s.exited(true));
                    if close {
                        self.terminal_ended(id);
                    }
                }
                // Sent after output: what the program prints tells whether it is at work.
                TermEvent::Wakeup => {
                    if let Some(s) = self.terminals.session(id) {
                        s.printed();
                    }
                }
                TermEvent::ClipboardLoad(..) | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => {}
            }
        }
        // Focus in and out, for programs that asked to know.
        if focused != self.terminals.had_focus {
            for (id, report) in [(self.terminals.had_focus, b"\x1b[O"), (focused, b"\x1b[I")] {
                if let Some(s) = id.and_then(|id| self.terminals.session(id)) {
                    if s.mode().contains(crate::terminal::TermMode::FOCUS_IN_OUT) {
                        s.write(report.to_vec());
                    }
                }
            }
            if let Some(s) = focused.and_then(|id| self.terminals.session_mut(id)) {
                s.needs_attention = false;
                let id = s.id;
                // The tab typed in is the one picked.
                self.picked_terminal(id);
            }
            self.terminals.had_focus = focused;
        }
    }

    /// Which program each tab is running, checked only while the panel, which lists them all, is on screen.
    pub fn poll_terminals(&mut self, platform: &mut dyn Platform) {
        if !self.terminals.visible || self.terminals.sessions.is_empty() {
            self.terminals.next_poll = None;
            return;
        }
        let now = Instant::now();
        if self.terminals.next_poll.is_some_and(|t| t > now) {
            return;
        }
        self.terminals.next_poll = Some(now + POLL);
        for s in self.terminals.sessions.iter_mut().filter(|s| !s.has_ended) {
            check_foreground(s, platform);
        }
    }

    /// A tab's ✕: closes it, asking first when a program is running in it, looked up now rather than at the last poll
    /// (one started a moment ago counts).
    pub fn close_terminal_checked(&mut self, id: SessionId, platform: &mut dyn Platform) {
        if let Some(s) = self.terminals.session_mut(id).filter(|s| !s.has_ended) {
            check_foreground(s, platform);
        }
        self.close_terminal_session(id);
    }

    /// When the next check of the running programs is due.
    pub fn terminal_deadline(&self) -> Option<Instant> {
        self.terminals.next_poll
    }

    /// The quit question for terminals still running programs. None when there are none.
    pub fn busy_terminals_question(&self, restarting: bool) -> Option<DialogRequest> {
        let busy = self.terminals.busy();
        if busy.is_empty() {
            return None;
        }
        let items: Vec<DialogItem> = busy
            .iter()
            .map(|s| DialogItem {
                title: s.process_name.clone(),
                detail: s.project.and_then(|p| self.project(p)).map(|p| p.name.clone()).unwrap_or_else(|| s.directory.display().to_string()),
                icon: Some(Icon::WindowConsole),
                ..Default::default()
            })
            .collect();
        let n = busy.len();
        let title = match (restarting, n == 1) {
            (false, true) => l("Quit DiffCode? A terminal is still running a program.", "退出 DiffCode？还有一个终端正在运行程序。"),
            (false, false) => crate::core::lf!("Quit DiffCode? {n} terminals are still running programs.", "退出 DiffCode？还有 {n} 个终端正在运行程序。"),
            (true, true) => l("Restart DiffCode? A terminal is still running a program.", "重启 DiffCode？还有一个终端正在运行程序。"),
            (true, false) => crate::core::lf!("Restart DiffCode? {n} terminals are still running programs.", "重启 DiffCode？还有 {n} 个终端正在运行程序。"),
        };
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, if restarting { l("Restart", "重启") } else { l("Quit", "退出") })
            .message(if restarting { l("Restarting terminates them.", "重启会终止它们。") } else { l("Quitting terminates them.", "退出会终止它们。") });
        request.items = items;
        Some(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Key, Modifiers};

    #[test]
    fn tab_keys_pick_by_place_and_step() {
        let ctrl_shift = Modifiers { ctrl: true, shift: true, alt: false };
        let ctrl_alt = Modifiers { ctrl: true, shift: false, alt: true };
        assert_eq!(tab_key(Key::Char('1'), Modifiers::ALT), Some(TabKey::Number(1)));
        assert_eq!(tab_key(Key::Char('9'), Modifiers::ALT), Some(TabKey::Number(9)));
        assert_eq!(tab_key(Key::Char('0'), Modifiers::ALT), None);
        // Ctrl+Alt is AltGr on many layouts: those digits type characters.
        assert_eq!(tab_key(Key::Char('2'), ctrl_alt), None);
        assert_eq!(tab_key(Key::Char('2'), Modifiers::NONE), None);
        assert_eq!(tab_key(Key::Tab, Modifiers::CTRL), Some(TabKey::Step(1)));
        assert_eq!(tab_key(Key::Tab, ctrl_shift), Some(TabKey::Step(-1)));
        assert_eq!(tab_key(Key::Tab, Modifiers::NONE), None);
        let page = tab_key(Key::PageDown, Modifiers::CTRL);
        assert_eq!(page, if cfg!(target_os = "linux") { Some(TabKey::Step(1)) } else { None });
    }

    #[test]
    fn tabs_from_last_time_open_with_their_project_and_the_others_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (shop, blog) = (dir.path().join("shop"), dir.path().join("blog"));
        std::fs::create_dir_all(shop.join("app")).unwrap();
        std::fs::create_dir_all(&blog).unwrap();
        let mut app = App::new(crate::app::settings::Settings::load(&dir.path().join("settings.ini")));
        app.projects = vec![crate::app::project::Project::new(1, shop.clone()), crate::app::project::Project::new(2, blog.clone())];
        app.next_project_id = 3;
        app.selected = Some(1);
        let tab = |project: &std::path::Path, directory: PathBuf, active: bool| SavedTerminalTab {
            project: project.display().to_string(),
            directory,
            active,
        };
        let gone = dir.path().join("gone");
        app.terminals.pending_tabs = vec![
            tab(&shop, shop.join("app"), false),
            tab(&shop, shop.clone(), true),
            tab(&blog, gone, true),
            tab(std::path::Path::new(""), dir.path().to_path_buf(), false),
        ];

        assert!(app.restore_terminal_tabs(1));
        let dirs: Vec<(Option<ProjectId>, PathBuf)> = app.terminals.sessions.iter().map(|s| (s.project, s.directory.clone())).collect();
        assert_eq!(dirs, vec![(Some(1), shop.join("app")), (Some(1), shop.clone()), (None, dir.path().to_path_buf())]);
        // The one used last there shows, and the keyboard is left alone.
        let second = app.terminals.sessions[1].id;
        assert_eq!(app.shown_terminal(), Some(second));
        assert!(!app.terminal_has_focus());
        // The other project's tab waits for its terminal to show, and is still remembered meanwhile.
        assert_eq!(app.terminals.pending_tabs.len(), 1);
        assert!(!app.restore_terminal_tabs(1));
        let saved = app.terminal_tabs_to_save();
        assert_eq!(saved.iter().map(|t| t.active).collect::<Vec<_>>(), vec![false, true, false, true]);
        assert_eq!(saved[3].project, blog.display().to_string());

        // A new tab in it brings the old ones first; a folder that is gone opens the project's own.
        app.open_terminal_with(2, None, false);
        let blog_dirs: Vec<PathBuf> = app.terminals.for_project(2).map(|s| s.directory.clone()).collect();
        assert_eq!(blog_dirs, vec![blog.clone(), blog]);
        assert!(app.terminals.pending_tabs.is_empty());
    }

    /// Open Terminal Here in the menu of a project's row, or of a folder group's (#121).
    #[test]
    fn a_terminal_opens_in_the_projects_folder_or_the_groups_and_comes_on_screen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["shop", "tools/cli", "tools/linter"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let mut app = App::new(crate::app::settings::Settings::load(&root.join("settings.ini")));
        app.projects = ["shop", "tools/cli", "tools/linter"].iter().enumerate().map(|(i, n)| crate::app::project::Project::new(i as u64 + 1, root.join(n))).collect();
        app.next_project_id = 4;
        app.settings.groups = vec![root.join("tools")];
        app.select(1);

        // Another project's row: the project comes on screen, with its terminal.
        app.open_terminal_in_project(3);
        assert_eq!(app.selected, Some(3));
        assert_eq!(app.terminals.sessions[0].directory, root.join("tools/linter"));
        assert_eq!(app.shown_terminal(), Some(app.terminals.sessions[0].id));

        // The group's row: in its folder, as a tab of the repository on screen.
        app.open_terminal_in_group(root.join("tools"));
        assert_eq!((app.selected, app.terminals.sessions[1].project), (Some(3), Some(3)));
        assert_eq!(app.terminals.sessions[1].directory, root.join("tools"));
        assert_eq!(app.shown_terminal(), Some(app.terminals.sessions[1].id));

        // From a project elsewhere, the group comes on screen first.
        app.select(1);
        app.open_terminal_in_group(root.join("tools"));
        assert_eq!(app.group_in_view(), Some(root.join("tools")));
        assert_eq!(app.terminals.sessions[2].project, app.selected);
        assert_eq!(app.terminals.sessions[2].directory, root.join("tools"));
    }
}
