//! Repositories on other computers (#13), reached with the system's `ssh` and the user's keys, agent and
//! `~/.ssh/config`. Each computer gets a few long-lived ssh connections, each running a POSIX shell that DiffCode sends
//! commands to: a refresh costs a round trip per command rather than an ssh handshake (the ssh that comes with Windows
//! cannot share one connection between several runs, so this works the same everywhere). A command's output comes back
//! framed by its length, so file contents arrive byte for byte. The conversation is the same as the Mac's.
//!
//! Such a repository's folder is kept as `ssh://me@server:2222/srv/app` in a `PathBuf`: the code that joins paths
//! keeps working, and `location` tells it apart from a folder on this computer (`Path::join` on Windows puts a
//! backslash in; it is read as a slash).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::lang::l;
use crate::lf;

/// A computer as the user names it: an alias from `~/.ssh/config`, `server`, `me@server`, `server:2222`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub user: Option<String>,
    pub host: String,
    pub port: Option<u16>,
}

/// Letters, digits, `.`, `_`, `-`; not starting with a dash (ssh would take it as an option).
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl Target {
    /// None for anything ssh would not take as a destination.
    pub fn parse(text: &str) -> Option<Target> {
        let mut rest = text.trim();
        if rest.len() >= 6 && rest[..6].eq_ignore_ascii_case("ssh://") {
            rest = &rest[6..];
        }
        let rest = rest.trim_end_matches('/');
        let (user, rest) = match rest.rfind('@') {
            Some(at) => (Some(&rest[..at]), &rest[at + 1..]),
            None => (None, rest),
        };
        let (host, port) = match rest.rfind(':') {
            Some(colon) => {
                let port: u16 = rest[colon + 1..].parse().ok().filter(|p| *p > 0)?;
                (&rest[..colon], Some(port))
            }
            None => (rest, None),
        };
        if !is_name(host) || !user.is_none_or(is_name) {
            return None;
        }
        Some(Target { user: user.map(str::to_string), host: host.to_string(), port })
    }

    /// "me@server", "server": what ssh is given as the destination.
    pub fn destination(&self) -> String {
        match &self.user {
            Some(user) => format!("{user}@{}", self.host),
            None => self.host.clone(),
        }
    }

    /// "me@server:2222", "server".
    pub fn label(&self) -> String {
        match self.port {
            Some(port) => format!("{}:{port}", self.destination()),
            None => self.destination(),
        }
    }

    /// ssh's arguments naming this computer, the destination last.
    pub fn arguments(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(port) = self.port {
            args.push("-p".to_string());
            args.push(port.to_string());
        }
        args.push(self.destination());
        args
    }
}

/// A folder on another computer, as DiffCode keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub target: Target,
    /// Absolute, with forward slashes: `/srv/app`.
    pub path: String,
}

impl Location {
    /// The folder as a path of DiffCode's: `ssh://me@server:2222/srv/app`.
    pub fn to_path(&self) -> PathBuf {
        PathBuf::from(format!("ssh://{}{}", self.target.label(), self.path))
    }

    /// `path` (absolute, from git there) on the same computer.
    pub fn sibling(&self, path: &str) -> PathBuf {
        Location { target: self.target.clone(), path: path.to_string() }.to_path()
    }

    /// "me@server:/srv/app", or the whole address when there is a port: what a person reads.
    pub fn display(&self) -> String {
        match self.target.port {
            Some(_) => format!("ssh://{}{}", self.target.label(), self.path),
            None => format!("{}:{}", self.target.destination(), self.path),
        }
    }
}

/// The folder on another computer `path` stands for, if it is one.
pub fn location(path: &Path) -> Option<Location> {
    let text = path.to_string_lossy();
    if text.len() < 6 || !text[..4].eq_ignore_ascii_case("ssh:") {
        return None;
    }
    // `ssh://`, or `ssh:\` after Windows' path code tidied it.
    let rest = text[4..].trim_start_matches(['/', '\\']);
    let split = rest.find(['/', '\\']).unwrap_or(rest.len());
    let target = Target::parse(&rest[..split])?;
    let mut inside = rest[split..].replace('\\', "/");
    while inside.len() > 1 && inside.ends_with('/') {
        inside.pop();
    }
    if inside.is_empty() {
        inside.push('/');
    }
    Some(Location { target, path: inside })
}

pub fn is_remote(path: &Path) -> bool {
    location(path).is_some()
}

/// "me@server:/srv/app" for a folder on another computer, the path itself for one here.
pub fn display(path: &Path) -> String {
    match location(path) {
        Some(at) => at.display(),
        None => path.display().to_string(),
    }
}

/// A folder on another computer as typed: `me@server:/srv/app`, `server:~/app` and `server:app` (from the home
/// folder, as scp takes them), or `ssh://me@server:2222/srv/app` (the only way to give a port).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub target: Target,
    /// Absolute, or from the home folder when `from_home` (empty for the home folder itself).
    pub path: String,
    pub from_home: bool,
}

