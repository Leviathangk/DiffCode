//! A system notification when a command that ran for a while in a terminal finishes in the background (#134).

use std::time::{Duration, Instant};

use super::App;
use crate::core::lang::l;
use crate::core::lf;
use crate::platform::{Note, Platform};
use crate::terminal::{Session, SessionId};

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
        self.settings.notify_command_end && (self.window_active || just_left || self.terminals.sessions.iter().any(|s| s.watch.is_open()))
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
            for s in self.terminals.sessions.iter_mut().filter(|s| s.watch.is_open()) {
                s.watch = CommandWatch::default();
            }
            return;
        }
        let mut told = Vec::new();
        for s in self.terminals.sessions.iter_mut().filter(|s| !s.has_ended) {
            let running = s.is_busy.then_some(s.process_name.as_str());
            if let Some(done) = s.watch.read(running, in_front, now) {
                told.push((s.id, done));
            }
        }
        for (id, done) in told {
            self.tell(id, &done);
        }
    }

    /// The shell exited by itself, with what it ran.
    pub(super) fn shell_ended(&mut self, id: SessionId, now: Instant) {
        let (on, in_front) = (self.settings.notify_command_end, self.window_active);
        if let Some(done) = self.terminals.session_mut(id).filter(|_| on).and_then(|s| s.watch.ended(in_front, now)) {
            self.tell(id, &done);
        }
    }

    fn tell(&mut self, id: SessionId, done: &Finished) {
        let Some(session) = self.terminals.session(id) else { return };
        let (name, took) = (name_of(done, session), duration_text(done.took));
        let project = session.project.and_then(|p| self.project(p));
        self.notes.push(Note {
            title: project.map_or_else(|| l("Home", "主目录"), |p| p.name.clone()),
            body: lf!("{name} finished after {took}", "{name} 运行结束，用时 {took}"),
            terminal: id,
            project: session.project,
        });
    }

    pub(super) fn send_notes(&mut self, platform: &mut dyn Platform) {
        for note in std::mem::take(&mut self.notes) {
            platform.notify(&note);
        }
    }

    /// The switch in Settings › Git & Tools.
    pub fn set_notify_command_end(&mut self, on: bool) {
        if self.settings.notify_command_end != on {
            self.settings.notify_command_end = on;
            self.settings.save();
            if !on {
                self.read_commands(true, Instant::now());
            }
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
        self.watches_commands(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::text_field::Clipboard;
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

    /// The foreground program of the only shell, as the system would tell it, and what was posted.
    #[derive(Default)]
    struct Desk {
        running: Option<String>,
        notes: Vec<Note>,
    }

    impl Clipboard for Desk {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: &str) {}
    }

    impl Platform for Desk {
        fn clipboard(&mut self) -> &mut dyn Clipboard {
            self
        }
        fn pick_folder(&mut self, _: &str) -> Option<std::path::PathBuf> {
            None
        }
        fn open_url(&mut self, _: &str) {}
        fn reveal(&mut self, _: &Path) {}
        fn waker(&self) -> crate::platform::Waker {
            std::sync::Arc::new(|| {})
        }
        fn set_title(&mut self, _: &str) {}
        fn quit(&mut self) {}
        fn foreground_process(&self, _: u32) -> Option<String> {
            self.running.clone()
        }
        fn notify(&mut self, note: &Note) {
            self.notes.push(note.clone());
        }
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
        app.notes.push(Note { title: "shop".into(), body: "x".into(), terminal: id, project: Some(1) });
        app.watch_in_background(&mut desk);
        assert_eq!((desk.notes.len(), app.notes.len()), (1, 0));
        app.terminals.session_mut(id).unwrap().watch.read(Some("make"), false, now);
        app.set_notify_command_end(false);
        assert!(!app.terminals.session(id).unwrap().watch.is_open());
    }

    #[test]
    fn a_clicked_note_shows_its_terminal_or_its_project() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let first = app.open_terminal(2, None).unwrap();
        app.open_terminal(2, None).unwrap();
        app.select(1);
        app.terminals.visible = false;
        let note = |terminal, project| Note { title: String::new(), body: String::new(), terminal, project };
        app.show_noted(&note(first, Some(2)));
        assert_eq!((app.selected, app.terminals.visible, app.shown_terminal()), (Some(2), true, Some(first)));
        app.select(1);
        app.show_noted(&note(99, Some(2)));
        assert_eq!(app.selected, Some(2), "closed since");
        app.show_noted(&note(99, Some(77)));
        assert_eq!(app.selected, Some(2));
    }
}
