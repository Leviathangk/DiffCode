//! One DiffCode for each window (#27): the main window, and one for each folder or file opened in a window of its own. A
//! launch for a window that is open already hands over to it through a socket in the user's runtime folder, and ends.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use diffcode_ui::app::terminal_request::{TerminalRequest, ARGUMENT};

/// What a launch tells the DiffCode that has its window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    /// The desktop's startup notification (Wayland's activation token, or X11's startup id): the window it brings
    /// forward is let to take the focus.
    pub startup: Option<String>,
    /// For the main window: a folder with no repository, to say so of, or what another window has it show.
    pub paths: Vec<PathBuf>,
    /// For the main window: a terminal to open (#226), which comes without paths.
    pub terminal: Option<TerminalRequest>,
}

impl Message {
    /// The launch's own message: its startup notification, which GTK would otherwise have used.
    pub fn new(paths: Vec<PathBuf>) -> Message {
        let startup = diffcode_ui::platform::ACTIVATION_TOKEN.iter().find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
        Message { startup, paths, terminal: None }
    }

    pub fn terminal(request: TerminalRequest) -> Message {
        Message { terminal: Some(request), ..Message::new(Vec::new()) }
    }

    /// The parts with a zero byte before each path, which no path has in it; for a terminal, before its mark and each of
    /// its parts.
    fn encode(&self) -> Vec<u8> {
        let mut out = self.startup.clone().unwrap_or_default().into_bytes();
        if let Some(terminal) = &self.terminal {
            for part in [ARGUMENT.to_string()].into_iter().chain(terminal.parts()) {
                out.push(0);
                out.extend_from_slice(part.as_bytes());
            }
            return out;
        }
        for path in &self.paths {
            out.push(0);
            out.extend_from_slice(path.as_os_str().as_bytes());
        }
        out
    }

    fn decode(bytes: Vec<u8>) -> Message {
        let mut parts = bytes.split(|b| *b == 0);
        let startup = parts.next().map(|s| String::from_utf8_lossy(s).into_owned()).filter(|s| !s.is_empty());
        let parts: Vec<&[u8]> = parts.collect();
        if let [first, parts @ ..] = &parts[..] {
            if *first == ARGUMENT.as_bytes() {
                let parts: Vec<String> = parts.iter().map(|p| String::from_utf8_lossy(p).into_owned()).collect();
                return Message { startup, paths: Vec::new(), terminal: TerminalRequest::from_parts(&parts) };
            }
        }
        let paths = parts.into_iter().filter(|p| !p.is_empty()).map(|p| PathBuf::from(std::ffi::OsString::from_vec(p.to_vec()))).collect();
        Message { startup, paths, terminal: None }
    }
}

/// Hands `message` to the DiffCode that has the window known as `name`; false when none has.
pub fn hand_over(name: &str, message: &Message) -> bool {
    runtime_dir().is_some_and(|dir| hand_over_in(&dir, name, message))
}

fn hand_over_in(dir: &Path, name: &str, message: &Message) -> bool {
    UnixStream::connect(dir.join(format!("{name}.socket"))).is_ok_and(|mut stream| stream.write_all(&message.encode()).is_ok())
}

/// A window's lock, held while DiffCode runs, and the socket later launches for it hand over through.
pub struct Instance {
    _lock: Option<File>,
    listener: Option<UnixListener>,
    socket: Option<PathBuf>,
}

impl Drop for Instance {
    fn drop(&mut self) {
        // Before the lock goes (with the process): the next DiffCode finds no socket of a window that is gone.
        if let Some(socket) = &self.socket {
            let _ = std::fs::remove_file(socket);
        }
    }
}

impl Instance {
    /// No lock and nobody to hand over to (the runtime folder cannot be used): every launch opens its window.
    fn alone() -> Instance {
        Instance { _lock: None, listener: None, socket: None }
    }

    /// Takes the window known as `name` (`main`, or a folder's), or hands `message` to the DiffCode that has it and
    /// returns `None`. `relaunch`: started by a DiffCode closing to restart, which this waits for instead.
    pub fn take(name: &str, relaunch: bool, message: &Message) -> Option<Instance> {
        match runtime_dir() {
            Some(dir) => Instance::take_in(&dir, name, relaunch, message),
            None => Some(Instance::alone()),
        }
    }

