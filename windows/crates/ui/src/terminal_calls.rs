//! Programs in a terminal nobody looks at that call for the user (#190): the notifications they ask the terminal for,
//! and when an agent that worked for a while has stopped to wait.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use polling::{Event, PollMode, Poller};

use crate::app::command_watch::CommandWatch;
use crate::terminal::Activity;

/// Finds the notifications programs ask a terminal for: `ESC ] 9 ; text`, and `ESC ] 777 ; notify ; title ; text`.
/// Coding agents and their plug-ins send them when they are done, or need an answer.
#[derive(Default)]
pub struct Messages {
    state: State,
    command: Vec<u8>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Text,
    Escape,
    Command,
    CommandEscape,
}

impl Messages {
    /// What is kept of one: no notification shows more.
    const LONGEST: usize = 200;
    const ROOM: usize = 1024;

    /// Reads a piece of output, which may begin or end in the middle of a sequence. Returns what was to be said in it.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut said = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if self.state == State::Text {
                let Some(escape) = bytes[i..].iter().position(|b| *b == 0x1B) else { break };
                self.state = State::Escape;
                i += escape + 1;
                continue;
            }
            let byte = bytes[i];
            i += 1;
            self.state = match (self.state, byte) {
                (State::Command, 0x07) | (State::CommandEscape, b'\\') => {
                    said.extend(message(&self.command));
                    State::Text
                }
                (State::Command, 0x1B) => State::CommandEscape,
                (State::Command, 0x18 | 0x1A) => State::Text,
                (State::Command, _) => {
                    if self.command.len() < Self::ROOM {
                        self.command.push(byte);
                    }
                    State::Command
                }
                (_, b']') => {
                    self.command.clear();
                    State::Command
                }
                (_, 0x1B) => State::Escape,
                _ => State::Text,
            };
        }
        said
    }
}

fn message(command: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(command);
    if let Some(said) = text.strip_prefix("9;") {
        // The progress of something, the folder and the like have this number as well, and one of their own after it.
        let rest = said.trim_start_matches(|c: char| c.is_ascii_digit());
        let digits = said.len() - rest.len();
        if (1..=2).contains(&digits) && (rest.is_empty() || rest.starts_with(';')) {
            return None;
        }
        return clean(said);
    }
    let parts: Vec<String> = text.strip_prefix("777;notify;")?.splitn(2, ';').filter_map(clean).collect();
    clean(&parts.join(": "))
}

/// One line without control characters, cut to what a notification shows; None when nothing is left.
pub fn clean(text: &str) -> Option<String> {
    let plain: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let plain = plain.trim();
    (!plain.is_empty()).then(|| cut(plain, Messages::LONGEST))
}

/// The first `most` characters of `text`, the last of them an ellipsis where it is cut.
pub fn cut(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    text.chars().take(most - 1).chain(['…']).collect()
}

/// Follows a program that stays in a terminal's foreground, an agent say, and says when it calls for the user: it asks by
/// itself, with a bell or a notification, or it has stopped after a while of work and waits.
#[derive(Clone, Copy, Debug, Default)]
pub struct CallWatch {
    /// The work under way: when its output began, and the last of it.
    work: Option<(Instant, Instant)>,
    /// Told since the user last looked.
    told: bool,
}

impl CallWatch {
    /// Quiet this long, it has stopped.
    pub const STOPPED: Duration = Duration::from_secs(5);

    /// It printed something, and it is not known yet whether it has stopped.
    pub fn is_open(&self) -> bool {
        self.work.is_some()
    }

    /// It printed something of its own.
    pub fn printed(&mut self, now: Instant) {
        self.work = Some((self.work.map_or(now, |(began, _)| began), now));
    }

    /// The user looks at the terminal, or types in it. If it has stopped by now, that is seen as well.
    pub fn saw(&mut self, now: Instant) {
        self.told = false;
        self.work = self.work.filter(|(_, last)| now.saturating_duration_since(*last) < Activity::QUIET);
    }

