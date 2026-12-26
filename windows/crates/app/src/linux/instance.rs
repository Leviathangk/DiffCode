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

/// What a launch tells the DiffCode that has its window.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// The desktop's startup notification (Wayland's activation token, or X11's startup id): the window it brings
    /// forward is let to take the focus.
    pub startup: Option<String>,
    /// For the main window: a folder with no repository, to say so of, or what another window has it show.
    pub paths: Vec<PathBuf>,
}

impl Message {
    /// The launch's own message: its startup notification, which GTK would otherwise have used.
    pub fn new(paths: Vec<PathBuf>) -> Message {
        let startup = diffcode_ui::platform::ACTIVATION_TOKEN.iter().find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
        Message { startup, paths }
    }

    /// The parts with a zero byte before each path, which no path has in it.
    fn encode(&self) -> Vec<u8> {
        let mut out = self.startup.clone().unwrap_or_default().into_bytes();
        for path in &self.paths {
            out.push(0);
            out.extend_from_slice(path.as_os_str().as_bytes());
        }
        out
    }

    fn decode(bytes: Vec<u8>) -> Message {
        let mut parts = bytes.split(|b| *b == 0);
        let startup = parts.next().map(|s| String::from_utf8_lossy(s).into_owned()).filter(|s| !s.is_empty());
        let paths = parts.filter(|p| !p.is_empty()).map(|p| PathBuf::from(std::ffi::OsString::from_vec(p.to_vec()))).collect();
        Message { startup, paths }
    }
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
            Message { startup: None, paths: vec![] },
            Message { startup: Some("gnome-shell/DiffCode/1234-0-host_TIME5678".into()), paths: vec![] },
            Message { startup: None, paths: vec!["/home/me/work/notes".into()] },
            Message { startup: Some("token".into()), paths: vec![PathBuf::from(std::ffi::OsString::from_vec(b"/tmp/a\tb\n\xff".to_vec()))] },
            Message { startup: None, paths: vec!["/home/me/work/shop".into(), "/home/me/work/site".into()] },
        ] {
            assert_eq!(Message::decode(message.encode()), message);
        }
    }

    /// A second launch for a window hands its message over and ends; once the window is gone, the next takes it.
    #[test]
    fn a_second_launch_hands_over() {
        let dir = tempfile::tempdir().unwrap();
        let first = Instance::take_in(dir.path(), "main", false, &Message { startup: None, paths: vec![] }).unwrap();
        let message = Message { startup: Some("token".into()), paths: vec!["/home/me/notes".into()] };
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