    fn take_in(dir: &Path, name: &str, relaunch: bool, message: &Message) -> Option<Instance> {
        let socket = dir.join(format!("{name}.socket"));
        let Ok(lock) = OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(dir.join(format!("{name}.lock")))
        else {
            return Some(Instance::alone());
        };
        let wait_until = Instant::now() + if relaunch { Duration::from_secs(15) } else { Duration::ZERO };
        loop {
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                // A socket left by a DiffCode that crashed answers nobody.
                let _ = std::fs::remove_file(&socket);
                let listener = UnixListener::bind(&socket).ok();
                let socket = listener.as_ref().map(|_| socket);
                return Some(Instance { _lock: Some(lock), listener, socket });
            }
            if Instant::now() >= wait_until {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Another DiffCode has the window; one still starting listens in a moment.
        let give_up = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(mut stream) = UnixStream::connect(&socket) {
                return match stream.write_all(&message.encode()) {
                    Ok(()) => None,
                    Err(_) => Some(Instance::alone()),
                };
            }
            if Instant::now() >= give_up {
                // It never listened: better a second window than none.
                return Some(Instance::alone());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Calls `received` on GTK's thread with each later launch's message, for as long as DiffCode runs.
    pub fn listen(&self, received: impl Fn(Message) + 'static) {
        let Some(listener) = self.listener.as_ref().and_then(|l| l.try_clone().ok()) else { return };
        let (tx, rx) = async_channel::unbounded::<Message>();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut bytes = Vec::new();
                if stream.read_to_end(&mut bytes).is_ok() && tx.send_blocking(Message::decode(bytes)).is_err() {
                    break;
                }
            }
        });
        gtk::glib::spawn_future_local(async move {
            while let Ok(message) = rx.recv().await {
                received(message);
            }
        });
    }
}

/// Where the locks and sockets are: `$XDG_RUNTIME_DIR/DiffCode`, else a folder of this user's alone in the temporary
/// folder. `None` when that is not this user's alone.
fn runtime_dir() -> Option<PathBuf> {
    let uid = unsafe { libc::getuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base).join("DiffCode"),
        None => std::env::temp_dir().join(format!("DiffCode-{uid}")),
    };
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    (meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0).then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message comes through whole: no notification, a notification, a folder with any bytes in its name, several.
    #[test]
    fn messages_round_trip() {
        for message in [
            Message::default(),
            Message { startup: Some("gnome-shell/DiffCode/1234-0-host_TIME5678".into()), paths: vec![], ..Default::default() },
            Message { startup: None, paths: vec!["/home/me/work/notes".into()], ..Default::default() },
            Message { startup: Some("token".into()), paths: vec![PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/a\tb\n\xff".to_vec()))], ..Default::default() },
            Message { startup: None, paths: vec!["/home/me/work/shop".into(), "/home/me/work/site".into()], ..Default::default() },
            Message { startup: Some("token".into()), terminal: Some(terminal(&["npm", "", "run", "a b"], true)), ..Default::default() },
            Message { terminal: Some(terminal(&["echo 'a\nb'; ls"], false)), ..Default::default() },
        ] {
            assert_eq!(Message::decode(message.encode()), message);
        }
    }

    fn terminal(words: &[&str], background: bool) -> TerminalRequest {
        let words = words.iter().map(|w| w.to_string()).collect();
        TerminalRequest { directory: std::env::temp_dir(), title: None, closes: true, background, words }
    }

    /// A terminal goes to the DiffCode that has the window, and to none where there is none (#226).
    #[test]
    fn a_terminal_is_handed_to_a_window_there_is() {
        let dir = tempfile::tempdir().unwrap();
        let message = Message { terminal: Some(terminal(&["ls"], true)), ..Default::default() };
        assert!(!hand_over_in(dir.path(), "main", &message));
        let first = Instance::take_in(dir.path(), "main", false, &Message::default()).unwrap();
        assert!(hand_over_in(dir.path(), "main", &message));
        let (mut stream, _) = first.listener.as_ref().unwrap().accept().unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(Message::decode(bytes), message);
        drop(first);
        assert!(!hand_over_in(dir.path(), "main", &message));
    }

    /// A second launch for a window hands its message over and ends; once the window is gone, the next takes it.
    #[test]
    fn a_second_launch_hands_over() {
        let dir = tempfile::tempdir().unwrap();
        let first = Instance::take_in(dir.path(), "main", false, &Message::default()).unwrap();
        let message = Message { startup: Some("token".into()), paths: vec!["/home/me/notes".into()], ..Default::default() };
        assert!(Instance::take_in(dir.path(), "main", false, &message).is_none());
        let (mut stream, _) = first.listener.as_ref().unwrap().accept().unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(Message::decode(bytes), message);
        // Another folder's window is another lock.
        assert!(Instance::take_in(dir.path(), "folder-1", false, &message).is_some_and(|i| i.listener.is_some()));
        drop(first);
        assert!(!dir.path().join("main.socket").exists());
        let next = Instance::take_in(dir.path(), "main", false, &message).unwrap();
        assert!(next.listener.is_some());
    }
}