impl Typed {
    pub fn parse(text: &str) -> Option<Typed> {
        let line = text.trim();
        let (host_part, mut path_part) = if line.len() >= 6 && line[..6].eq_ignore_ascii_case("ssh://") {
            let rest = &line[6..];
            let slash = rest.find('/').unwrap_or(rest.len());
            let mut path = rest[slash..].to_string();
            // `ssh://server/~/app` names a folder in the home folder.
            if path.starts_with("/~") {
                path.remove(0);
            }
            (rest[..slash].to_string(), path)
        } else {
            // `[user@]host:path`: neither the user nor the computer has a colon in its name (the path may hold `@`).
            let colon = line.find(':')?;
            (line[..colon].to_string(), line[colon + 1..].to_string())
        };
        let target = Target::parse(&host_part)?;
        if path_part.contains('\0') {
            return None;
        }
        while path_part.len() > 1 && path_part.ends_with('/') {
            path_part.pop();
        }
        if path_part.starts_with('/') {
            return Some(Typed { target, path: path_part, from_home: false });
        }
        let relative = if path_part == "~" {
            String::new()
        } else if let Some(rest) = path_part.strip_prefix("~/") {
            rest.to_string()
        } else {
            path_part
        };
        if relative.starts_with('~') {
            return None;
        }
        Some(Typed { target, path: relative, from_home: true })
    }

    /// The folder as a shell word there (the home folder is the shell's to know).
    pub fn shell_word(&self) -> String {
        if !self.from_home {
            quote(&self.path)
        } else if self.path.is_empty() {
            "\"$HOME\"".to_string()
        } else {
            format!("\"$HOME\"/{}", quote(&self.path))
        }
    }

    /// "me@server:/srv/app", "server:~/app".
    pub fn label(&self) -> String {
        let path = if !self.from_home {
            self.path.clone()
        } else if self.path.is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", self.path)
        };
        format!("{}:{path}", self.target.label())
    }
}

/// `text` as one word for the shell, whatever it holds.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// What the remote side said: its exit status and both outputs.
#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub status: i32,
    pub output: Vec<u8>,
    pub error: Vec<u8>,
}

impl Reply {
    pub fn error_text(&self) -> String {
        String::from_utf8_lossy(&self.error).trim().to_string()
    }

    pub fn output_text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The key or the server refused: retried only when asked, so a server that bans after failed logins does not.
    Authentication,
    /// The server is not in known_hosts, or its key changed.
    HostKey,
    /// No route, no answer, a dropped connection: worth trying again by itself a while later.
    Network,
    /// No shell or git that works there.
    Remote,
}

/// Why a computer could not be reached or stopped answering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub target: Target,
    pub detail: String,
}

impl Error {
    pub fn message(&self) -> String {
        let host = self.target.label();
        let detail = &self.detail;
        match self.kind {
            Kind::Authentication => lf!(
                "Could not log in to {host}: DiffCode uses your SSH keys and agent (no passwords). {detail}",
                "无法登录 {host}：DiffCode 使用你的 SSH 密钥和 agent 登录（不支持密码）。{detail}"
            ),
            Kind::HostKey => {
                let destination = self.target.destination();
                lf!(
                    "{host} is not a known host yet, or its key changed. Connect once in a terminal (ssh {destination}) and check its key. {detail}",
                    "{host} 还不是已知主机，或者它的密钥变了。请先在终端里连一次（ssh {destination}），确认它的密钥。{detail}"
                )
            }
            Kind::Network => lf!("Could not reach {host}. {detail}", "无法连接 {host}。{detail}"),
            Kind::Remote => lf!("{host}: {detail}", "{host}：{detail}"),
        }
        .trim()
        .to_string()
    }

    /// Sorts what ssh printed when it gave up.
    pub fn classify(message: &str, target: &Target) -> Error {
        let lines: Vec<&str> = message
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("@@") && !l.starts_with("Warning:"))
            .collect();
        let detail = lines[lines.len().saturating_sub(2)..].join(" ");
        let lower = message.to_lowercase();
        let kind = if lower.contains("host key verification failed")
            || lower.contains("remote host identification has changed")
            || lower.contains("no matching host key")
        {
            Kind::HostKey
        } else if lower.contains("permission denied")
            || lower.contains("too many authentication failures")
            || lower.contains("authentication failed")
        {
            Kind::Authentication
        } else {
            Kind::Network
        };
        Error { kind, target: target.clone(), detail }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for Error {}

// MARK: - Starting a connection

/// What starts a connection to a computer in place of ssh; None leaves that computer to ssh.
type Launcher = Arc<dyn Fn(&Target) -> Option<(PathBuf, Vec<String>)> + Send + Sync>;

fn launcher_slot() -> &'static Mutex<Option<Launcher>> {
    static SLOT: OnceLock<Mutex<Option<Launcher>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Puts a program of the tests' in the place of ssh (None: ssh again). Everything after the start is the same.
pub fn set_launcher(launcher: Option<Launcher>) {
    *launcher_slot().lock().unwrap() = launcher;
}

/// The system's ssh: the one Windows comes with (it talks to the Windows ssh-agent service), else the PATH's.
pub fn program() -> PathBuf {
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let builtin = PathBuf::from(root).join("System32").join("OpenSSH").join("ssh.exe");
            if builtin.is_file() {
                return builtin;
            }
        }
        return PathBuf::from("ssh.exe");
    }
    PathBuf::from("ssh")
}

