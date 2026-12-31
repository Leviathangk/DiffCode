//! System notifications about terminals nobody looks at: a command that ran for a while finished (#134), or a program
//! calls for the user (#190).

use std::time::{Duration, Instant};

use super::App;
use crate::core::lang::l;
use crate::core::lf;
use crate::platform::{Note, Platform};
use crate::terminal::{Session, SessionId};
use crate::terminal_calls::CallWatch;

/// How often the terminals are asked what they run while only the notifications want to know.
pub(super) const POLL_APART: Duration = Duration::from_secs(3);
/// A command started just before DiffCode went to the background may not be seen yet.
const JUST_LEFT: Duration = Duration::from_secs(5);

/// A command that is worth telling about.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    /// The program that ran the longest of what the command ran.
    pub name: String,
    pub started: Instant,
    pub took: Duration,
}

/// Follows what runs in the foreground of a terminal, from readings taken now and then, and says when a command that
/// ran for a while has finished with nobody looking.
#[derive(Clone, Debug, Default)]
pub struct CommandWatch {
    started: Option<Instant>,
    /// The program there now, and since when.
    current: Option<(String, Instant)>,
    longest: Option<(String, Duration)>,
    /// When the shell was first seen back, and whether DiffCode was in front then.
    back: Option<(Instant, bool)>,
}

impl CommandWatch {
    /// A command shorter than this is not worth a notification.
    pub const LEAST: Duration = Duration::from_secs(10);
    /// The shell has to have been back this long: between two commands of one line it is so for a moment.
    pub const SETTLED: Duration = Duration::from_secs(1);

    /// A command is running, or has only just finished.
    pub fn is_open(&self) -> bool {
        self.started.is_some()
    }

    /// A reading of the foreground: the program there, or None while it is the shell. What comes back is a command that
    /// is worth telling about, once.
    pub fn read(&mut self, running: Option<&str>, in_front: bool, now: Instant) -> Option<Finished> {
        if let Some(name) = running {
            self.back = None;
            self.started.get_or_insert(now);
            if self.current.as_ref().is_none_or(|(current, _)| current != name) {
                self.keep_longest(now);
                self.current = Some((name.to_string(), now));
            }
            return None;
        }
        self.started?;
        let Some((at, front)) = self.back else {
            self.keep_longest(now);
            self.back = Some((now, in_front));
            return None;
        };
        if now.saturating_duration_since(at) < Self::SETTLED {
            return None;
        }
        self.finish(at, front || in_front)
    }

    /// The terminal ended by itself: with it, what ran there.
    pub fn ended(&mut self, in_front: bool, now: Instant) -> Option<Finished> {
        if self.back.is_none() {
            self.keep_longest(now);
        }
        let (at, front) = self.back.unwrap_or((now, false));
        self.finish(at, front || in_front)
    }

    fn keep_longest(&mut self, now: Instant) {
        if let Some((name, since)) = self.current.take() {
            let ran = now.saturating_duration_since(since);
            if self.longest.as_ref().is_none_or(|(_, longest)| ran > *longest) {
                self.longest = Some((name, ran));
            }
        }
    }

    fn finish(&mut self, end: Instant, seen: bool) -> Option<Finished> {
        let watch = std::mem::take(self);
        let started = watch.started?;
        let took = end.saturating_duration_since(started);
        (!seen && took >= Self::LEAST).then(|| Finished { name: watch.longest.map(|(name, _)| name).unwrap_or_default(), started, took })
    }
}

/// How long it took, as people say it.
pub fn duration_text(took: Duration) -> String {
    let total = took.as_secs_f64().round() as u64;
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    match (hours, minutes, seconds) {
        (0, 0, _) => lf!("{seconds} s", "{seconds} 秒"),
        (0, _, 0) => lf!("{minutes} min", "{minutes} 分钟"),
        (0, _, _) => lf!("{minutes} min {seconds} s", "{minutes} 分 {seconds} 秒"),
        (_, 0, _) => lf!("{hours} h", "{hours} 小时"),
        _ => lf!("{hours} h {minutes} min", "{hours} 小时 {minutes} 分"),
    }
}

