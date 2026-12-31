//! An AI tool the user runs on their own machine (#35): `claude -p`, `codex exec -`, `gemini`, `llm`… DiffCode keeps no
//! keys and talks to no service; it hands the command a prompt on standard input, in the repository, and reads what it
//! prints. The same command writes commit messages and, in a terminal, reviews commits.
//!
//! On Windows the command runs through `cmd.exe`, which finds what npm and the installers put on the PATH. On Linux,
//! and inside WSL for a repository there, it runs through `sh` with the PATH of the user's login shell, read once
//! (#25 on the Mac): tools put there by nvm and the like are on it, where a desktop session's own PATH misses them.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::change_digest::Changes;
use crate::git::{self, CancelToken};
use crate::lf;
use crate::withheld;
use crate::wsl;

/// Tools people are likely to have, and the command line that runs each on a prompt read from standard input.
/// dsh is DeepSeek's command line (#54): `headless -` answers the prompt on standard input and exits.
pub const KNOWN: &[(&str, &str)] =
    &[("claude", "claude -p"), ("codex", "codex exec -"), ("dsh", "dsh headless -"), ("gemini", "gemini"), ("llm", "llm")];

/// The most of a commit a review reads; past it the diff is cut, on a line, with a note.
pub const DIFF_LIMIT: usize = 120_000;

/// Where a commit to review is written for the terminal to hand to the command, under the repository's git directory.
pub const REVIEW_FILE: &str = "DIFFCODE_REVIEW.md";

/// The command lines of the `KNOWN` tools found in the folders of `path`, in the order they are listed.
pub fn installed(path: &std::ffi::OsStr) -> Vec<String> {
    let folders: Vec<std::path::PathBuf> = std::env::split_paths(path).collect();
    let names = |program: &str| -> Vec<String> {
        if cfg!(windows) {
            ["exe", "cmd", "bat"].iter().map(|ext| format!("{program}.{ext}")).collect()
        } else {
            vec![program.to_string()]
        }
    };
    KNOWN
        .iter()
        .filter(|(program, _)| folders.iter().any(|folder| names(program).iter().any(|name| is_executable(&folder.join(name)))))
        .map(|(_, command)| command.to_string())
        .collect()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The program a command line starts, for the menus: `claude -p` → "claude", `C:\…\codex.cmd exec -` → "codex".
pub fn name_of(command: &str) -> String {
    let first = command.split_whitespace().next().unwrap_or(command).trim_matches('"');
    let file = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let lower = file.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if lower.ends_with(ext) {
            return file[..file.len() - ext.len()].to_string();
        }
    }
    file.to_string()
}

/// How a generated commit message is written (Settings → Commit message format, #123).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MessageFormat {
    /// In the language and style of the repository's recent commits.
    #[default]
    Recent,
    /// Conventional Commits: `feat(login): remember the last account`.
    Conventional,
    /// The user's own requirements, a few lines of text.
    Custom(String),
}

/// The prompt for a commit message for `changes`, written as `format` says. Its language is that of `recent` (the
/// repository's last commit subjects) unless the user's requirements name one; with no commits yet, the app's.
pub fn message_prompt(changes: &Changes, recent: &[String], chinese: bool, format: &MessageFormat) -> String {
    let subjects: Vec<&str> = recent.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    let language = if chinese { "Chinese" } else { "English" };
    let mut lines = vec![
        "Write a git commit message for the changes below.".to_string(),
        "Reply with the commit message only: no introduction, no explanation, no code fences.".to_string(),
    ];
    let either = |none: String, some: &str| if subjects.is_empty() { none } else { some.to_string() };
    match format {
        MessageFormat::Recent => {
            lines.push(
                "Start with a summary line of at most 72 characters. If the change needs more explanation, add a blank line and a short body."
                    .to_string(),
            );
            lines.push(either(
                format!("Write it in {language}."),
                "Write it in the language and style of the repository's recent commit messages:",
            ));
        }
        MessageFormat::Conventional => {
            lines.push(
                "Follow the Conventional Commits specification. The first line is \"type: description\" or \"type(scope): description\", \
                 at most 72 characters, with type one of feat, fix, docs, style, refactor, perf, test, build, ci, chore, revert."
                    .to_string(),
            );
            lines.push(
                "Only for a change that breaks compatibility, put ! before the colon and explain it in a footer starting with \"BREAKING CHANGE: \"."
                    .to_string(),
            );
            lines.push("If the change needs more explanation, add a blank line and a short body.".to_string());
            lines.push(either(
                format!("Write the description and the body in {language}."),
                "Write the description and the body in the language of the repository's recent commit messages, \
                 but in the format above even where they are not:",
            ));
        }
        MessageFormat::Custom(requirements) => {
            lines.push("These requirements come before everything after them:".to_string());
            lines.push(requirements.trim().to_string());
            lines.push(String::new());
            lines.push(
                "Where they say nothing else, start with a summary line of at most 72 characters, and if the change needs more \
                 explanation, add a blank line and a short body."
                    .to_string(),
            );
            lines.push(either(
                format!("Where they name no language, write it in {language}."),
                "Where they say nothing else, write it in the language and style of the repository's recent commit messages:",
            ));
        }
    }
    lines.extend(subjects.iter().map(|s| format!("- {s}")));
    let digest = if changes.is_digest { DIGEST_NOTE } else { "" };
    format!("{}\n\n{digest}{}The changes:\n\n{}", lines.join("\n"), withheld_note(&changes.text), changes.text)
}