    /// The program is over: how it ended is another watch's.
    pub fn forget(&mut self) {
        self.work = None;
    }

    /// It asks for the user, who is not looking. True when that is to be told: once, until the user has looked or it has
    /// worked for a while again.
    pub fn called(&mut self) -> bool {
        if self.told && self.worked().is_none_or(|worked| worked < CommandWatch::LEAST) {
            return false;
        }
        (self.work, self.told) = (None, true);
        true
    }

    /// Asked now and then. How long it worked, once, when it has stopped with nobody looking; `waits`: it takes what is
    /// typed, which a build that is silent for a while does not.
    pub fn has_stopped(&mut self, waits: bool, now: Instant) -> Option<Duration> {
        let (_, last) = self.work?;
        if now.saturating_duration_since(last) < Self::STOPPED {
            return None;
        }
        let worked = self.worked().filter(|worked| waits && *worked >= CommandWatch::LEAST);
        self.work = None;
        self.told |= worked.is_some();
        worked
    }

    fn worked(&self) -> Option<Duration> {
        self.work.map(|(began, last)| last.saturating_duration_since(began))
    }
}

/// A shell's pseudo-terminal, whose output is also read for what programs ask to be said. The terminal itself drops that.
pub struct Listened<P> {
    pty: P,
    messages: Messages,
    say: Box<dyn FnMut(String) + Send>,
}

impl<P> Listened<P> {
    pub fn new(pty: P, say: impl FnMut(String) + Send + 'static) -> Listened<P> {
        Listened { pty, messages: Messages::default(), say: Box::new(say) }
    }
}

impl<P: EventedReadWrite> io::Read for Listened<P> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let n = self.pty.reader().read(into)?;
        for message in self.messages.read(&into[..n]) {
            (self.say)(message);
        }
        Ok(n)
    }
}

impl<P: EventedReadWrite> io::Write for Listened<P> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pty.writer().write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.pty.writer().flush()
    }
}

impl<P: EventedReadWrite> EventedReadWrite for Listened<P> {
    type Reader = Self;
    type Writer = Self;

    unsafe fn register(&mut self, poller: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        // The terminal keeps the pseudo-terminal, and takes it out of the poller before it goes, as without this one.
        unsafe { self.pty.register(poller, interest, mode) }
    }
    fn reregister(&mut self, poller: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.pty.reregister(poller, interest, mode)
    }
    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poller)
    }
    fn reader(&mut self) -> &mut Self {
        self
    }
    fn writer(&mut self) -> &mut Self {
        self
    }
}

impl<P: EventedPty> EventedPty for Listened<P> {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl<P: OnResize> OnResize for Listened<P> {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(pieces: &[&str]) -> Vec<String> {
        let mut reader = Messages::default();
        pieces.iter().flat_map(|piece| reader.read(piece.as_bytes())).collect()
    }

    #[test]
    fn what_programs_say() {
        assert_eq!(messages(&["\x1b]777;notify;Pi (shop);Ready for input\x07"]), ["Pi (shop): Ready for input"]);
        assert_eq!(messages(&["a\x1b]9;Claude is waiting; answer it\x1b\\b\x1b]9;再来\x07"]), ["Claude is waiting; answer it", "再来"]);
        assert_eq!(messages(&["\x1b]777;notify;;Done\x07\x1b]777;notify;Done\x07"]), ["Done", "Done"]);
        assert_eq!(messages(&["\x1b", "]9", ";Do", "ne\x1b", "\\"]), ["Done"], "in pieces");
        assert_eq!(messages(&["\x1b]9; one\ttwo\nthree \x07"]), ["one two three"]);
        let long = messages(&["\x1b]9;", &"很".repeat(900), "\x07\x1b]9;next\x07"]);
        assert_eq!(long, ["很".repeat(199) + "…", "next".to_string()]);
    }