/// What the notification calls the command: the script, for the first thing a tab opened for one ran.
fn name_of(done: &Finished, session: &Session) -> String {
    let is_script = done.started.saturating_duration_since(session.started_at()) < Duration::from_secs(5);
    session.name.clone().filter(|_| is_script).unwrap_or_else(|| done.name.clone())
}

impl App {
    /// Whether the terminals have to be read for the notifications: in front always, in the background until the last
    /// command there has finished.
    pub(super) fn watches_commands(&self, now: Instant) -> bool {
        let just_left = self.terminals.left_front.is_some_and(|at| now.saturating_duration_since(at) < JUST_LEFT);
        self.settings.notify_command_end && (self.window_active || just_left || self.terminals.sessions.iter().any(Session::is_watched))
    }

    /// The window lost the keyboard: a command that has finished by now did so in front of the user.
    pub(super) fn left_front(&mut self, platform: &mut dyn Platform) {
        if !self.settings.notify_command_end || self.terminals.sessions.is_empty() {
            return;
        }
        let now = Instant::now();
        self.terminals.left_front = Some(now);
        self.check_terminals(platform);
        self.read_commands(true, now);
    }

    /// Takes a reading of every terminal, and tells of the commands that have finished.
    pub(super) fn read_commands(&mut self, in_front: bool, now: Instant) {
        if !self.settings.notify_command_end {
            for s in self.terminals.sessions.iter_mut().filter(|s| s.is_watched()) {
                s.watch = CommandWatch::default();
                s.calls(|calls| *calls = CallWatch::default());
            }
            return;
        }
        let ids: Vec<SessionId> = self.terminals.sessions.iter().filter(|s| !s.has_ended).map(|s| s.id).collect();
        for id in ids {
            let seen = in_front && self.terminal_in_view(id);
            if seen {
                self.looked_at_terminal(id, now);
            }
            let Some(s) = self.terminals.session_mut(id) else { continue };
            let running = s.is_busy.then_some(s.process_name.as_str());
            if let Some(done) = s.watch.read(running, seen, now) {
                self.tell_finished(id, &done);
            }
            let Some(s) = self.terminals.session_mut(id) else { continue };
            let waits = s.calls(|calls| calls.is_open()) && s.takes_text();
            if !s.has_program() {
                s.calls(CallWatch::forget);
            } else if let Some(worked) = s.calls(|calls| calls.has_stopped(waits, now)) {
                s.needs_attention = true;
                let (name, worked) = (s.call_name(), duration_text(worked));
                self.tell(id, lf!("{name} worked for {worked} and is waiting for you", "{name} 忙了 {worked}，停下来等你了"));
            }
        }
    }

    /// A program asks for the user, with a bell or in words of its own.
    pub(super) fn program_called(&mut self, id: SessionId, text: Option<String>) {
        if !self.settings.notify_command_end {
            return;
        }
        if self.window_active && self.terminal_in_view(id) {
            return self.looked_at_terminal(id, Instant::now());
        }
        let Some(s) = self.terminals.session(id).filter(|s| s.calls(CallWatch::called)) else { return };
        let name = s.call_name();
        self.tell(id, text.unwrap_or_else(|| lf!("{name} rang the bell", "{name} 响铃了")));
    }

    fn looked_at_terminal(&mut self, id: SessionId, now: Instant) {
        let Some(s) = self.terminals.session_mut(id) else { return };
        s.calls(|calls| calls.saw(now));
        self.clears_notes |= std::mem::take(&mut s.has_note);
    }

    /// The shell exited by itself, with what it ran.
    pub(super) fn shell_ended(&mut self, id: SessionId, now: Instant) {
        let (on, in_front) = (self.settings.notify_command_end, self.window_active && self.terminal_in_view(id));
        if let Some(done) = self.terminals.session_mut(id).filter(|_| on).and_then(|s| s.watch.ended(in_front, now)) {
            self.tell_finished(id, &done);
        }
    }