/// What a prompt says of a digest, so that it is read as one, and that a tool does not go and look for the rest.
const DIGEST_NOTE: &str = "There are too many changes to give them whole, so DiffCode shortened them: every file (A added, M changed, D deleted, \
     R renamed, C copied, S a submodule) with how many lines were added and removed, and under it the lines that say most, after @@ the \
     function they are in. This is all you need: run no commands and read no files. Describe the change as a whole, and do not mention that \
     anything was left out.\n\n";

/// What a prompt says of the gaps in a diff that `withheld::from_diff` took something out of; nothing without any.
fn withheld_note(diff: &str) -> &'static str {
    if !withheld::is_marked(diff) {
        return "";
    }
    "DiffCode took keys, passwords and the contents of lock files out of the text below. \"left out\" in square brackets marks \
     such a place: it is not part of the change, so do not mention it.\n\n"
}

/// The prompt for a review of a commit, whose `git show --stat --patch` is `commit`.
pub fn review_prompt(commit: &str, chinese: bool) -> String {
    format!(
        "Review this commit of the repository in the current directory. Point out bugs, risky or unclear changes and \
         anything missing, such as tests, most important first. Be specific: name the file and the line. Reply in {}.\n\n{}{}",
        if chinese { "Chinese" } else { "English" },
        withheld_note(commit),
        truncated(commit, DIFF_LIMIT)
    )
}

/// `text`, cut on a line once it is past `limit` bytes, saying how much was left out.
pub fn truncated(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let end = match text.as_bytes()[..limit].iter().rposition(|&b| b == b'\n') {
        Some(at) => at + 1,
        // No line break before the limit: cut inside the line, at the start of a character.
        None => (0..=limit).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0),
    };
    let left = text[end..].split('\n').count();
    format!("{}\n[… {left} more lines left out]\n", &text[..end])
}

/// What the command printed, as a commit message: without terminal colours, a code fence around it, or a
/// "Commit message:" heading; None when nothing is left.
pub fn message_from(output: &str) -> Option<String> {
    let mut text = without_escapes(output).replace("\r\n", "\n").trim().to_string();
    if text.starts_with("```") {
        let mut lines: Vec<&str> = text.split('\n').skip(1).collect();
        if lines.last().is_some_and(|l| l.trim() == "```") {
            lines.pop();
        }
        text = lines.join("\n").trim().to_string();
    }
    for heading in ["Commit message:", "commit message:", "提交说明：", "提交信息："] {
        if let Some(rest) = text.strip_prefix(heading) {
            text = rest.trim().to_string();
        }
    }
    (!text.is_empty()).then_some(text)
}

/// `text` without the sequences that colour a terminal or move about in it, one cut short at its end among them.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            // Parameters, then one final letter.
            while let Some(&p) = chars.peek() {
                chars.next();
                if p.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        plain.push(c);
    }
    plain
}

/// What a command has printed last while it runs (#169), for the commit box: its newest line.
#[derive(Clone, Default)]
pub struct Progress(Arc<Mutex<Option<String>>>);

impl Progress {
    pub fn line(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn show(&self, line: String) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(line);
    }
}

/// Finds the newest line in what a command prints, which comes in pieces.
#[derive(Default)]
struct NewestLine {
    /// The line that has not ended yet.
    open: Vec<u8>,
}

impl NewestLine {
    /// The most of a line that is looked at, and that is shown.
    const LOOKED: usize = 4096;
    const SHOWN: usize = 200;

