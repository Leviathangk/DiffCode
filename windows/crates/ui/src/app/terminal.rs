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
use crate::geom::{Rect, Size};
use crate::icons::Icon;
use crate::pane_tree::{can_split, PaneAxis, PaneDirection, PaneTree};
use crate::platform::{Platform, Waker};
use crate::terminal::{News, Session, SessionId, TermEvent};
use crate::ui::Id;

/// The running program's name is checked this often while a terminal is on screen.
const POLL: Duration = Duration::from_millis(1500);
/// How long the panel takes to fill the window, and to go back.
pub const MAXIMIZE_SECS: f32 = 0.26;

/// A tab's id, never one a terminal has.
pub type TabId = SessionId;

/// A terminal tab: one terminal, or several panes sharing its room (#121).
pub struct TerminalTab {
    pub id: TabId,
    /// The project the tab belongs to; None for a tab opened in the home folder.
    pub project: Option<ProjectId>,
    pub panes: PaneTree<SessionId>,
    /// The pane used last: what the tab goes by in the list, and where commands go while the keyboard is elsewhere.
    pub active: SessionId,
}

pub struct Terminals {
    /// Every terminal there is: each the only pane of its tab, or one of several (#121).
    pub sessions: Vec<Session>,
    /// The tabs, in the order they were opened.
    pub tabs: Vec<TerminalTab>,
    pub visible: bool,
    /// Where each terminal on screen was drawn last frame, for files dropped on it.
    pub pane_rects: Vec<(SessionId, Rect)>,
    /// How big the room was that the panes of the tab on screen shared.
    pub pane_area: Size,
    /// A divider between panes is being dragged.
    pub dragging_divider: bool,
    /// The tab picked last, in the list or by typing in it.
    pub selected: Option<TabId>,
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
    last_active: HashMap<ProjectId, TabId>,
    /// Tabs open when DiffCode last quit (#88), each opened again the first time its project's terminal shows, so
    /// projects not looked at start no shell.
    pub pending_tabs: Vec<SavedTerminalTab>,
    /// Scripts asked for (#153), started with the next frame: that can ask what goes on in the tab of the last run.
    pub scripts_to_run: Vec<super::project_scripts::ScriptRun>,
    /// What `DiffCode terminal` asked for (#226).
    pub asked: super::terminal_request::AskedTerminals,
    next_id: SessionId,
    tx: mpsc::Sender<(SessionId, News)>,
    rx: mpsc::Receiver<(SessionId, News)>,
    waker: Option<Waker>,
    next_poll: Option<Instant>,
    /// When the window last lost the keyboard, for the notifications (#134).
    pub(super) left_front: Option<Instant>,
    /// The terminal that had the keyboard last frame, for focus reports.
    had_focus: Option<SessionId>,
}

impl Default for Terminals {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Terminals {
            sessions: Vec::new(),
            tabs: Vec::new(),
            visible: false,
            pane_rects: Vec::new(),
            pane_area: Size::new(900.0, 600.0),
            dragging_divider: false,
            selected: None,
            home_tab_project: None,
            maximized: false,
            motion: None,
            tab_scroll: Default::default(),
            last_active: HashMap::new(),
            pending_tabs: Vec::new(),
            scripts_to_run: Vec::new(),
            asked: Default::default(),
            next_id: 1,
            tx,
            rx,
            waker: None,
            next_poll: None,
            left_front: None,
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

    pub fn tab(&self, id: TabId) -> Option<&TerminalTab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    /// The tab a terminal is in.
    pub fn tab_of(&self, session: SessionId) -> Option<&TerminalTab> {
        self.tabs.iter().find(|t| t.panes.contains(&session))
    }

    fn tab_of_mut(&mut self, session: SessionId) -> Option<&mut TerminalTab> {
        self.tabs.iter_mut().find(|t| t.panes.contains(&session))
    }

    /// Whether a terminal shares its tab with others.
    pub fn has_siblings(&self, session: SessionId) -> bool {
        self.tab_of(session).is_some_and(|t| t.panes.is_split())
    }