    fn tell_finished(&mut self, id: SessionId, done: &Finished) {
        let Some(session) = self.terminals.session(id) else { return };
        let (name, took) = (name_of(done, session), duration_text(done.took));
        self.tell(id, lf!("{name} finished after {took}", "{name} 运行结束，用时 {took}"));
    }

    fn tell(&mut self, id: SessionId, body: String) {
        let Some(project) = self.terminals.session_mut(id).map(|s| {
            s.has_note = true;
            s.project
        }) else {
            return;
        };
        let title = project.and_then(|p| self.project(p)).map_or_else(|| l("Home", "主目录"), |p| p.name.clone());
        self.notes.push(Note { title, body, terminal: id, project, in_front: self.window_active });
    }

    pub(super) fn send_notes(&mut self, platform: &mut dyn Platform) {
        if std::mem::take(&mut self.clears_notes) {
            platform.clear_notes();
        }
        for note in std::mem::take(&mut self.notes) {
            platform.notify(&note);
        }
    }

    /// The switch in Settings › Tools.
    pub fn set_notify_command_end(&mut self, on: bool) {
        if self.settings.notify_command_end != on {
            self.settings.notify_command_end = on;
            self.settings.save();
            if !on {
                self.read_commands(true, Instant::now());
            }
        }
    }

    /// The other switch there: whether `DiffCode terminal` opens tabs (#226).
    pub fn set_terminal_from_command_line(&mut self, on: bool) {
        if self.settings.terminal_from_command_line != on {
            self.settings.terminal_from_command_line = on;
            self.settings.save();
        }
    }

    /// Shows the terminal a notification was about, in its project; the project alone once the terminal has gone.
    pub(super) fn show_noted(&mut self, note: &Note) {
        if let Some(tab) = self.terminals.tab_of(note.terminal).map(|t| t.id) {
            self.terminals.visible = true;
            self.picked_terminal(note.terminal);
            self.select_terminal(tab);
        } else if let Some(project) = note.project.filter(|p| self.selected != Some(*p) && self.project(*p).is_some()) {
            self.select(project);
        }
    }

    /// What has to go on while the window draws nothing: the terminals are read, and notes sent. False once there is
    /// nothing left to wait for.
    pub(super) fn watch_in_background(&mut self, platform: &mut dyn Platform) -> bool {
        if !self.settings.notify_command_end || self.terminals.sessions.is_empty() {
            return false;
        }
        if self.window_active {
            self.window_active = false;
            self.left_front(platform);
        }
        self.drain_terminal_events();
        self.poll_terminals(platform);
        self.send_notes(platform);
        // Output that begins later, in a distro or on another computer, is not heard without this either.
        self.watches_commands(Instant::now()) || self.terminals.sessions.iter().any(|s| s.is_elsewhere() && !s.has_ended)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::platform::desk::Desk;
    use std::path::Path;

    /// Reads `readings` (the program in front, or None for the shell; DiffCode in front) three seconds apart: the
    /// programs told about, and for how long they ran.
    fn told(readings: &[(Option<&str>, bool)]) -> Vec<(String, u64)> {
        let (mut watch, start) = (CommandWatch::default(), Instant::now());
        let read = |(i, (name, front)): (usize, &(Option<&str>, bool))| watch.read(*name, *front, start + Duration::from_secs(3 * i as u64));
        readings.iter().enumerate().filter_map(read).map(|f| (f.name, f.took.as_secs())).collect()
    }

    const BUILD: [(Option<&str>, bool); 5] = [(Some("cargo"), true), (Some("cargo"), false), (Some("cargo"), false), (Some("cargo"), false), (Some("cargo"), false)];
    const SHELL: (Option<&str>, bool) = (None, false);

    #[test]
    fn a_command_that_ran_for_a_while_is_told_once() {
        let cargo = |seconds| ("cargo".to_string(), seconds);
        assert_eq!(told(&[&[(None, true)], &BUILD[..], &[SHELL; 4]].concat()), [cargo(15)]);
        assert_eq!(told(&BUILD), [], "still running");
        assert_eq!(told(&[&BUILD[..], &[SHELL]].concat()), [], "the shell has only just come back");
        assert_eq!(told(&[&BUILD[..3], &[SHELL; 3]].concat()), [], "nine seconds");
        assert_eq!(told(&[&BUILD[..], &[SHELL; 2], &BUILD[1..], &[SHELL; 2]].concat()), [cargo(15), cargo(12)]);
    }

    #[test]
    fn one_that_finished_in_front_of_the_user_is_not() {
        assert_eq!(told(&[&BUILD[..], &[(None, true), SHELL, SHELL]].concat()), [], "seen, and then DiffCode went to the background");
        assert_eq!(told(&[&BUILD[..], &[SHELL, (None, true), SHELL]].concat()), [], "the user is back");
        assert_eq!(told(&[SHELL, SHELL, (None, true)]), [], "a shell at its prompt");
    }

    #[test]
    fn the_commands_of_one_line_are_one() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut watch = CommandWatch::default();
        for (name, ms) in [(Some("npm"), 0), (None, 4000), (None, 4500), (Some("node"), 5000), (None, 60_000)] {
            assert_eq!(watch.read(name, false, at(ms)), None);
            assert!(watch.is_open());
        }
        let done = watch.read(None, false, at(63_000)).unwrap();
        assert_eq!(done, Finished { name: "node".into(), started: start, took: Duration::from_secs(60) });
        assert!(!watch.is_open());
    }