    /// The newest line with something to read in it, now that `piece` has come; None when that brought none. A carriage
    /// return ends a line too: progress is often written over itself.
    fn after(&mut self, piece: &[u8]) -> Option<String> {
        let mut text = std::mem::take(&mut self.open);
        text.extend_from_slice(piece);
        let lines: Vec<&[u8]> = text.split(|b| matches!(b, b'\n' | b'\r')).collect();
        let last = lines.last().copied().unwrap_or_default();
        self.open = last[..last.len().min(Self::LOOKED)].to_vec();
        lines.iter().rev().find_map(|line| Self::readable(line))
    }

    /// `line` as text, without colours and Markdown's marks around it; None for a rule, a blank line or no text at all.
    fn readable(line: &[u8]) -> Option<String> {
        let text = String::from_utf8_lossy(&line[..line.len().min(Self::LOOKED)]);
        // Cut inside a character: the rest of it is still to come.
        let text = without_escapes(text.trim_end_matches('\u{fffd}'));
        let text: String = text.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        let text = text.trim_matches(|c: char| c == '*' || c == '#' || c.is_whitespace());
        (!text.contains('\u{fffd}') && text.contains(char::is_alphanumeric)).then(|| text.chars().take(Self::SHOWN).collect())
    }
}

/// Why the command gave no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    Cancelled,
    Failed {
        message: String,
        /// What the command wrote to standard error, for the dialog.
        output: String,
    },
}

impl RunError {
    fn failed(message: String) -> RunError {
        RunError::Failed { message, output: String::new() }
    }
}

/// Runs `command` in `dir` with `input` on its standard input and returns what it printed. Cancelling `cancel` stops
/// it, and everything it started, and returns at once. `progress` has its newest line meanwhile.
pub fn run(command: &str, input: &[u8], dir: &Path, cancel: &CancelToken, progress: &Progress) -> Result<String, RunError> {
    let mut c = runner(command, dir);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| {
        if wsl::location(dir).is_some() {
            RunError::failed(wsl::not_started(&e.to_string()))
        } else {
            RunError::failed(lf!("Could not run “{command}”: {e}", "无法运行“{command}”：{e}"))
        }
    })?;
    let pid = child.id();
    // Written and read on threads of their own: a command that prints before it has read all of a long prompt must
    // not wait on us, nor we on it.
    let data = input.to_vec();
    let mut stdin = child.stdin.take();
    std::thread::spawn(move || {
        if let Some(pipe) = stdin.as_mut() {
            let _ = pipe.write_all(&data);
        }
    });
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        let progress = progress.clone();
        std::thread::spawn(move || {
            let mut all = Vec::new();
            let Some(mut pipe) = pipe else { return all };
            let (mut newest, mut buffer) = (NewestLine::default(), vec![0; 65_536]);
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => return all,
                    Ok(count) => {
                        all.extend_from_slice(&buffer[..count]);
                        if let Some(line) = newest.after(&buffer[..count]) {
                            progress.show(line);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => return all,
                }
            }
        })
    };
    let out = reader(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = reader(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let status = loop {
        if cancel.is_cancelled() {
            stop_tree(pid);
            let _ = child.kill();
            // Not waiting for the readers: something it started could keep its output open for a while.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Err(RunError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(RunError::failed(e.to_string())),
        }
    };
    let printed = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let said = String::from_utf8_lossy(&err.join().unwrap_or_default()).trim().to_string();
    if status.success() {
        return Ok(printed);
    }
    let tool = name_of(command);
    let code = status.code().unwrap_or(-1);
    // 127 from sh, 9009 from cmd: no such program.
    let message = if code == 127 || code == 9009 {
        lf!("“{tool}” was not found.", "找不到“{tool}”。")
    } else {
        lf!("“{tool}” exited with status {code}.", "“{tool}”退出，状态码 {code}。")
    };
    Err(RunError::Failed { message, output: if said.is_empty() { printed } else { said } })
}

/// Where a command for the repository in `dir` runs: that folder, or the home folder for a repository on another
/// computer (#13), whose folder is not on this one.
fn working_folder(dir: &Path) -> std::path::PathBuf {
    if crate::ssh::is_remote(dir) { crate::util::home_dir() } else { dir.to_path_buf() }
}

/// The process that runs `command` in `dir`, as described at the top.
fn runner(command: &str, dir: &Path) -> Command {
    let mut c;
    if let Some(at) = wsl::location(dir) {
        c = Command::new("wsl.exe");
        c.args(["-d", &at.distro, "--cd", &at.linux, "--exec", "env", "NO_COLOR=1", "TERM=dumb"]);
        if let Some(path) = login_path(Some(&at.distro)) {
            c.arg(format!("PATH={path}"));
        }
        c.args(["sh", "-c", &shell_line(command)]);
    } else if cfg!(windows) {
        c = Command::new(std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into()));
        raw_command_line(&mut c, command);
        c.current_dir(working_folder(dir));
    } else {
        c = Command::new("/bin/sh");
        c.args(["-c", &shell_line(command)]).current_dir(working_folder(dir));
        if let Some(path) = login_path(None) {
            let own = std::env::var("PATH").unwrap_or_default();
            c.env("PATH", merge_paths(&[&path, &own]));
        }
    }
    c.env("NO_COLOR", "1").env("TERM", "dumb");
    own_group(&mut c);
    git::hide_console(&mut c);
    c
}