/// `-F file` when `DIF_SSH_CONFIG` names an ssh configuration to use in place of `~/.ssh/config` (tests against a
/// server of their own, leaving the user's files alone).
pub fn config_arguments() -> Vec<String> {
    match std::env::var("DIF_SSH_CONFIG") {
        Ok(file) if !file.is_empty() => vec!["-F".to_string(), file],
        _ => Vec::new(),
    }
}

fn launch(target: &Target) -> (PathBuf, Vec<String>) {
    let custom = launcher_slot().lock().unwrap().clone();
    if let Some(started) = custom.and_then(|launcher| launcher(target)) {
        return started;
    }
    let mut args = config_arguments();
    for option in ["BatchMode=yes", "ConnectTimeout=15", "ServerAliveInterval=10", "ServerAliveCountMax=3"] {
        args.push("-o".into());
        args.push(option.into());
    }
    args.insert(0, "-T".into());
    args.extend(target.arguments());
    args.push("exec /bin/sh".into());
    (program(), args)
}

/// The most connections one computer gets: commands run side by side up to this many.
pub const MAX_SESSIONS: usize = 3;

/// Sent first on every connection: git's settings, a folder of its own for the outputs (gone with the connection),
/// the PATH an interactive login shell has there (where git hooks find node and the like; given up after a few
/// seconds), and the helpers the commands use.
pub const PRELUDE: &str = r#"unset CDPATH
export LC_ALL=C GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat
__dc_d=$(mktemp -d "${TMPDIR:-/tmp}/diffcode.XXXXXX" 2>/dev/null || mktemp -d) || exit 97
trap 'rm -rf "$__dc_d"' EXIT
trap 'exit 1' HUP INT TERM PIPE
( "${SHELL:-/bin/sh}" -ilc 'printenv PATH' </dev/null >"$__dc_d/p" 2>/dev/null & __dc_k=$!; ( sleep 6; kill $__dc_k ) >/dev/null 2>&1 & wait $__dc_k ) >/dev/null 2>&1
__dc_p=$(tail -n 1 "$__dc_d/p" 2>/dev/null)
case $__dc_p in */*) PATH=$__dc_p; export PATH;; esac
if [ "$(printf eA== | base64 -d 2>/dev/null)" = x ]; then __dc_b='base64 -d'; else __dc_b='base64 -D'; fi
if stat -c %Y / >/dev/null 2>&1; then __dc_m='stat -c %Y'; else __dc_m='stat -f %m'; fi
__dc_end() { __dc_s=$?; printf '\n@@DC %s %s %s\n' "$__dc_s" "$(wc -c <"$__dc_d/o" | tr -d ' ')" "$(wc -c <"$__dc_d/e" | tr -d ' ')"; cat "$__dc_d/o" "$__dc_d/e"; }
printf '\n@@DC-READY\n'
"#;

/// One request: `command` (a shell command line) with `input` on its standard input, both outputs kept apart.
pub fn request(command: &str, input: Option<&[u8]>) -> String {
    let mut text = String::new();
    let mut source = "/dev/null";
    if let Some(input) = input {
        text.push_str("$__dc_b >\"$__dc_d/i\" <<'@@DC-INPUT'\n");
        text.push_str(&base64_lines(input));
        text.push_str("@@DC-INPUT\n");
        source = "\"$__dc_d/i\"";
    }
    text.push_str(&format!("( {command}\n) <{source} >\"$__dc_d/o\" 2>\"$__dc_d/e\"; __dc_end\n"));
    text
}

/// Base64 in lines of 76, each ending in a newline.
fn base64_lines(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() / 3 * 4 + data.len() / 57 + 8);
    for line in data.chunks(57) {
        for chunk in line.chunks(3) {
            let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            out.push(ALPHABET[(n >> 18) as usize & 63] as char);
            out.push(ALPHABET[(n >> 12) as usize & 63] as char);
            out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
            out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
        }
        out.push('\n');
    }
    out
}

/// A connection unused this long is not used again: it may have died with the network while the computer slept.
const STALE_AFTER: Duration = Duration::from_secs(60);

/// One ssh process and the shell it runs there. Used by one command at a time.
struct Session {
    target: Target,
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    pending: Vec<u8>,
    errors: Arc<Mutex<Vec<u8>>>,
    alive: bool,
    /// By the wall clock, which counts the time the computer slept.
    last_used: std::time::SystemTime,
}

impl Session {
    /// Starts ssh and waits until the shell there is ready, up to `timeout`.
    fn connect(target: &Target, timeout: Duration) -> Result<Session, Error> {
        let (program, args) = launch(target);
        let mut command = Command::new(&program);
        command.args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::git::hide_console(&mut command);
        let mut child = command.spawn().map_err(|e| {
            let program = program.display();
            Error { kind: Kind::Network, target: target.clone(), detail: lf!("Could not run ssh ({program}): {e}", "无法运行 ssh（{program}）：{e}") }
        })?;
        let errors = Arc::new(Mutex::new(Vec::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let sink = errors.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while let Ok(n) = stderr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut tail = sink.lock().unwrap();
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > 8192 {
                        let cut = tail.len() - 4096;
                        tail.drain(..cut);
                    }
                }
            });
        }
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let mut session = Session {
            target: target.clone(),
            child,
            stdin,
            stdout,
            pending: Vec::new(),
            errors,
            alive: true,
            last_used: std::time::SystemTime::now(),
        };
        // A login that never finishes (a prompt nobody sees, a shell profile that hangs) is given up.
        let (done, watched) = std::sync::mpsc::channel::<()>();
        let pid = session.child.id();
        let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gave_up = timed_out.clone();
        std::thread::spawn(move || {
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = watched.recv_timeout(timeout) {
                gave_up.store(true, std::sync::atomic::Ordering::SeqCst);
                crate::git::terminate(pid);
            }
        });
        let ready = session.send(PRELUDE).and_then(|_| loop {
            if session.read_line()? == "@@DC-READY" {
                break Ok(());
            }
        });
        let _ = done.send(());
        match ready {
            Ok(()) => Ok(session),
            Err(_) => {
                session.alive = false;
                let status = session.child.wait().ok().and_then(|s| s.code());
                // Its last words come a moment after the pipe closes.
                std::thread::sleep(Duration::from_millis(50));
                let said = String::from_utf8_lossy(&session.errors.lock().unwrap()).trim().to_string();
                if timed_out.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err(Error {
                        kind: Kind::Network,
                        target: target.clone(),
                        detail: format!("{} {said}", l("The login did not finish.", "登录没有完成。")),
                    });
                }
                // ssh's own failures (no connection, a refused login, an unknown host) end it with 255; any other
                // status is the shell's there.
                if status != Some(255) {
                    let detail = if said.is_empty() { l("The shell there did not start.", "那里的 shell 没有启动。") } else { said };
                    return Err(Error { kind: Kind::Remote, target: target.clone(), detail });
                }
                let said = if said.is_empty() { l("The connection closed.", "连接已断开。") } else { said };
                Err(Error::classify(&said, target))
            }
        }
    }

    /// Worth using for the next command: ssh is still running, and the connection was used lately.
    fn is_fresh(&mut self) -> bool {
        let recent = self.last_used.elapsed().is_ok_and(|idle| idle < STALE_AFTER);
        self.alive && recent && matches!(self.child.try_wait(), Ok(None))
    }

    fn send(&mut self, text: &str) -> std::io::Result<()> {
        self.stdin.write_all(text.as_bytes())?;
        self.stdin.flush()
    }

    fn fill(&mut self) -> std::io::Result<()> {
        let mut buf = [0u8; 65536];
        loop {
            match self.stdout.read(&mut buf) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    self.pending.extend_from_slice(&buf[..n]);
                    return Ok(());
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn read_line(&mut self) -> std::io::Result<String> {
        loop {
            if let Some(newline) = self.pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=newline).collect();
                return Ok(String::from_utf8_lossy(&line[..line.len() - 1]).trim_end_matches('\r').to_string());
            }
            self.fill()?;
        }
    }

    fn read_exact(&mut self, count: usize) -> std::io::Result<Vec<u8>> {
        while self.pending.len() < count {
            self.fill()?;
        }
        Ok(self.pending.drain(..count).collect())
    }

    /// Sends one request and reads its reply.
    fn execute(&mut self, request: &str) -> Result<Reply, Error> {
        let result = (|| -> std::io::Result<Option<Reply>> {
            self.send(request)?;
            let mut line = self.read_line()?;
            while !line.starts_with("@@DC ") {
                line = self.read_line()?;
            }
            let fields: Vec<&str> = line.split(' ').collect();
            let parsed = (fields.len() == 4)
                .then(|| Some((fields[1].parse::<i32>().ok()?, fields[2].parse::<usize>().ok()?, fields[3].parse::<usize>().ok()?)))
                .flatten();
            let Some((status, out, err)) = parsed else { return Ok(None) };
            let output = self.read_exact(out)?;
            let error = self.read_exact(err)?;
            Ok(Some(Reply { status, output, error }))
        })();
        self.last_used = std::time::SystemTime::now();
        match result {
            Ok(Some(reply)) => Ok(reply),
            Ok(None) => {
                self.close();
                Err(Error { kind: Kind::Remote, target: self.target.clone(), detail: l("Unexpected reply.", "无法理解的回复。") })
            }
            Err(_) => {
                self.close();
                let said = String::from_utf8_lossy(&self.errors.lock().unwrap()).trim().to_string();
                let said = if said.is_empty() { l("The connection closed.", "连接已断开。") } else { said };
                Err(Error::classify(&said, &self.target))
            }
        }
    }

    fn close(&mut self) {
        if !self.alive {
            return;
        }
        self.alive = false;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

// MARK: - The connections to one computer

#[derive(Default)]
struct PoolState {
    idle: Vec<Session>,
    /// Connections open or being opened.
    count: usize,
    connecting: bool,
    /// The last time a connection could not be made, and why: commands fail at once with it for a while, so a refresh
    /// every few seconds does not knock on the server's door again and again.
    failure: Option<(Error, Instant)>,
}

struct Connection {
    target: Target,
    state: Mutex<PoolState>,
    changed: Condvar,
}

fn registry() -> &'static Mutex<HashMap<Target, Arc<Connection>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<Target, Arc<Connection>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn connection(target: &Target) -> Arc<Connection> {
    registry()
        .lock()
        .unwrap()
        .entry(target.clone())
        .or_insert_with(|| Arc::new(Connection { target: target.clone(), state: Mutex::default(), changed: Condvar::new() }))
        .clone()
}

/// How long a failure stands before the next command tries again by itself. A refused login waits for the person.
fn pause_after(error: &Error) -> Option<Duration> {
    match error.kind {
        Kind::Authentication | Kind::HostKey => None,
        Kind::Network | Kind::Remote => Some(Duration::from_secs(20)),
    }
}

impl Connection {
    fn acquire(&self) -> Result<Session, Error> {
        // Closed once the lock is let go.
        let mut stale = Vec::new();
        let mut state = self.state.lock().unwrap();
        loop {
            // The one used last first: the others are left to go stale when fewer are needed.
            while let Some(mut session) = state.idle.pop() {
                if session.is_fresh() {
                    return Ok(session);
                }
                state.count -= 1;
                stale.push(session);
            }
            if let Some((error, at)) = &state.failure {
                if pause_after(error).is_none_or(|pause| at.elapsed() < pause) {
                    return Err(error.clone());
                }
            }
            if state.count < MAX_SESSIONS && !state.connecting {
                state.count += 1;
                state.connecting = true;
                drop(state);
                let result = Session::connect(&self.target, Duration::from_secs(45));
                state = self.state.lock().unwrap();
                state.connecting = false;
                match &result {
                    Ok(_) => state.failure = None,
                    Err(error) => {
                        state.count -= 1;
                        state.failure = Some((error.clone(), Instant::now()));
                    }
                }
                self.changed.notify_all();
                return result;
            }
            state = self.changed.wait(state).unwrap();
        }
    }

    fn release(&self, session: Session) {
        let mut state = self.state.lock().unwrap();
        if session.alive {
            state.idle.push(session);
        } else {
            state.count -= 1;
        }
        self.changed.notify_one();
    }

    fn run(&self, request: &str) -> Result<Reply, Error> {
        let mut session = self.acquire()?;
        let reply = session.execute(request);
        self.release(session);
        reply
    }
}

/// Runs `command` on the computer, in the shell of one of its connections. Blocks.
pub fn run(target: &Target, command: &str, input: Option<&[u8]>) -> Result<Reply, Error> {
    connection(target).run(&request(command, input))
}

/// `git <args>` in `directory` there, with `env` added to git's own. Blocks.
pub fn git(target: &Target, directory: &str, args: &[String], env: &[(String, String)], input: Option<&[u8]>) -> Result<Reply, Error> {
    let mut line = format!("cd -- {} && ", quote(directory));
    let mut env: Vec<&(String, String)> = env.iter().collect();
    env.sort();
    for (key, value) in env {
        if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            line.push_str(&format!("{key}={} ", quote(value)));
        }
    }
    line.push_str("git");
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    let reply = run(target, &line, input)?;
    if reply.status == 127 && reply.error_text().contains("git") {
        return Err(Error {
            kind: Kind::Remote,
            target: target.clone(),
            detail: l("git is not installed there, or not on the PATH.", "那里没有安装 git，或者它不在 PATH 里。"),
        });
    }
    Ok(reply)
}

/// Forgets that a computer could not be reached, so the next command tries again now (the person asked).
pub fn retry(target: &Target) {
    connection(target).state.lock().unwrap().failure = None;
}

/// Drops every idle connection, so the next command starts afresh (after the computer slept, say).
pub fn drop_all() {
    let all: Vec<Arc<Connection>> = registry().lock().unwrap().values().cloned().collect();
    for connection in all {
        let idle = {
            let mut state = connection.state.lock().unwrap();
            let idle = std::mem::take(&mut state.idle);
            state.count -= idle.len();
            idle
        };
        drop(idle);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[cfg(unix)]
    use std::sync::atomic::{AtomicBool, Ordering};

    /// While set, a computer whose name starts with "refused" refuses the login.
    #[cfg(unix)]
    static REFUSE: AtomicBool = AtomicBool::new(false);

    /// A local shell in the place of ssh for the computers the tests make up (`…stand-in…`), for every test of the
    /// crate that talks to "another computer" (one launcher for all of them, since tests run side by side). Any other
    /// computer is left to ssh.
    #[cfg(unix)]
    pub(crate) fn stand_in() {
        set_launcher(Some(Arc::new(|target: &Target| {
            if !target.host.contains("stand-in") {
                return None;
            }
            let script = if target.host.starts_with("refused") && REFUSE.load(Ordering::SeqCst) {
                "echo 'me@host: Permission denied (publickey).' >&2; exit 255"
            } else {
                "exec /bin/sh"
            };
            Some((PathBuf::from("/bin/sh"), vec!["-c".to_string(), script.to_string()]))
        })));
    }

    #[test]
    fn targets_are_read_as_ssh_takes_them() {
        let t = |user: Option<&str>, host: &str, port: Option<u16>| Target { user: user.map(str::to_string), host: host.into(), port };
        assert_eq!(Target::parse("server"), Some(t(None, "server", None)));
        assert_eq!(Target::parse(" me@build-01.example.com "), Some(t(Some("me"), "build-01.example.com", None)));
        assert_eq!(Target::parse("me@server:2222"), Some(t(Some("me"), "server", Some(2222))));
        assert_eq!(Target::parse("ssh://my_box:22/"), Some(t(None, "my_box", Some(22))));
        for bad in ["-oProxyCommand=x", "me@-x", "server:0", "two words", ""] {
            assert_eq!(Target::parse(bad), None, "{bad}");
        }
        assert_eq!(t(Some("me"), "server", Some(2222)).arguments(), ["-p", "2222", "me@server"]);
    }

    #[test]
    fn a_folder_there_is_kept_as_a_path_and_read_back() {
        let at = Location { target: Target::parse("me@server:2222").unwrap(), path: "/srv/my app".into() };
        let path = at.to_path();
        assert_eq!(path, PathBuf::from("ssh://me@server:2222/srv/my app"));
        assert_eq!(location(&path), Some(at.clone()));
        // Joined as any path is, with a backslash on Windows: still the same folder there.
        assert_eq!(location(&path.join("src").join("a b.txt")).unwrap().path, "/srv/my app/src/a b.txt");
        assert_eq!(location(Path::new("ssh:\\me@server:2222\\srv\\my app")).unwrap(), at);
        assert_eq!(at.display(), "ssh://me@server:2222/srv/my app");
        assert_eq!(display(&Location { target: Target::parse("server").unwrap(), path: "/srv/app".into() }.to_path()), "server:/srv/app");
        assert_eq!(location(Path::new("/srv/app")), None);
        assert_eq!(location(Path::new("sshfs/app")), None);
        assert_eq!(at.sibling("/srv/other").to_string_lossy(), "ssh://me@server:2222/srv/other");
    }

    #[test]
    fn what_the_user_types_names_a_computer_and_a_folder() {
        let typed = Typed::parse("me@server:/srv/app/").unwrap();
        assert_eq!((typed.target.label(), typed.path.as_str(), typed.from_home), ("me@server".into(), "/srv/app", false));
        let home = Typed::parse("server:~/code/app").unwrap();
        assert_eq!((home.path.as_str(), home.from_home, home.shell_word()), ("code/app", true, "\"$HOME\"/'code/app'".to_string()));
        assert_eq!(Typed::parse("server:").unwrap().shell_word(), "\"$HOME\"");
        let port = Typed::parse("ssh://me@server:2222/srv/app").unwrap();
        assert_eq!((port.target.port, port.path.as_str()), (Some(2222), "/srv/app"));
        assert_eq!(Typed::parse("ssh://server/~/app").unwrap().label(), "server:~/app");
        let at = Typed::parse("me@server:/srv/node_modules/@types").unwrap();
        assert_eq!((at.target.label(), at.path.as_str()), ("me@server".into(), "/srv/node_modules/@types"));
        assert_eq!(Typed::parse("server"), None);
        assert_eq!(Typed::parse("server:~other/app"), None);
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64_lines(b""), "");
        assert_eq!(base64_lines(b"x"), "eA==\n");
        assert_eq!(base64_lines(b"hello!"), "aGVsbG8h\n");
        assert_eq!(base64_lines(&[0xFF, 0, 0x10, 0x80]), "/wAQgA==\n");
        assert_eq!(base64_lines(&[0u8; 58]).lines().map(str::len).collect::<Vec<_>>(), [76, 4]);
    }

    #[cfg(unix)]
    #[test]
    fn replies_come_back_byte_for_byte_with_status_errors_and_input() {
        stand_in();
        let target = Target::parse("test@stand-in-replies").unwrap();
        let binary = run(&target, "printf 'a\\000b\\n\\377'", None).unwrap();
        assert_eq!((binary.status, binary.output), (0, vec![b'a', 0, b'b', b'\n', 0xFF]));
        let failed = run(&target, "echo oops >&2; exit 3", None).unwrap();
        assert_eq!((failed.status, failed.error_text().as_str()), (3, "oops"));
        let tricky = run(&target, "printf '\\n@@DC 0 5 0\\nhello'", None).unwrap();
        assert_eq!(tricky.output_text(), "\n@@DC 0 5 0\nhello");
        let mut input: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        input.extend_from_slice(b"@@DC-INPUT\n");
        assert_eq!(run(&target, "cat", Some(&input)).unwrap().output, input);
        let word = "it's \"quoted\"\nand $HOME `x`";
        assert_eq!(run(&target, &format!("printf '%s' {}", quote(word)), None).unwrap().output_text(), word);
        // Side by side, on a few connections.
        let handles: Vec<_> = (0..9)
            .map(|i| {
                let target = target.clone();
                std::thread::spawn(move || run(&target, &format!("sleep 0.1; echo {i}"), None).unwrap().output_text())
            })
            .collect();
        let mut got: Vec<String> = handles.into_iter().map(|h| h.join().unwrap().trim().to_string()).collect();
        got.sort();
        assert_eq!(got, (0..9).map(|i| i.to_string()).collect::<Vec<_>>());
        // The shell there ends, as when the network goes away: the next command connects again.
        let _ = run(&target, "kill -9 $$", None);
        assert_eq!(run(&target, "echo again", None).unwrap().output_text(), "again\n");
        // A connection that ended while nothing ran on it is not used: no command fails for it.
        let pid = run(&target, "echo $$", None).unwrap().output_text().trim().to_string();
        std::process::Command::new("kill").args(["-9", &pid]).status().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(run(&target, "echo fresh", None).unwrap().output_text(), "fresh\n");
        drop_all();
        assert_eq!(run(&target, "echo fine", None).unwrap().output_text(), "fine\n");
    }

    /// A repository "on another computer" (a folder here, reached through the stand-in): what DiffCode does with one.
    #[cfg(unix)]
    #[test]
    fn a_repository_there_works_like_one_here() {
        use crate::commit::{ChangeLine, PartialFile};
        use crate::git::ChangeKind;
        stand_in();
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().canonicalize().unwrap();
        let git = |args: &[&str]| crate::git::cmd(&local, args.iter().copied()).run_string().unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test Author"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["config", "core.autocrlf", "false"]);
        std::fs::create_dir_all(local.join("src")).unwrap();
        std::fs::write(local.join("src/a b.txt"), "one\ntwo\nthree\nfive\nsix\nseven\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        std::fs::write(local.join("src/a b.txt"), "one\nTWO\nthree\nfive\nsix\nseven\neight\n").unwrap();
        std::fs::write(local.join("new.txt"), "x\ny\n").unwrap();

        let target = Target::parse("test@stand-in-git").unwrap();
        let root = Location { target, path: local.to_string_lossy().into_owned() }.to_path();
        // From a folder inside it: the repository's own address, and nothing looked for inside it.
        assert_eq!(crate::git::repository_root(&root.join("src")), Some(root.clone()));
        assert_eq!(crate::git::repositories_for(&root.join("src"), 3), vec![root.clone()]);
        let git_directory = crate::remote::git_directory(&root).unwrap();
        assert_eq!(location(&git_directory).unwrap().path, format!("{}/.git", local.display()));

        let status = crate::git::status(&root, Some(&git_directory)).unwrap();
        let change = |path: &str| status.changes.iter().find(|c| c.path == path).unwrap().clone();
        assert_eq!((change("src/a b.txt").additions, change("src/a b.txt").deletions), (Some(2), Some(1)));
        assert_eq!((change("new.txt").kind, change("new.txt").additions), (ChangeKind::Untracked, Some(2)));
        assert!(crate::host::remote_stamp(&root, "new.txt").is_some());
        assert_eq!(status.operation, None);

        // The diff is made here from what is there, and cannot be edited yet.
        let doc = crate::diff::load(&crate::diff::DiffRequest {
            root: root.clone(),
            path: "src/a b.txt".into(),
            old_path: None,
            kind: Some(ChangeKind::Modified),
            source: crate::diff::Source::Worktree { base: "HEAD".into() },
            ignore_whitespace: false,
            index_version: None,
        });
        assert_eq!(doc.hunks().len(), 2);
        assert!(doc.editing.as_ref().unwrap().read_only_reason.is_some());

        // A whole file, then part of another: the scratch files are made there.
        crate::commit::commit("Add new", &[change("new.txt")], false, &root).unwrap();
        assert_eq!(git(&["log", "-1", "--format=%s"]), "Add new\n");
        let excluded = [ChangeLine { removed: false, line: 6, text: "eight".into() }].into_iter().collect();
        let partial = PartialFile { change: change("src/a b.txt"), excluded };
        crate::commit::commit_partial("Part", &[], &[partial], false, &root).unwrap();
        assert_eq!(git(&["show", "HEAD:src/a b.txt"]), "one\nTWO\nthree\nfive\nsix\nseven\n");
        assert_eq!(git(&["diff", "--numstat"]), "1\t0\tsrc/a b.txt\n");
        let mut streamed = Vec::new();
        crate::git::cmd(&root, ["log", "--format=%s"]).stream(|chunk| {
            streamed.extend_from_slice(chunk);
            true
        })
        .unwrap();
        assert_eq!(String::from_utf8(streamed).unwrap(), "Part\nAdd new\nfirst\n");

        // New files of a comparison with the working tree are counted there too.
        std::fs::write(local.join("later.txt"), "1\n2\n3\n").unwrap();
        let compared = crate::history::compare_files("HEAD~2", None, &root).unwrap();
        let later = compared.iter().find(|c| c.path == "later.txt").unwrap();
        assert_eq!((later.kind, later.additions), (ChangeKind::Untracked, Some(3)));

        // A merge that stopped, by git's marker files.
        std::fs::write(local.join(".git/MERGE_HEAD"), "0000000000000000000000000000000000000000\n").unwrap();
        std::fs::write(local.join(".git/MERGE_MSG"), "Merge branch 'x'\n# Conflicts:\n").unwrap();
        assert_eq!(crate::remote::operation(&git_directory), Some(crate::remote::RepoOperation::Merge));
        assert_eq!(crate::remote::prepared_message(&git_directory).as_deref(), Some("Merge branch 'x'"));
    }

    /// A failure there reads as git's own, as for a repository here.
    #[cfg(unix)]
    #[test]
    fn git_failures_there_carry_git_s_words() {
        stand_in();
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().canonicalize().unwrap();
        let root = Location { target: Target::parse("test@stand-in-failures").unwrap(), path: local.to_string_lossy().into_owned() }.to_path();
        assert_eq!(crate::git::repository_root(&root), None);
        match crate::git::run(&root, ["rev-parse", "--show-toplevel"]) {
            Err(crate::git::Error::Failed { status, message }) => {
                assert_eq!(status, 128);
                assert!(message.contains("not a git repository"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        let missing = Location { target: Target::parse("test@stand-in-failures").unwrap(), path: local.join("gone").to_string_lossy().into_owned() }.to_path();
        assert!(crate::git::run(&missing, ["status"]).is_err());
    }

    /// Against a real ssh server, when one is named, as the Mac's tests do: `DIF_SSH_TEST_HOST` (with `DIF_SSH_CONFIG`
    /// for a configuration of the test's own), where a repository is made for the test and removed afterwards; and
    /// `DIF_SSH_TEST_UNKNOWN_HOST` / `DIF_SSH_TEST_REFUSED_HOST` for a computer whose key is not known, and one that
    /// refuses the key. On any system: from Windows, the server can be a distro in WSL.
    #[test]
    fn against_a_real_server_when_one_is_named() {
        use crate::git::ChangeKind;
        let Ok(host) = std::env::var("DIF_SSH_TEST_HOST") else { return };
        let target = Target::parse(&host).unwrap();
        let make = "d=$(mktemp -d \"${TMPDIR:-/tmp}/diffcode-test.XXXXXX\") && cd \"$d\" && git init -q -b main \
                    && git config user.email test@example.com && git config user.name 'Test Author' \
                    && git config commit.gpgsign false && printf 'one\\n' >a.txt && pwd -P";
        let made = run(&target, make, None).unwrap();
        assert_eq!(made.status, 0, "{}", made.error_text());
        let path = made.output_text().trim().to_string();
        let there = |command: &str| run(&target, &format!("cd -- {} && {command}", quote(&path)), None).unwrap().output_text();
        let root = Location { target: target.clone(), path: path.clone() }.to_path();

        let status = crate::git::status(&root, None).unwrap();
        assert_eq!(status.changes.len(), 1);
        crate::commit::commit("Over ssh", &status.changes, false, &root).unwrap();
        assert_eq!(there("git log -1 --format=%s"), "Over ssh\n");
        there("printf 'one\\ntwo\\n' >a.txt");
        let status = crate::git::status(&root, None).unwrap();
        assert_eq!((status.changes[0].additions, status.changes[0].deletions), (Some(1), Some(0)));
        let doc = crate::diff::load(&crate::diff::DiffRequest {
            root: root.clone(),
            path: "a.txt".into(),
            old_path: None,
            kind: Some(ChangeKind::Modified),
            source: crate::diff::Source::Worktree { base: "HEAD".into() },
            ignore_whitespace: false,
            index_version: None,
        });
        assert_eq!(doc.hunks().len(), 1);
        assert!(doc.editing.as_ref().unwrap().read_only_reason.is_some());
        let _ = run(&target, &format!("rm -rf -- {}", quote(&path)), None);

        if let Ok(unknown) = std::env::var("DIF_SSH_TEST_UNKNOWN_HOST") {
            assert_eq!(run(&Target::parse(&unknown).unwrap(), "true", None).unwrap_err().kind, Kind::HostKey);
        }
        if let Ok(refused) = std::env::var("DIF_SSH_TEST_REFUSED_HOST") {
            assert_eq!(run(&Target::parse(&refused).unwrap(), "true", None).unwrap_err().kind, Kind::Authentication);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_refused_login_is_not_tried_again_until_asked() {
        stand_in();
        let target = Target::parse("refused-stand-in").unwrap();
        REFUSE.store(true, Ordering::SeqCst);
        let error = run(&target, "true", None).unwrap_err();
        assert_eq!(error.kind, Kind::Authentication);
        assert!(error.detail.contains("Permission denied"));
        REFUSE.store(false, Ordering::SeqCst);
        assert_eq!(run(&target, "true", None).unwrap_err().kind, Kind::Authentication);
        retry(&target);
        assert_eq!(run(&target, "echo ok", None).unwrap().output_text(), "ok\n");
    }
}