    #[test]
    fn a_terminal_that_ends_with_its_command_tells_at_once() {
        let start = Instant::now();
        let mut watch = CommandWatch::default();
        assert_eq!(watch.ended(false, start), None, "nothing ran");
        watch.read(Some("make"), false, start);
        let mut seen = watch.clone();
        let end = start + Duration::from_secs(30);
        assert_eq!(watch.ended(false, end), Some(Finished { name: "make".into(), started: start, took: Duration::from_secs(30) }));
        assert_eq!((watch.ended(false, end), seen.ended(true, end)), (None, None));
    }

    #[test]
    fn durations_read_as_people_say_them() {
        let text = |seconds: f64| duration_text(Duration::from_secs_f64(seconds));
        assert_eq!([12.4, 60.0, 133.0, 3600.0, 3725.0].map(text), ["12 s", "1 min", "2 min 13 s", "1 h", "1 h 2 min"]);
    }

    fn app(dir: &Path) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        app.projects = vec![Project::new(1, dir.join("shop")), Project::new(2, dir.join("blog"))];
        app.next_project_id = 3;
        app.selected = Some(1);
        app
    }

    #[test]
    fn the_note_names_the_project_and_the_script_or_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.projects[0].set_display_name(Some("Our shop".into()));
        let plain = app.open_terminal(1, None).unwrap();
        let script = app.open_terminal(1, None).unwrap();
        app.terminals.session_mut(script).unwrap().name = Some("Dev server".into());
        app.open_terminal_home();
        let home = app.terminals.sessions.last().unwrap().id;
        let start = Instant::now();
        let run = |app: &mut App, id: SessionId, program: &str, from: u64, seconds: u64| {
            let set = |app: &mut App, busy| {
                let s = app.terminals.session_mut(id).unwrap();
                (s.is_busy, s.process_name) = (busy, if busy { program.into() } else { "zsh".into() });
            };
            set(app, true);
            for t in (from..from + seconds).step_by(3) {
                app.read_commands(false, start + Duration::from_secs(t));
            }
            set(app, false);
            for t in [0, 3, 6] {
                app.read_commands(false, start + Duration::from_secs(from + seconds + t));
            }
        };
        run(&mut app, plain, "make", 0, 60);
        assert!(app.notes.is_empty(), "off, as it starts");
        app.set_notify_command_end(true);
        run(&mut app, plain, "make", 100, 60);
        // The first thing a script's tab runs is the script; what is typed there later goes by its program.
        run(&mut app, script, "node", 1, 30);
        run(&mut app, script, "npm", 300, 30);
        run(&mut app, home, "brew", 400, 90);
        let said: Vec<_> = app.notes.iter().map(|n| (n.title.as_str(), n.body.as_str(), n.terminal, n.project)).collect();
        assert_eq!(
            said,
            [
                ("Our shop", "make finished after 1 min", plain, Some(1)),
                ("Our shop", "Dev server finished after 30 s", script, Some(1)),
                ("Our shop", "npm finished after 30 s", script, Some(1)),
                ("Home", "brew finished after 1 min 30 s", home, None),
            ]
        );
        assert!(Settings::load(&dir.path().join("settings.ini")).notify_command_end, "kept");
    }

    #[test]
    fn the_terminals_are_read_in_the_background_only_while_a_command_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let id = app.open_terminal(1, None).unwrap();
        let session = app.terminals.session_mut(id).unwrap();
        session.pid.get_or_insert(1);
        app.terminals.visible = false;
        let mut desk = Desk { running: Some("make".into()), ..Default::default() };
        let soon = |app: &mut App| app.terminals.read_now();

        // Off, a hidden panel's terminals are not asked.
        app.poll_terminals(&mut desk);
        assert!(app.terminal_deadline().is_none() && !app.watch_in_background(&mut desk));
        app.set_notify_command_end(true);
        app.poll_terminals(&mut desk);
        assert!(app.terminal_deadline().is_some());
        assert!(app.terminals.session(id).unwrap().watch.is_open());
        // The next look comes when it is due, not with the next automatic fetch minutes later.
        assert_eq!(app.next_frame_at(Some(Instant::now() + Duration::from_secs(600))), app.terminal_deadline());
        assert_eq!(app.next_frame_at(None), app.terminal_deadline());
        let sooner = Instant::now();
        assert_eq!(app.next_frame_at(Some(sooner)), Some(sooner));

        // The window goes: read on while the command runs, and a little longer.
        assert!(app.watch_in_background(&mut desk));
        assert!(!app.window_active);
        let now = Instant::now();
        assert!(app.watches_commands(now + Duration::from_secs(600)));
        desk.running = None;
        soon(&mut app);
        assert!(app.watch_in_background(&mut desk));
        app.terminals.session_mut(id).unwrap().watch = CommandWatch::default();
        assert!(!app.watches_commands(now + Duration::from_secs(600)), "nothing runs");
        assert!(desk.notes.is_empty(), "it ran for a moment only");

        // Notes go out without a frame; turned off, a running command is forgotten.
        app.notes.push(Note { title: "shop".into(), body: "x".into(), terminal: id, project: Some(1), in_front: false });
        app.watch_in_background(&mut desk);
        assert_eq!((desk.notes.len(), app.notes.len()), (1, 0));
        app.terminals.session_mut(id).unwrap().watch.read(Some("make"), false, now);
        app.set_notify_command_end(false);
        assert!(!app.terminals.session(id).unwrap().watch.is_open());
    }

    /// A terminal of `project` in which a program runs that takes text, as agents do.
    fn agent(app: &mut App, project: u64) -> SessionId {
        let id = app.open_terminal(project, None).unwrap();
        let s = app.terminals.session_mut(id).unwrap();
        (s.is_busy, s.process_name) = (true, "node".into());
        s.feed(b"\x1b[?2004h");
        id
    }

    /// Output for 130 seconds from `start`, and readings for a while after.
    fn turn(app: &mut App, id: SessionId, start: Instant, in_front: bool) {
        for second in 0..=130 {
            app.terminals.session(id).unwrap().calls(|calls| calls.printed(start + Duration::from_secs(second)));
        }
        for second in (131..145).step_by(3) {
            app.read_commands(in_front, start + Duration::from_secs(second));
        }
    }

    fn said(app: &App) -> Vec<&str> {
        app.notes.iter().map(|n| n.body.as_str()).collect()
    }

    #[test]
    fn the_notes_of_an_agent() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.window_active = false;
        app.set_notify_command_end(true);
        let (id, start) = (agent(&mut app, 1), Instant::now());
        let show = |app: &mut App, bytes: &str| {
            app.terminals.session(id).unwrap().feed(bytes.as_bytes());
            app.drain_terminal_events();
        };
        show(&mut app, "\x1b[?2004l\x1b]0;π - shop\x07");
        turn(&mut app, id, start, false);
        assert!(app.notes.is_empty(), "it takes no text: no agent");
        show(&mut app, "\x1b[?2004h");
        turn(&mut app, id, start + Duration::from_secs(1000), false);
        assert_eq!(said(&app), ["π - shop worked for 2 min 10 s and is waiting for you"]);
        assert_eq!((app.notes[0].title.as_str(), app.notes[0].terminal, app.notes[0].project, app.notes[0].in_front), ("shop", id, Some(1), false));
        assert!(app.terminals.session(id).unwrap().needs_attention);
        // The bell and the notification of the same moment are one.
        app.looked_at_terminal(id, start);
        show(&mut app, "\x07");
        app.program_called(id, Some("Pi: Ready for input".into()));
        assert_eq!(said(&app)[1..], ["π - shop rang the bell"]);
        app.looked_at_terminal(id, start);
        app.program_called(id, Some("Pi: Ready for input".into()));
        assert_eq!(said(&app)[2..], ["Pi: Ready for input"]);
        // Off, nothing is told, and nothing is waited for.
        app.terminals.session(id).unwrap().calls(|calls| calls.printed(start));
        assert!(app.terminals.session(id).unwrap().is_watched());
        app.set_notify_command_end(false);
        assert!(!app.terminals.session(id).unwrap().is_watched());
        app.terminals.session_mut(id).unwrap().needs_attention = false;
        show(&mut app, "\x07");
        assert_eq!(app.notes.len(), 3);
        assert!(app.terminals.session(id).unwrap().needs_attention, "the tab is marked all the same");
    }

    /// With DiffCode in front, only the terminal on screen is looked at.
    #[test]
    fn in_front_the_terminal_on_screen_is_seen() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.set_notify_command_end(true);
        let (mine, other) = (agent(&mut app, 1), agent(&mut app, 2));
        app.select(1);
        app.terminals.visible = true;
        app.window_active = true;
        assert!(app.terminal_in_view(mine) && !app.terminal_in_view(other));
        let start = Instant::now();
        turn(&mut app, mine, start, true);
        turn(&mut app, other, start, true);
        assert_eq!(app.notes.iter().map(|n| (n.terminal, n.in_front)).collect::<Vec<_>>(), [(other, true)]);
        let mut desk = Desk::default();
        app.send_notes(&mut desk);
        assert_eq!((desk.notes.len(), desk.cleared), (1, 0));
        app.select(2);
        app.read_commands(true, start + Duration::from_secs(150));
        app.send_notes(&mut desk);
        assert_eq!(desk.cleared, 1, "looked at");
        app.terminals.visible = false;
        assert!(!app.terminal_in_view(other));
        // A command's end goes by the same rule.
        for id in [mine, other] {
            let s = app.terminals.session_mut(id).unwrap();
            s.calls(|calls| calls.printed(start + Duration::from_secs(152)));
            s.is_busy = false;
        }
        for second in [153, 156, 159] {
            app.read_commands(true, start + Duration::from_secs(second));
        }
        assert_eq!(said(&app), ["node finished after 22 s", "node finished after 22 s"]);
        assert!(!app.terminals.sessions.iter().any(Session::is_watched), "a program that is over is not waited for");
    }

    /// Over SSH what runs is out of sight, and the shell at its prompt takes text too: that it is back counts.
    #[test]
    fn on_another_computer_the_shell_counts() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.projects.push(Project::new(3, "ssh://build/srv/shop".into()));
        app.window_active = false;
        app.set_notify_command_end(true);
        let id = agent(&mut app, 3);
        let s = app.terminals.session_mut(id).unwrap();
        s.is_busy = false;
        assert!(s.is_elsewhere() && s.has_program());
        turn(&mut app, id, Instant::now(), false);
        assert_eq!(app.notes.len(), 1);
        assert!(!app.terminals.session(id).unwrap().is_watched());
        assert!(app.watch_in_background(&mut Desk::default()), "what it prints later is heard");
    }

    /// A real shell, whose output is read along on its way to the screen.
    #[cfg(unix)]
    #[test]
    fn what_a_program_says_is_heard() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.window_active = false;
        app.set_notify_command_end(true);
        let id = app.open_terminal(1, None).unwrap();
        let s = app.terminals.session_mut(id).unwrap();
        s.shell = crate::terminal::Shell::from_command("/bin/sh").unwrap();
        s.pending_input = "printf '\\033]777;notify;Pi;Ready\\007'; printf 'on the screen'\r".into();
        s.start(80, 24, (8.0, 16.0));
        let start = Instant::now();
        let on_screen = |app: &App| {
            let term = app.terminals.session(id).unwrap().term.lock();
            term.renderable_content().display_iter.map(|cell| cell.c).collect::<String>().contains("on the screen$")
                || term.renderable_content().display_iter.map(|cell| cell.c).collect::<String>().matches("on the screen").count() > 1
        };
        while (app.notes.is_empty() || !on_screen(&app)) && start.elapsed() < crate::PATIENCE {
            std::thread::sleep(Duration::from_millis(20));
            app.drain_terminal_events();
        }
        assert_eq!(said(&app), ["Pi: Ready"]);
        assert!(on_screen(&app));
        app.terminals.terminate_all();
    }

    /// Between a program and the terminal, Windows has a console of its own, which hands on only some of what it is sent:
    /// the notifications, the bell, and that text is taken, on which all of this rests.
    #[cfg(windows)]
    #[test]
    fn windows_hands_on_what_a_program_says() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.window_active = false;
        app.set_notify_command_end(true);
        let say = dir.path().join("say.ps1");
        let text = "$e = [string][char]27; $b = [string][char]7\n\
            [Console]::Write($e + '[?2004h' + $e + ']777;notify;Pi;Ready' + $b)\n\
            Start-Sleep -Milliseconds 500\n\
            [Console]::Write($e + ']9;Done' + $b + 'on the screen')\n\
            Start-Sleep 60\n";
        std::fs::write(&say, text).unwrap();
        let id = app.open_terminal(1, None).unwrap();
        let s = app.terminals.session_mut(id).unwrap();
        let mut shell = crate::terminal::Shell::from_command("powershell.exe").unwrap();
        shell.args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &say.display().to_string()].map(String::from).to_vec();
        s.shell = shell;
        s.start(80, 24, (8.0, 16.0));
        let start = Instant::now();
        let on_screen = |app: &App| {
            let term = app.terminals.session(id).unwrap().term.lock();
            term.renderable_content().display_iter.map(|cell| cell.c).collect::<String>().contains("on the screen")
        };
        while !on_screen(&app) && start.elapsed() < crate::PATIENCE {
            std::thread::sleep(Duration::from_millis(50));
            app.drain_terminal_events();
            app.looked_at_terminal(id, Instant::now());
        }
        assert!(on_screen(&app));
        assert!(app.terminals.session(id).unwrap().takes_text());
        assert_eq!(said(&app), ["Pi: Ready", "Done"]);
        app.terminals.terminate_all();
    }

    #[test]
    fn a_clicked_note_shows_its_terminal_or_its_project() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let first = app.open_terminal(2, None).unwrap();
        app.open_terminal(2, None).unwrap();
        app.select(1);
        app.terminals.visible = false;
        let note = |terminal, project| Note { title: String::new(), body: String::new(), terminal, project, in_front: false };
        app.show_noted(&note(first, Some(2)));
        assert_eq!((app.selected, app.terminals.visible, app.shown_terminal()), (Some(2), true, Some(first)));
        app.select(1);
        app.show_noted(&note(99, Some(2)));
        assert_eq!(app.selected, Some(2), "closed since");
        app.show_noted(&note(99, Some(77)));
        assert_eq!(app.selected, Some(2));
    }
}