/// `cmd.exe /d /s /c "<command>"`, put on the command line as it is: cmd reads its own quotes, not the C runtime's.
#[cfg(windows)]
fn raw_command_line(c: &mut Command, command: &str) {
    use std::os::windows::process::CommandExt;
    c.raw_arg(format!("/d /s /c \"{command}\""));
}

#[cfg(not(windows))]
fn raw_command_line(c: &mut Command, command: &str) {
    c.args(["/d", "/s", "/c", command]);
}

/// A session of its own: a process group, so that stopping the command stops what it started too, and no controlling
/// terminal. Started from a terminal, DiffCode has one, and an interactive shell (the login shell asked for its PATH)
/// or a tool that sets the terminal up would be stopped by SIGTTOU in a background group, and wait there.
#[cfg(unix)]
fn own_group(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe, and nothing else runs between fork and exec.
    unsafe {
        c.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
}

#[cfg(not(unix))]
fn own_group(_c: &mut Command) {}

#[cfg(unix)]
fn stop_tree(pid: u32) {
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGTERM);
    }
}

#[cfg(windows)]
fn stop_tree(pid: u32) {
    let mut c = Command::new("taskkill");
    c.args(["/T", "/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null());
    git::hide_console(&mut c);
    let _ = c.status();
}

#[cfg(not(any(unix, windows)))]
fn stop_tree(_pid: u32) {}

/// The line `sh` runs: a single program takes the shell's place (`exec`), so that stopping it stops the tool itself.
/// A line with pipes, lists or substitutions runs as it is.
pub fn shell_line(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.contains(['|', ';', '&', '<', '>', '(', ')', '$', '`', '\n']) {
        trimmed.to_string()
    } else {
        format!("exec {trimmed}")
    }
}

/// Quotes `text` so a POSIX shell reads it back as one word.
pub fn sh_quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./-+@:,%=".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// What `sh` runs in a terminal for a review, on Linux and inside WSL: `banner` dimmed, then `command` on the prompt in
/// `file`, with the login shell's PATH when it is known, then the user's own shell in its place, so the answer stays on
/// screen with a prompt under it. ⌃C stops the command, not what comes after.
///
/// The line prints the banner itself: on Windows, the pseudo console clears the screen as it starts, and text put on
/// the terminal before it would be gone.
pub fn review_line_sh(command: &str, file: &str, path: Option<&str>, banner: &str) -> String {
    let mut line = format!("printf '\\033[2m%s\\033[0m\\n\\n' {}; ", sh_quote(banner));
    if let Some(path) = path {
        line.push_str(&format!("PATH={}; export PATH; ", sh_quote(path)));
    }
    // A trap rather than ignoring the signal: a program inherits an ignored signal, but not a handler. `eval` gives
    // the whole command the input, a pipeline's first program included.
    line.push_str(&format!(
        "trap : INT; eval {} < {}; trap - INT; {LOGIN_SHELL}; exec \"$s\" -l",
        sh_quote(command.trim()),
        sh_quote(file)
    ));
    line
}

/// Sets `s` to the user's login shell, as the account database has it; `$SHELL`, or `sh`, where there is no `getent`.
pub const LOGIN_SHELL: &str = "s=$(getent passwd \"$(id -un)\" 2>/dev/null | cut -d: -f7); s=${s:-${SHELL:-/bin/sh}}";

/// What `cmd.exe /d /s /k` runs in a terminal for a review on Windows: `banner` dimmed, `command` on the prompt in
/// `file`, then the usual shell (`then`, already quoted) when it is not cmd itself, so the answer stays with a prompt
/// under it; ⌃C leaves cmd's own prompt.
pub fn review_line_cmd(command: &str, file: &str, then: Option<&str>, banner: &str) -> String {
    let then = then.map(|t| format!(" & {t}")).unwrap_or_default();
    format!("\"{}{} < \"{file}\"{then}\"", banner_cmd(banner), command.trim())
}

/// Prints `banner` dimmed, for `cmd.exe`, before the command that follows.
pub fn banner_cmd(banner: &str) -> String {
    // cmd's own characters escaped, so the banner is only ever echoed; a quote would end the escaping, so none. The line
    // ends at a line end.
    let mut echoed = String::new();
    for c in banner.chars().filter(|&c| c != '"') {
        if "^&|<>()%".contains(c) {
            echoed.push('^');
        }
        echoed.push(if c.is_control() { ' ' } else { c });
    }
    format!("echo \x1b[2m{echoed}\x1b[0m& echo.& ")
}

// MARK: - The login shell's PATH

/// The PATH the user's login shell sets up, on Linux (`None`) or in a WSL distro; read once each, then remembered.
/// None when it cannot be read in time.
pub fn login_path(distro: Option<&str>) -> Option<String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let key = distro.unwrap_or("").to_string();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(known) = cache.lock().unwrap().get(&key) {
        return known.clone();
    }
    let found = read_login_path(distro);
    cache.lock().unwrap().insert(key, found.clone());
    found
}

const PATH_BEGIN: &str = "__DIFFCODE_PATH_BEGIN__";
const PATH_END: &str = "__DIFFCODE_PATH_END__";

fn read_login_path(distro: Option<&str>) -> Option<String> {
    if cfg!(windows) && distro.is_none() {
        return None;
    }
    // Into a file rather than a pipe: a program a startup file leaves running in the background would hold a pipe
    // open, and reading it would never end.
    let file = std::env::temp_dir().join(format!("diffcode-shell-path-{}-{}", std::process::id(), distro.unwrap_or("local")));
    let output = std::fs::File::create(&file).ok()?;
    let probe = format!("echo {PATH_BEGIN}; printenv PATH; echo {PATH_END}");
    let mut c = match distro {
        Some(distro) => {
            let mut c = Command::new("wsl.exe");
            let script = format!("{LOGIN_SHELL}; exec \"$s\" -l -i -c {}", sh_quote(&probe));
            c.args(["-d", distro, "--cd", "~", "--exec", "sh", "-c", &script]);
            c
        }
        None => {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            let mut c = Command::new(shell);
            c.args(["-l", "-i", "-c", &probe]);
            c
        }
    };
    // A startup file that asks something (an update prompt) reads end of file instead of waiting for an answer.
    c.env("DIFFCODE_RESOLVING_ENVIRONMENT", "1").stdin(Stdio::null()).stdout(output).stderr(Stdio::null());
    own_group(&mut c);
    git::hide_console(&mut c);
    let mut child = c.spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < Duration::from_secs(8) => std::thread::sleep(Duration::from_millis(30)),
            _ => {
                stop_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let text = std::fs::read(&file).map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    parse_path(&text)
}

/// The PATH between the last pair of markers in `output`, if it is there in full.
pub fn parse_path(output: &str) -> Option<String> {
    let start = output.rfind(PATH_BEGIN)? + PATH_BEGIN.len();
    let stop = output[start..].find(PATH_END)? + start;
    let path = output[start..stop].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// The folders of all `paths` in order, each once, empty entries dropped.
pub fn merge_paths(paths: &[&str]) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut folders = Vec::new();
    for path in paths {
        for folder in path.split(':').filter(|f| !f.is_empty()) {
            if seen.insert(folder) {
                folders.push(folder);
            }
        }
    }
    folders.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(text: &str) -> Changes {
        Changes { text: text.into(), is_digest: false }
    }

    #[test]
    fn the_message_prompt_follows_the_repositorys_subjects_or_the_apps_language() {
        let styled = message_prompt(&whole("diff --git a/x b/x\n"), &["修复登录".into(), " ".into(), "Add search".into()], false, &MessageFormat::Recent);
        assert!(styled.contains("- 修复登录\n- Add search"));
        assert!(!styled.contains("Write it in English"));
        assert!(styled.ends_with("The changes:\n\ndiff --git a/x b/x\n"));
        assert!(message_prompt(&whole("d"), &[String::new()], true, &MessageFormat::Recent).contains("Write it in Chinese."));
        // Something taken out of the diff is said to be (#149), and only then.
        let cleaned = withheld::from_diff("diff --git a/a.js b/a.js\n@@ -1 +1 @@\n-x\n+const password = \"hunter22\";\n");
        for prompt in [message_prompt(&whole(&cleaned), &[], false, &MessageFormat::Recent), review_prompt(&cleaned, false)] {
            assert!(prompt.contains("DiffCode took keys, passwords") && !prompt.contains("hunter22"), "{prompt}");
        }
        assert!(!styled.contains("DiffCode took"));
        assert!(review_prompt("commit 1", false).ends_with("Reply in English.\n\ncommit 1"));
    }

    #[test]
    fn a_message_can_follow_conventional_commits_or_the_users_own_requirements() {
        let recent = ["修复登录".to_string(), "Add search".to_string()];
        // Follow the recent commits: the prompt as it has always been.
        assert_eq!(
            message_prompt(&whole("d\n"), &recent, false, &MessageFormat::Recent),
            "Write a git commit message for the changes below.\n\
             Reply with the commit message only: no introduction, no explanation, no code fences.\n\
             Start with a summary line of at most 72 characters. If the change needs more explanation, add a blank line and a short body.\n\
             Write it in the language and style of the repository's recent commit messages:\n- 修复登录\n- Add search\n\nThe changes:\n\nd\n"
        );
        let conventional = message_prompt(&whole("d\n"), &recent, false, &MessageFormat::Conventional);
        assert!(conventional.contains("\"type(scope): description\", at most 72 characters, with type one of feat, fix,"), "{conventional}");
        // The recent commits give the language, not the format.
        assert!(conventional.contains("in the language of the repository's recent commit messages, but in the format above"));
        assert!(conventional.contains("- 修复登录\n- Add search\n\nThe changes:\n\nd\n"));
        assert!(!conventional.contains("style of the repository"));
        let first = message_prompt(&whole("d\n"), &[], true, &MessageFormat::Conventional);
        assert!(first.contains("Write the description and the body in Chinese."));
        let custom = MessageFormat::Custom(" 开头带任务号\nUse the past tense \n".into());
        let own = message_prompt(&whole("d\n"), &recent, false, &custom);
        assert!(own.contains("These requirements come before everything after them:\n开头带任务号\nUse the past tense\n\nWhere they say nothing else"), "{own}");
        assert!(own.contains("- 修复登录"));
        assert!(message_prompt(&whole("d\n"), &[], true, &custom).contains("Where they name no language, write it in Chinese."));
    }

    /// A digest is said to be one, after the user's own requirements, and there is nothing else to look for.
    #[test]
    fn the_prompt_says_what_a_digest_is() {
        let digest = Changes { text: "M a.rs +1 -0\n+ fn a() {}\n".into(), is_digest: true };
        let prompt = message_prompt(&digest, &["Add search".into()], false, &MessageFormat::Custom("In Latin".into()));
        let places: Vec<usize> = ["In Latin", "- Add search\n\nThere are too many changes", "run no commands", "The changes:\n\nM a.rs +1 -0\n+ fn a() {}\n"]
            .iter()
            .map(|part| prompt.find(part).unwrap_or_else(|| panic!("{part} in {prompt}")))
            .collect();
        assert!(places.is_sorted(), "{prompt}");
        assert!(!message_prompt(&whole("M a.rs"), &[], false, &MessageFormat::Recent).contains("shortened"));
    }

    #[test]
    fn a_long_diff_is_cut_on_a_line_saying_how_much_is_left_out() {
        let text: String = (1..=10).map(|n| format!("line {n}\n")).collect();
        assert_eq!(truncated(&text, 1000), text);
        assert_eq!(truncated(&text, 20), "line 1\nline 2\n\n[… 9 more lines left out]\n");
        assert!(truncated(&"x".repeat(50), 10).starts_with("xxxxxxxxxx\n[…"));
        // Never inside a character.
        assert!(truncated(&"提交".repeat(20), 10).starts_with("提交提\n[…"));
    }

    #[test]
    fn the_answer_loses_fences_colours_and_a_heading() {
        assert_eq!(
            message_from("\n```\nFix the parser\n\nIt dropped the last line.\n```\n").as_deref(),
            Some("Fix the parser\n\nIt dropped the last line.")
        );
        assert_eq!(message_from("```text\r\nAdd search\r\n```").as_deref(), Some("Add search"));
        assert_eq!(message_from("\u{1b}[1mCommit message:\u{1b}[0m Add search").as_deref(), Some("Add search"));
        assert_eq!(message_from("提交说明：修复登录").as_deref(), Some("修复登录"));
        assert_eq!(message_from(" \n ```\n```\n"), None);
    }

    #[test]
    fn command_lines_for_each_shell() {
        assert_eq!(shell_line(" claude -p "), "exec claude -p");
        assert_eq!(shell_line("cat - | llm -m x"), "cat - | llm -m x");
        assert_eq!(name_of("/opt/bin/codex exec -"), "codex");
        assert_eq!(name_of(r#""C:\Users\me\AppData\Roaming\npm\claude.CMD" -p"#), "claude");
        assert_eq!(
            review_line_sh("llm # note", "/home/me/app/.git/DIFFCODE_REVIEW.md", Some("/usr/bin:/home/me/.nvm/bin"), "Reviewing 1a2b3c4 with llm…"),
            "printf '\\033[2m%s\\033[0m\\n\\n' 'Reviewing 1a2b3c4 with llm…'; PATH=/usr/bin:/home/me/.nvm/bin; export PATH; trap : INT; eval 'llm # note' < /home/me/app/.git/DIFFCODE_REVIEW.md; \
             trap - INT; s=$(getent passwd \"$(id -un)\" 2>/dev/null | cut -d: -f7); s=${s:-${SHELL:-/bin/sh}}; exec \"$s\" -l"
        );
        assert_eq!(
            review_line_cmd("claude -p ", r"C:\r\.git\DIFFCODE_REVIEW.md", Some(r#""C:\pwsh.exe" -NoLogo"#), "Reviewing 1a2b3c4 with claude…"),
            "\"echo \x1b[2mReviewing 1a2b3c4 with claude…\x1b[0m& echo.& claude -p < \"C:\\r\\.git\\DIFFCODE_REVIEW.md\" & \"C:\\pwsh.exe\" -NoLogo\""
        );
        assert!(review_line_cmd("x", "f", None, "a & \"b\" (c)").starts_with("\"echo \x1b[2ma ^& b ^(c^)\x1b[0m&"));
    }

    #[test]
    fn the_login_paths_markers_and_merging() {
        let out = format!("Welcome!\n{PATH_BEGIN}\n/a:/b\n{PATH_END}\n");
        assert_eq!(parse_path(&out).as_deref(), Some("/a:/b"));
        assert_eq!(parse_path(&format!("{PATH_BEGIN}\n/a")), None);
        assert_eq!(merge_paths(&["/a:/b", "/b::/c"]), "/a:/b:/c");
    }

    #[cfg(unix)]
    #[test]
    fn known_tools_are_found_on_the_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, mode) in [("llm", 0o755), ("claude", 0o755), ("codex", 0o644), ("dsh", 0o755)] {
            let file = dir.path().join(name);
            std::fs::write(&file, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
        }
        let path = format!("/nonexistent:{}", dir.path().display());
        assert_eq!(installed(std::ffi::OsStr::new(&path)), ["claude -p", "dsh headless -", "llm"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_command_reads_the_prompt_and_its_failure_is_told() {
        let dir = std::env::temp_dir();
        let token = CancelToken::new();
        assert_eq!(run("cat", b"Add search\n", &dir, &token, &Progress::default()).unwrap(), "Add search\n");
        let long = "x".repeat(300_000);
        let counted = run("echo start; wc -c", long.as_bytes(), &dir, &token, &Progress::default()).unwrap();
        assert_eq!(counted.lines().last().map(str::trim), Some("300000"));
        match run("echo bad key >&2; exit 3", b"", &dir, &token, &Progress::default()) {
            Err(RunError::Failed { message, output }) => {
                assert!(message.contains('3'));
                assert_eq!(output, "bad key");
            }
            other => panic!("{other:?}"),
        }
        match run("dif-no-such-tool-xyz -p", b"", &dir, &token, &Progress::default()) {
            Err(RunError::Failed { message, .. }) => assert!(message.contains("dif-no-such-tool-xyz")),
            other => panic!("{other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn stopping_the_command_returns_at_once() {
        let token = CancelToken::new();
        let stopper = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stopper.cancel();
        });
        let started = Instant::now();
        // A pipeline: the shell stays, and the sleep under it must go too.
        assert_eq!(run("sleep 120 | cat", b"", &std::env::temp_dir(), &token, &Progress::default()), Err(RunError::Cancelled));
        assert!(started.elapsed() < crate::util::PATIENCE, "long before the command would have ended");
        // Without the terminal DiffCode may have been started from: a background group there would be stopped.
        let alone = run("(exec 3</dev/tty) 2>/dev/null && echo terminal || echo none", b"", &std::env::temp_dir(), &CancelToken::new(), &Progress::default());
        assert_eq!(alone.as_deref(), Ok("none\n"));
    }

    /// What the commit box shows while a tool works (#169). The same cases as in the Mac app's `AICommandTests`.
    #[test]
    fn the_newest_line_is_the_last_one_with_something_to_read() {
        let newest = |pieces: &[&[u8]]| {
            let mut finder = NewestLine::default();
            let mut found = None;
            for piece in pieces {
                found = finder.after(piece).or(found);
            }
            found
        };
        let line = |text: &str| newest(&[text.as_bytes()]);
        assert_eq!(line("one\ntwo\n").as_deref(), Some("two"));
        assert_eq!(line("one\r\ntwo\r\n\r\n").as_deref(), Some("two"));
        assert_eq!(line("Reading 10%\rReading 60%").as_deref(), Some("Reading 60%"), "written over itself");
        assert_eq!(line("model: small-1\n--------\n").as_deref(), Some("model: small-1"), "a rule says nothing");
        assert_eq!(line("\u{1b}[1m**Reading the diff**\u{1b}[0m\n").as_deref(), Some("Reading the diff"));
        assert_eq!(line("## 正在\t分析 ##").as_deref(), Some("正在 分析"));
        assert_eq!(line("\n --- \n"), None);
        assert_eq!(line(""), None);
        // In pieces: a line that goes on, a character and a colour cut in the middle.
        assert_eq!(newest(&[b"Look", b"ing at it"]).as_deref(), Some("Looking at it"));
        let text = "分析改动".as_bytes();
        assert_eq!(newest(&[&text[..4]]).as_deref(), Some("分"));
        assert_eq!(newest(&[&text[..4], &text[4..]]).as_deref(), Some("分析改动"));
        assert_eq!(newest(&[b"done \x1b[3"]).as_deref(), Some("done"));
        assert_eq!(newest(&[b"done \x1b[3", b"2mwell"]).as_deref(), Some("done well"));
        assert_eq!(newest(&[b"one\n", b"\xff\xfe\x00a\n"]).as_deref(), Some("one"), "no text");
        // A line without an end is not kept whole.
        let long = "x".repeat(300_000);
        assert_eq!(line(&long).map(|t| t.len()), Some(NewestLine::SHOWN));
        let mut finder = NewestLine::default();
        finder.after(long.as_bytes());
        assert_eq!(finder.open.len(), NewestLine::LOOKED);
    }

    #[test]
    fn a_command_tells_what_it_does_while_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (progress, token) = (Progress::default(), CancelToken::new());
        let (seen, folder, stop) = (progress.clone(), dir.path().to_path_buf(), token.clone());
        let run = std::thread::spawn(move || {
            let line = if cfg!(windows) {
                "echo Reading 1>&2 & (for /l %i in (1,1,60) do @if not exist go ping -n 2 127.0.0.1 >nul) & echo Done"
            } else {
                "cat > /dev/null; echo Reading >&2; until [ -e go ]; do sleep 0.02; done; echo Done"
            };
            run(line, b"prompt", &folder, &stop, &progress)
        });
        let until = Instant::now() + crate::util::PATIENCE;
        while seen.line().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen.line().as_deref(), Some("Reading"));
        std::fs::write(dir.path().join("go"), "").unwrap();
        assert_eq!(run.join().unwrap().as_deref().map(str::trim), Ok("Done"));
        assert_eq!(seen.line().as_deref(), Some("Done"));
    }

    #[cfg(windows)]
    #[test]
    fn cmd_runs_the_command_with_the_prompt_on_its_input() {
        let dir = std::env::temp_dir();
        let token = CancelToken::new();
        // findstr with a pattern every line matches: cmd's own cat.
        let echoed = run("findstr \"^\"", "Add search 提交\r\n".as_bytes(), &dir, &token, &Progress::default()).unwrap();
        assert_eq!(echoed.trim(), "Add search 提交");
        match run("echo bad key 1>&2 & exit /b 3", b"", &dir, &token, &Progress::default()) {
            Err(RunError::Failed { message, output }) => {
                assert!(message.contains('3'), "{message}");
                assert_eq!(output, "bad key");
            }
            other => panic!("{other:?}"),
        }
        match run("dif-no-such-tool-xyz -p", b"", &dir, &token, &Progress::default()) {
            Err(RunError::Failed { message, .. }) => assert!(message.contains("dif-no-such-tool-xyz"), "{message}"),
            other => panic!("{other:?}"),
        }
        let stopper = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            stopper.cancel();
        });
        let started = Instant::now();
        assert_eq!(run("ping -n 120 127.0.0.1", b"", &dir, &token, &Progress::default()), Err(RunError::Cancelled));
        assert!(started.elapsed() < crate::util::PATIENCE, "long before the command would have ended");
    }
}