    #[test]
    fn what_is_no_message() {
        // The progress pi reports, a folder, a title, a link, text for the clipboard, and commands that never end.
        let none: [&str; 0] = [];
        assert_eq!(messages(&["\x1b]9;4;3\x07\x1b]9;4;0\x07\x1b]9;9;C:\\\x07\x1b]9;12\x07\x1b]0;9;Done\x07\x1b]8;;https://example.com\x1b\\"]), none);
        assert_eq!(messages(&["\x1b]52;c;OTtEb25l\x07\x1b]99;i=1:d=0;Pi\x1b\\\x1b]777;precmd\x07\x1b]9;\x07\x1b]777;notify;;\x07"]), none);
        assert_eq!(messages(&["\x1b]9;cut\x18\x07\x1b]9;short\x1b[1mbold\x07"]), none);
        assert_eq!(messages(&["\x1b]9;cut\x1b]9;whole\x07"]), ["whole"]);
        assert_eq!(messages(&["\x1b]9;120 tests passed\x07\x1b]9;404;gone\x07"]), ["120 tests passed", "404;gone"]);
    }

    /// A clock that starts at zero, and output from one second to another, ten times a second.
    struct Clock(Instant);

    impl Clock {
        fn at(&self, seconds: f64) -> Instant {
            self.0 + Duration::from_secs_f64(seconds)
        }
        fn work(&self, watch: &mut CallWatch, from: u32, to: u32) {
            for tick in from * 10..=to * 10 {
                watch.printed(self.at(f64::from(tick) / 10.0));
            }
        }
    }

    #[test]
    fn an_agent_that_stops_is_told_once() {
        let (clock, mut watch) = (Clock(Instant::now()), CallWatch::default());
        let stopped = |watch: &mut CallWatch, waits, at: u32| watch.has_stopped(waits, clock.at(f64::from(at))).map(|d| d.as_secs_f64().round() as u64);
        assert_eq!(stopped(&mut watch, true, 100), None, "nothing yet");
        clock.work(&mut watch, 100, 130);
        assert_eq!(stopped(&mut watch, true, 133), None, "it may go on");
        assert_eq!(stopped(&mut watch, true, 136), Some(30));
        assert!(!watch.is_open());
        assert_eq!(stopped(&mut watch, true, 139), None);
        assert!(!watch.called(), "that it waits is told");
        // It goes on by itself, and stops again.
        clock.work(&mut watch, 200, 212);
        assert_eq!(stopped(&mut watch, true, 218), Some(12));
        // Too short to be worth it, and a build that is silent for a while.
        clock.work(&mut watch, 300, 309);
        assert_eq!(stopped(&mut watch, true, 315), None);
        clock.work(&mut watch, 400, 430);
        assert_eq!(stopped(&mut watch, false, 436), None);
        assert_eq!(stopped(&mut watch, true, 440), None);
        // Over before it stopped: that is told as a command's end.
        clock.work(&mut watch, 500, 530);
        watch.forget();
        assert_eq!(stopped(&mut watch, true, 540), None);
    }

    #[test]
    fn what_the_user_saw_is_not() {
        let (clock, mut watch) = (Clock(Instant::now()), CallWatch::default());
        clock.work(&mut watch, 0, 30);
        watch.saw(clock.at(33.0));
        assert_eq!(watch.has_stopped(true, clock.at(36.0)), None, "it had stopped by then");
        clock.work(&mut watch, 100, 120);
        watch.saw(clock.at(121.0));
        clock.work(&mut watch, 121, 125);
        assert!(watch.has_stopped(true, clock.at(131.0)).is_some(), "it went on");
    }

    #[test]
    fn a_bell_is_told_once_until_the_user_has_looked() {
        let (clock, mut watch) = (Clock(Instant::now()), CallWatch::default());
        assert!(watch.called(), "from the start");
        assert!(!watch.called());
        watch.saw(clock.at(10.0));
        clock.work(&mut watch, 11, 40);
        assert!(watch.called());
        watch.printed(clock.at(40.1));
        assert_eq!(watch.has_stopped(true, clock.at(50.0)), None, "one for the bell and the silence after it");
        assert!(!watch.called(), "asked again a while later");
        clock.work(&mut watch, 60, 75);
        assert!(watch.called(), "after more work");
    }
}