    /// A tab's terminals, from the left and the top.
    pub fn panes_of(&self, tab: TabId) -> Vec<&Session> {
        self.tab(tab).map(|t| t.panes.panes()).unwrap_or_default().into_iter().filter_map(|id| self.session(id)).collect()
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

    #[cfg(test)]
    pub(super) fn read_now(&mut self) {
        self.next_poll = None;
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
            s.is_busy = !s.is_shell_after(&name);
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
    pub fn terminal_tabs(&self) -> Vec<TabId> {
        let order: HashMap<ProjectId, usize> = self.projects_as_listed().into_iter().enumerate().map(|(i, p)| (p, i)).collect();
        let mut tabs: Vec<(usize, usize, TabId)> = self
            .terminals
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| (t.project.and_then(|p| order.get(&p).copied()).unwrap_or(usize::MAX), i, t.id))
            .collect();
        tabs.sort();
        tabs.into_iter().map(|t| t.2).collect()
    }

    /// The tabs the panel lists, and the keys go by: of the project on screen, with those of no project; of every project
    /// where the list is the way to the others, maximized or with the sidebar hidden (#212).
    pub fn listed_terminal_tabs(&self) -> Vec<TabId> {
        let mut tabs = self.terminal_tabs();
        if !self.lists_every_terminal() {
            tabs.retain(|id| self.terminals.tab(*id).is_some_and(|t| t.project.is_none() || t.project == self.selected));
        }
        tabs
    }

    fn lists_every_terminal(&self) -> bool {
        self.terminals.maximized || !self.sidebar_visible
    }

    /// The tab the panel shows. Maximized, the one picked last, whatever it belongs to. Otherwise the one picked last
    /// while it belongs to the current project (a tab of no project: while the project it was picked in is current),
    /// else the current project's own.
    pub fn shown_tab(&self) -> Option<TabId> {
        let picked = self.terminals.selected.and_then(|id| self.terminals.tab(id));
        if self.terminals.maximized {
            return picked.map(|t| t.id).or_else(|| self.terminal_tabs().first().copied());
        }
        if let Some(t) = picked {
            if t.project.or(self.terminals.home_tab_project).is_some_and(|p| Some(p) == self.selected) {
                return Some(t.id);
            }
        }
        self.selected.and_then(|p| self.active_terminal_tab(p))
    }

    /// The terminal of the tab that shows; of several panes, the one used last.
    pub fn shown_terminal(&self) -> Option<SessionId> {
        self.shown_tab().and_then(|id| self.terminals.tab(id)).map(|t| t.active)
    }

    /// Whether the panel lists its tabs (#76): with a second terminal in the project on screen. A home folder's tab
    /// doesn't bring the list: people seldom work there. One in another folder of no project does (#226), as the list is
    /// the only way to it. Maximized or with the sidebar hidden it always shows: there it is the way to the other tabs.
    pub fn terminal_list_shown(&self) -> bool {
        if self.lists_every_terminal() {
            return true;
        }
        let own = self.terminals.tabs.iter().filter(|t| t.project.is_some() && t.project == self.selected).count();
        let elsewhere: Vec<TabId> = self.terminals.tabs.iter().filter(|t| self.is_in_folder_of_no_project(t)).map(|t| t.id).collect();
        own + elsewhere.len() > 1 || (!elsewhere.is_empty() && self.shown_tab() != Some(elsewhere[0]))
    }

    /// A tab of no project that is no home folder's: opened by `DiffCode terminal`, now or before the last quit.
    fn is_in_folder_of_no_project(&self, tab: &TerminalTab) -> bool {
        let home = crate::core::util::home_dir();
        tab.project.is_none() && tab.panes.panes().iter().filter_map(|id| self.terminals.session(*id)).any(|s| s.is_given || s.directory != home)
    }

    /// The terminal commands act on in a project: the focused one, else the one last used there.
    pub fn active_terminal(&self, project: ProjectId) -> Option<SessionId> {
        if let Some(id) = self.focused_terminal().filter(|id| self.terminals.session(*id).is_some_and(|s| s.project == Some(project))) {
            return Some(id);
        }
        self.active_terminal_tab(project).and_then(|id| self.terminals.tab(id)).map(|t| t.active)
    }

    /// The project's tab that has the keyboard, else the one last used there.
    fn active_terminal_tab(&self, project: ProjectId) -> Option<TabId> {
        let own = |id: TabId| self.terminals.tab(id).filter(|t| t.project == Some(project)).map(|t| t.id);
        let focused = self.focused_terminal().and_then(|id| self.terminals.tab_of(id)).and_then(|t| own(t.id));
        focused
            .or_else(|| self.terminals.last_active.get(&project).and_then(|id| own(*id)))
            .or_else(|| self.terminals.tabs.iter().rfind(|t| t.project == Some(project)).map(|t| t.id))
    }

    /// Remembers the terminal's tab as the one picked, and as its project's last used, and the terminal as the pane last
    /// used in it.
    pub(super) fn picked_terminal(&mut self, id: SessionId) {
        let Some(tab) = self.terminals.tab_of_mut(id) else { return };
        tab.active = id;
        let (tab, project) = (tab.id, tab.project);
        self.terminals.selected = Some(tab);
        match project {
            Some(project) => {
                self.terminals.last_active.insert(project, tab);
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
            let id = self.reopen_terminal_tab(&tab, Some(project), &url);
            last = Some(id);
            if tab.active {
                active = Some(id);
            }
        }
        for tab in home {
            self.reopen_terminal_tab(&tab, None, &crate::core::util::home_dir());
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

    /// One tab from last time, with its panes as they were (#121); a pane whose folder is gone opens in `fallback`.
    fn reopen_terminal_tab(&mut self, saved: &SavedTerminalTab, project: Option<ProjectId>, fallback: &std::path::Path) -> TabId {
        let folders = saved.panes.clone().unwrap_or_else(|| PaneTree::Pane(saved.directory.display().to_string()));
        let panes = folders.map(&mut |folder| {
            let folder = PathBuf::from(folder);
            self.make_session(project, if folder.is_dir() { folder } else { fallback.to_path_buf() })
        });
        let ids = panes.panes();
        let active = ids.get(saved.active_pane).copied().unwrap_or(ids[0]);
        self.add_tab(project, panes, active)
    }

    /// The tabs to open again next time (#88): every one open, in the list's order, with its panes, and those not opened
    /// again yet.
    pub fn terminal_tabs_to_save(&self) -> Vec<SavedTerminalTab> {
        let mut tabs: Vec<SavedTerminalTab> = self
            .terminal_tabs()
            .into_iter()
            .filter_map(|id| {
                let tab = self.terminals.tab(id)?;
                let (project, active) = match tab.project {
                    Some(p) => (self.terminal_key(p)?, self.terminals.last_active.get(&p) == Some(&id)),
                    None => (String::new(), self.terminals.selected == Some(id)),
                };
                let directory = self.terminals.session(tab.active)?.directory.clone();
                let (mut panes, mut active_pane) = (None, 0);
                if tab.panes.is_split() {
                    let folder = |s: &Session| s.directory.display().to_string();
                    panes = Some(tab.panes.map(&mut |p| self.terminals.session(*p).map(folder).unwrap_or_default()));
                    active_pane = tab.panes.panes().iter().position(|p| *p == tab.active).unwrap_or(0);
                }
                Some(SavedTerminalTab { project, directory, active, panes, active_pane })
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

    /// A new tab that changes nothing on screen (#226): not the tab that shows, nor the panel, nor what has the keyboard.
    pub(super) fn add_terminal_out_of_sight(&mut self, project: Option<ProjectId>, directory: PathBuf) -> SessionId {
        let before = (self.terminals.visible, self.terminals.selected, self.terminals.home_tab_project);
        // The project's tabs from last time come first (#88): the one used last there stays that.
        if let Some(project) = project {
            self.restore_terminal_tabs(project);
        }
        let last_used = self.terminals.last_active.clone();
        let id = self.add_terminal(project, directory, false);
        (self.terminals.visible, self.terminals.selected, self.terminals.home_tab_project) = before;
        self.terminals.last_active = last_used;
        id
    }

    /// The columns and lines of a terminal that was laid out, one of the project's if there is one, so that what another
    /// prints out of sight has its lines where they will be.
    pub(super) fn usual_terminal_size(&self, project: Option<ProjectId>) -> (usize, usize) {
        let laid_out = || self.terminals.sessions.iter().rev().filter(|s| s.is_started);
        laid_out().find(|s| s.project == project).or_else(|| laid_out().next()).map_or((80, 24), |s| s.grid)
    }

    pub(super) fn add_terminal(&mut self, project: Option<ProjectId>, directory: PathBuf, take_focus: bool) -> SessionId {
        // The project's tabs from last time come first, as they were (#88).
        if let Some(project) = project {
            self.restore_terminal_tabs(project);
        }
        let id = self.make_session(project, directory);
        self.add_tab(project, PaneTree::Pane(id), id);
        if take_focus {
            self.focus_terminal_session(id);
        }
        id
    }

    /// A terminal, not yet in a tab.
    fn make_session(&mut self, project: Option<ProjectId>, directory: PathBuf) -> SessionId {
        let id = self.terminals.next_id;
        self.terminals.next_id += 1;
        let session = Session::new(id, project, directory, self.terminals.tx.clone(), self.terminals.waker.clone());
        session.set_cursor_shape(self.settings.terminal_cursor.shape());
        self.terminals.sessions.push(session);
        id
    }

    /// A new tab of these terminals, the one picked from now on.
    fn add_tab(&mut self, project: Option<ProjectId>, panes: PaneTree<SessionId>, active: SessionId) -> TabId {
        let id = self.terminals.next_id;
        self.terminals.next_id += 1;
        self.terminals.tabs.push(TerminalTab { id, project, panes, active });
        self.terminals.visible = true;
        self.picked_terminal(active);
        id
    }

    // MARK: Panes (#121)

    /// Alt+Shift+= and Alt+Shift+-, or the right-click menu: divides the terminal that has the keyboard (else the one
    /// used last) in two halves, side by side or one above the other. The new one starts in the same folder and takes
    /// the keyboard.
    pub fn split_terminal(&mut self, axis: PaneAxis) -> Option<SessionId> {
        let id = self.focused_terminal().or_else(|| self.shown_terminal())?;
        if self.terminals.motion.is_some() {
            return None;
        }
        if self.terminals.pane_rects.iter().any(|(p, rect)| *p == id && !can_split(rect.size(), axis)) {
            self.show_toast(l("There is no room for another pane here", "这里放不下更多分屏了"));
            return None;
        }
        let (project, directory) = self.terminals.session(id).map(|s| (s.project, s.directory.clone()))?;
        let new = self.make_session(project, directory);
        self.terminals.tab_of_mut(id)?.panes.split(&id, axis, new);
        self.terminals.visible = true;
        self.focus_terminal_session(new);
        Some(new)
    }

    /// Whether the tab that has the keyboard has panes to move between.
    pub fn can_move_between_panes(&self) -> bool {
        self.focused_terminal().is_some_and(|id| self.terminals.has_siblings(id))
    }

    /// The keyboard goes to the pane on that side of the one that has it, if there is one.
    pub fn move_terminal_focus(&mut self, direction: PaneDirection) {
        let Some(id) = self.focused_terminal().or_else(|| self.shown_terminal()) else { return };
        let area = Rect::new(0.0, 0.0, self.terminals.pane_area.w, self.terminals.pane_area.h);
        let next = self.terminals.tab_of(id).and_then(|t| t.panes.layout(area).neighbor(&id, direction));
        if let Some(next) = next {
            self.focus_terminal_session(next);
        }
    }

    /// A divider between two panes was dragged.
    pub fn set_terminal_divider(&mut self, tab: TabId, path: &[bool], ratio: f32) {
        if let Some(tab) = self.terminals.tabs.iter_mut().find(|t| t.id == tab) {
            tab.panes.set_ratio(path, ratio);
        }
    }

    /// The keyboard goes to the tab's next pane, or the one before, around the ends.
    pub fn step_terminal_pane(&mut self, delta: i32) {
        let Some(id) = self.focused_terminal().or_else(|| self.shown_terminal()) else { return };
        if let Some(next) = self.terminals.tab_of(id).and_then(|t| t.panes.pane_after(&id, delta)) {
            self.focus_terminal_session(next);
        }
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

    /// The terminal of the project where `script` may run again (#153): one of the tab last used there first, else the
    /// newest. What goes on in each is looked up now rather than at the last poll.
    pub(super) fn terminal_free_for(&mut self, script: &str, project: ProjectId, platform: &mut dyn Platform) -> Option<SessionId> {
        let mut free = Vec::new();
        for s in self.terminals.sessions.iter_mut().filter(|s| s.project == Some(project) && s.script.as_deref() == Some(script)) {
            if !s.has_ended {
                check_foreground(s, platform);
            }
            if s.can_run_again() {
                free.push(s.id);
            }
        }
        let shown = self.active_terminal(project).and_then(|id| self.terminals.tab_of(id)).map(|t| t.id);
        let in_shown = |id: &SessionId| self.terminals.tab_of(*id).map(|t| t.id) == shown;
        free.iter().rev().find(|id| in_shown(id)).or(free.last()).copied()
    }

    /// A new terminal in the place of `old`, which ends: in its pane of its tab, with the keyboard.
    pub(super) fn replace_terminal(&mut self, old: SessionId, directory: PathBuf) -> Option<SessionId> {
        let project = self.terminals.tab_of(old)?.project;
        let new = self.make_session(project, directory);
        let tab = self.terminals.tab_of_mut(old)?;
        tab.panes = tab.panes.map(&mut |id| if *id == old { new } else { *id });
        tab.active = new;
        if let Some(s) = self.terminals.session_mut(old) {
            s.terminate();
        }
        self.terminals.sessions.retain(|s| s.id != old);
        self.terminals.visible = true;
        self.focus_terminal_session(new);
        Some(new)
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
    pub fn select_terminal(&mut self, id: TabId) {
        let Some((project, active)) = self.terminals.tab(id).map(|t| (t.project, t.active)) else { return };
        if !self.terminals.maximized {
            match project {
                Some(p) if Some(p) != self.selected && self.project(p).is_some() => self.select(p),
                None => self.terminals.home_tab_project = self.selected,
                _ => {}
            }
        }
        self.focus_terminal_session(active);
    }

    /// Alt+1 to Alt+9 in a terminal: the tab at that place in the list.
    pub fn select_terminal_number(&mut self, number: usize) {
        if let Some(id) = number.checked_sub(1).and_then(|i| self.listed_terminal_tabs().get(i).copied()) {
            self.select_terminal(id);
        }
    }

    /// With a terminal focused, Ctrl+Tab (and Alt+Left/Right) walks the tabs. Returns whether one had the keyboard.
    pub fn cycle_terminal(&mut self, delta: i32) -> bool {
        let Some(focused) = self.focused_terminal() else { return false };
        let tabs = self.listed_terminal_tabs();
        let current = self.terminals.tab_of(focused).map(|t| t.id);
        if let Some(index) = tabs.iter().position(|id| Some(*id) == current) {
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
        if let Some(id) = self.shown_tab() {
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

    /// Back at once, for something else in the window to show.
    pub fn leave_maximized_terminal(&mut self) {
        self.restore_terminals(false);
    }

    fn restore_terminals(&mut self, animated: bool) {
        if !self.terminals.maximized {
            return;
        }
        let picked = self.terminals.selected.and_then(|id| self.terminals.tab(id)).map(|t| (t.active, t.project));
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

    /// Closes a terminal, and its tab if it was the only one there, asking first when that would end a running program.
    pub fn close_terminal_session(&mut self, id: SessionId) {
        self.close_terminals(&[id], move |app| app.remove_terminal(id));
    }

    /// Closes a tab with every pane in it, asking first when programs are running there.
    pub fn close_terminal_tab(&mut self, id: TabId) {
        let panes = self.terminals.tab(id).map(|t| t.panes.panes()).unwrap_or_default();
        self.close_terminals(&panes, move |app| {
            for pane in app.terminals.tab(id).map(|t| t.panes.panes()).unwrap_or_default() {
                if let Some(s) = app.terminals.session_mut(pane) {
                    s.terminate();
                }
            }
            app.drop_terminal_tab(id);
        });
    }

    fn close_terminals(&mut self, closing: &[SessionId], remove: impl FnOnce(&mut App) + 'static) {
        let busy: Vec<DialogItem> = closing
            .iter()
            .filter_map(|id| self.terminals.session(*id))
            .filter(|s| s.is_busy && !s.has_ended)
            .map(|s| DialogItem {
                title: s.process_name.clone(),
                detail: s.directory.display().to_string(),
                icon: Some(Icon::WindowConsole),
                ..Default::default()
            })
            .collect();
        if busy.is_empty() {
            remove(self);
            return;
        }
        let n = closing.len();
        let title = if n == 1 {
            l("Close this terminal?", "关闭这个终端？")
        } else {
            crate::core::lf!("Close this tab with its {n} panes?", "关闭这个标签和里面的 {n} 个分屏？")
        };
        let message = if busy.len() == 1 {
            l("This program is still running and will be terminated.", "这个程序仍在运行，关闭终端会终止它。")
        } else {
            l("These programs are still running and will be terminated.", "这些程序仍在运行，关闭终端会终止它们。")
        };
        let mut request =
            DialogRequest::new(DialogStyle::Caution, Icon::WindowConsole, title, l("Close Terminal", "关闭终端")).message(message).confirm(remove);
        request.items = busy;
        self.ask(request);
    }

    /// Ctrl+Shift+W: closes the focused terminal, one pane of its tab or the whole of it.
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

    /// Settings › Tools › Terminal shell (#92): the command new terminals run; None or nothing typed for the usual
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

    /// Paths, quoted for the shell, typed into the terminal.
    pub fn insert_paths_in_terminal(&mut self, paths: &[String], project: ProjectId) {
        let text: String = match self.active_terminal(project).and_then(|id| self.terminals.session(id)) {
            Some(s) => paths.iter().map(|path| s.shell.quote(&s.shell_path(path)) + " ").collect(),
            None => {
                let shell = crate::terminal::Shell::default_shell();
                paths.iter().map(|path| shell.quote(&shell.native_path(path)) + " ").collect()
            }
        };
        self.type_in_terminal(&text, project);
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

    /// The shell exited, or the terminal was closed: its pane goes, the one beside it gets the room and the keyboard;
    /// with the last pane, the tab goes.
    fn terminal_ended(&mut self, id: SessionId) {
        let was_focused = self.focused_terminal() == Some(id);
        let Some(tab) = self.terminals.tab_of_mut(id) else { return };
        let Some(next) = tab.panes.remove(&id) else {
            let tab = tab.id;
            self.drop_terminal_tab(tab);
            return;
        };
        if tab.active == id {
            tab.active = next;
        }
        let active = tab.active;
        self.terminals.sessions.retain(|s| s.id != id);
        if was_focused {
            self.focus_terminal_session(active);
        }
    }

    /// Drops a tab whose terminals have ended, and the keyboard moves on. Maximized, to the tab below it in the list
    /// (above, for the last); otherwise to the project's next tab. With none the panel stays, empty for this project,
    /// while other projects have tabs (#75), and goes with the last one.
    fn drop_terminal_tab(&mut self, id: TabId) {
        let Some(index) = self.terminals.tabs.iter().position(|t| t.id == id) else { return };
        let before = self.terminal_tabs();
        let was_shown = self.shown_tab() == Some(id);
        let was_focused = self.focused_terminal().is_some_and(|f| self.terminals.tabs[index].panes.contains(&f));
        let tab = self.terminals.tabs.remove(index);
        let project = tab.project;
        self.terminals.sessions.retain(|s| !tab.panes.contains(&s.id));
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
                self.focus_tab(next);
            }
            return;
        }
        if !was_shown {
            return;
        }
        if let Some(next) = self.selected.and_then(|p| self.active_terminal_tab(p)) {
            self.terminals.selected = Some(next);
            if was_focused {
                self.focus_tab(next);
            }
        } else if !self.terminal_tabs().is_empty() {
            // Only the tab closed goes: other projects keep theirs, and the panel offers a new one here.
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

    fn focus_tab(&mut self, id: TabId) {
        if let Some(active) = self.terminals.tab(id).map(|t| t.active) {
            self.focus_terminal_session(active);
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
        self.terminals.tabs.retain(|t| t.project != Some(project));
        self.terminals.last_active.remove(&project);
        if self.terminals.selected.is_some_and(|id| self.terminals.tab(id).is_none()) {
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
        while let Ok((id, news)) = self.terminals.rx.try_recv() {
            let event = match news {
                News::Screen(event) => event,
                News::Said(text) => {
                    self.terminal_rang(id, focused, Some(text));
                    continue;
                }
            };
            match event {
                TermEvent::Title(title) => {
                    if let Some(s) = self.terminals.session_mut(id) {
                        s.set_title(title);
                    }
                }
                TermEvent::ResetTitle => {
                    if let Some(s) = self.terminals.session_mut(id) {
                        s.title.clear();
                    }
                }
                TermEvent::Bell => self.terminal_rang(id, focused, None),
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
                        self.shell_ended(id, Instant::now());
                        self.terminal_ended(id);
                    }
                }
                TermEvent::Exit => {
                    let close = self.terminals.session_mut(id).is_some_and(|s| s.exited(true));
                    if close {
                        self.shell_ended(id, Instant::now());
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

    /// A program asks for the user, with a bell or in words of its own.
    fn terminal_rang(&mut self, id: SessionId, focused: Option<SessionId>, text: Option<String>) {
        if focused != Some(id) || !self.window_active {
            if let Some(s) = self.terminals.session_mut(id) {
                s.needs_attention = true;
            }
            // A bell is how a coding agent says "your turn": nudge the taskbar when DiffCode is behind.
            if !self.window_active {
                self.requests.push(PlatformRequest::Attention);
            }
        }
        self.program_called(id, text);
    }

    /// The terminal is on screen in its window: with that in front, the user sees what goes on there.
    pub(super) fn terminal_in_view(&self, id: SessionId) -> bool {
        self.terminals.visible
            && self.shown_regions().contains(&crate::layout::Region::Terminal)
            && self.shown_tab().and_then(|tab| self.terminals.tab(tab)).is_some_and(|t| t.panes.contains(&id))
    }

    /// Which program each tab is running, checked only while the panel, which lists them all, is on screen, or a command's
    /// end is waited for (#134).
    pub fn poll_terminals(&mut self, platform: &mut dyn Platform) {
        let now = Instant::now();
        let every = match self.terminals.visible {
            _ if self.terminals.sessions.is_empty() => None,
            true => Some(POLL),
            false => self.watches_commands(now).then_some(super::command_watch::POLL_APART),
        };
        let Some(every) = every else {
            self.terminals.next_poll = None;
            return;
        };
        if self.terminals.next_poll.is_some_and(|t| t > now && t <= now + every) {
            return;
        }
        self.terminals.next_poll = Some(now + every);
        self.check_terminals(platform);
        self.read_commands(self.window_active, now);
    }

    pub(super) fn check_terminals(&mut self, platform: &mut dyn Platform) {
        for s in self.terminals.sessions.iter_mut().filter(|s| !s.has_ended) {
            check_foreground(s, platform);
        }
    }

    /// A terminal's ✕: closes it, asking first when a program is running in it, looked up now rather than at the last poll
    /// (one started a moment ago counts).
    pub fn close_terminal_checked(&mut self, id: SessionId, platform: &mut dyn Platform) {
        if let Some(s) = self.terminals.session_mut(id).filter(|s| !s.has_ended) {
            check_foreground(s, platform);
        }
        self.close_terminal_session(id);
    }

    /// The ✕ of a tab's row: as `close_terminal_checked`, for every pane in it.
    pub fn close_terminal_tab_checked(&mut self, id: TabId, platform: &mut dyn Platform) {
        for pane in self.terminals.tab(id).map(|t| t.panes.panes()).unwrap_or_default() {
            if let Some(s) = self.terminals.session_mut(pane).filter(|s| !s.has_ended) {
                check_foreground(s, platform);
            }
        }
        self.close_terminal_tab(id);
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
        request.items.extend(self.clone_items());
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
            panes: None,
            active_pane: 0,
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

    /// An app with two projects, "shop" (with folders "app" and "api") and "blog", the first current.
    fn two_projects(dir: &std::path::Path) -> App {
        std::fs::create_dir_all(dir.join("shop").join("app")).unwrap();
        std::fs::create_dir_all(dir.join("shop").join("api")).unwrap();
        std::fs::create_dir_all(dir.join("blog")).unwrap();
        let mut app = App::new(crate::app::settings::Settings::load(&dir.join("settings.ini")));
        app.projects = vec![crate::app::project::Project::new(1, dir.join("shop")), crate::app::project::Project::new(2, dir.join("blog"))];
        app.next_project_id = 3;
        app.selected = Some(1);
        app
    }

    #[test]
    fn a_split_stays_in_its_tab_and_starts_in_the_panes_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = two_projects(dir.path());
        let folder = dir.path().join("shop").join("app");
        let first = app.open_terminal(1, Some(folder.clone())).unwrap();
        let second = app.split_terminal(PaneAxis::Row).unwrap();
        let third = app.split_terminal(PaneAxis::Column).unwrap();
        assert_eq!(app.terminal_tabs().len(), 1, "one row in the list");
        assert!(!app.terminal_list_shown(), "panes are not tabs (#76)");
        let tab = app.terminals.tab_of(first).unwrap();
        assert_eq!(tab.panes.panes(), vec![first, second, third]);
        assert!(app.terminals.sessions.iter().all(|s| s.directory == folder && s.project == Some(1)));
        assert_eq!(app.shown_terminal(), Some(third), "the new pane is the one used");

        app.move_terminal_focus(PaneDirection::Left);
        assert_eq!(app.shown_terminal(), Some(first));
        app.move_terminal_focus(PaneDirection::Left);
        assert_eq!(app.shown_terminal(), Some(first), "nothing further left");
        app.move_terminal_focus(PaneDirection::Right);
        assert_eq!(app.shown_terminal(), Some(second));
        app.step_terminal_pane(-1);
        app.step_terminal_pane(-1);
        assert_eq!(app.shown_terminal(), Some(third), "around the end");

        // A second tab brings the list; the first one is as it was left.
        app.open_terminal(1, None);
        assert!(app.terminal_list_shown());
        app.select_terminal_number(1);
        assert_eq!(app.shown_terminal(), Some(third));

        // Too small to divide again.
        app.terminals.pane_rects = vec![(third, Rect::new(0.0, 0.0, 200.0, 400.0))];
        assert_eq!(app.split_terminal(PaneAxis::Row), None);
        assert!(app.split_terminal(PaneAxis::Column).is_some());
    }

    /// The list has what is of use on this project (#212): another one's terminals are a click on that project away.
    #[test]
    fn the_list_has_the_tabs_of_the_project_on_screen() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = two_projects(dir.path());
        let open = |app: &mut App, project| {
            let id = app.open_terminal_with(project, None, false).unwrap();
            app.terminals.tab_of(id).unwrap().id
        };
        let (shop, blog) = (open(&mut app, 1), open(&mut app, 2));
        let more = open(&mut app, 2);
        assert_eq!((app.listed_terminal_tabs(), app.terminal_list_shown()), (vec![shop], false), "the two of the other project bring no list");
        let second = open(&mut app, 1);
        assert_eq!((app.listed_terminal_tabs(), app.terminal_list_shown()), (vec![shop, second], true));

        // The keys go by the list.
        app.select_terminal_number(3);
        assert_eq!(app.selected, Some(1));
        app.select_terminal_number(2);
        assert_eq!(app.shown_tab(), Some(second));
        app.focus = app.focus_request.take();
        assert!(app.cycle_terminal(1));
        assert_eq!((app.shown_tab(), app.selected), (Some(shop), Some(1)));

        // Where the list is the way to the others, it has them all.
        app.sidebar_visible = false;
        assert_eq!((app.listed_terminal_tabs(), app.terminal_list_shown()), (vec![shop, second, blog, more], true));
        app.sidebar_visible = true;
        app.terminals.maximized = true;
        assert_eq!(app.listed_terminal_tabs().len(), 4);
        app.terminals.maximized = false;

        // A terminal in the home folder is of no project: it is in each one's list, and brings none.
        app.open_terminal_home();
        assert_eq!(app.listed_terminal_tabs().len(), 3);
        app.select(2);
        assert_eq!((app.listed_terminal_tabs().len(), app.listed_terminal_tabs()[..2].to_vec()), (3, vec![blog, more]));
        app.close_terminal_tab(more);
        assert_eq!((app.listed_terminal_tabs().len(), app.terminal_list_shown()), (2, false));
    }

    #[test]
    fn closing_takes_panes_then_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = two_projects(dir.path());
        let first = app.open_terminal(1, None).unwrap();
        let second = app.split_terminal(PaneAxis::Row).unwrap();
        let third = app.split_terminal(PaneAxis::Column).unwrap();
        // One that isn't used goes, by its own shell's exit say: the used one stays used.
        app.terminal_ended(second);
        assert_eq!(app.terminals.tab_of(first).unwrap().panes.panes(), vec![first, third]);
        assert_eq!(app.shown_terminal(), Some(third));
        app.close_terminal_session(third);
        assert_eq!(app.shown_terminal(), Some(first));
        assert!(app.terminals.visible);
        app.close_terminal_session(first);
        assert!(app.terminals.tabs.is_empty() && app.terminals.sessions.is_empty());
        assert!(!app.terminals.visible, "the panel goes with the last tab");

        // A tab closed as a whole asks about what runs in any of its panes, and takes them all along.
        let other = app.open_terminal(2, None).unwrap();
        let busy = app.open_terminal(1, None).unwrap();
        app.split_terminal(PaneAxis::Row);
        app.terminals.session_mut(busy).unwrap().is_busy = true;
        let tab = app.shown_tab().unwrap();
        app.close_terminal_tab(tab);
        assert_eq!(app.terminals.sessions.len(), 3, "waiting for the answer");
        app.terminals.session_mut(busy).unwrap().is_busy = false;
        app.close_terminal_tab(tab);
        assert_eq!(app.terminals.sessions.iter().map(|s| s.id).collect::<Vec<_>>(), vec![other]);
        assert_eq!(app.terminals.tabs.len(), 1);
    }

    #[test]
    fn panes_come_back_next_time() {
        let dir = tempfile::tempdir().unwrap();
        let shop = dir.path().join("shop");
        let mut app = two_projects(dir.path());
        app.open_terminal(1, Some(shop.join("app")));
        app.split_terminal(PaneAxis::Row);
        app.move_terminal_focus(PaneDirection::Left);
        app.open_terminal_with(2, None, false);
        app.terminals.tabs[0].panes.set_ratio(&[], 0.25);
        let saved = app.terminal_tabs_to_save();
        let folder = |name: &str| format!("={}", shop.join(name).display());
        assert_eq!(saved[0].panes.as_ref().unwrap().encoded(), vec!["r0.25".to_string(), folder("app"), folder("app")]);
        assert_eq!((saved[0].active_pane, saved[0].directory.clone()), (0, shop.join("app")));
        assert_eq!(saved[1].panes, None, "a tab of one pane is saved as it always was");

        // Through the settings file, a pane whose folder is gone opens in the project's own.
        let mut changed = saved[0].clone();
        let pane = |p: PathBuf| PaneTree::Pane(p.display().to_string());
        changed.panes = Some(PaneTree::split_of(
            PaneAxis::Row,
            0.25,
            pane(shop.join("api")),
            PaneTree::split_of(PaneAxis::Column, 0.5, pane(dir.path().join("gone")), pane(shop.clone())),
        ));
        changed.active_pane = 1;
        app.settings.terminal_tabs = Some(vec![changed.clone(), saved[1].clone()]);
        app.settings.save();
        let mut next = two_projects(dir.path());
        assert_eq!(next.settings.terminal_tabs, app.settings.terminal_tabs);
        next.terminals.pending_tabs = next.settings.terminal_tabs.clone().unwrap();
        assert!(next.restore_terminal_tabs(1));
        let back = next.terminals.panes_of(next.shown_tab().unwrap());
        assert_eq!(back.iter().map(|s| s.directory.clone()).collect::<Vec<_>>(), vec![shop.join("api"), shop.clone(), shop.clone()]);
        assert_eq!(next.shown_terminal(), Some(back[1].id));
        assert!(!next.terminal_has_focus());
        assert_eq!(next.terminals.pending_tabs.len(), 1, "the other project's wait");
    }

    /// 0.45.0 saved a tab without panes: it is one, in its folder.
    #[test]
    fn tabs_saved_without_panes_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "terminalTabsSaved=true\nterminalTab=1\t/work/shop\t/work/shop/app\nterminalTab=0\t/work/shop\t/b\t1\tr0.5\t=/a\n").unwrap();
        let tabs = crate::app::settings::Settings::load(&file).terminal_tabs.unwrap();
        assert_eq!(tabs[0].directory, PathBuf::from("/work/shop/app"));
        assert!(tabs[0].active && tabs[0].panes.is_none());
        // Panes that make no sense are none.
        assert!(tabs[1].panes.is_none());
    }
}
