//! What Codex wrote down of its work on this computer (#206), and which of its turns changed a file. Only ever read.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use memchr::memmem;

use crate::json::Json;
use crate::lang::l;
use crate::patched_file::{Comparison, PatchedFile};
use crate::record_lines;
use crate::util::home_dir;
use crate::wsl;

/// Where Codex keeps its records.
pub fn home() -> PathBuf {
    std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty()).map_or_else(|| home_dir().join(".codex"), PathBuf::from)
}

const FOLDERS: [&str; 2] = ["sessions", "archived_sessions"];

/// Whether there are any.
pub fn exist(home: &Path) -> bool {
    FOLDERS.iter().any(|folder| home.join(folder).exists())
}

// MARK: - Sessions

/// A session, by what the first line of its file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub file: PathBuf,
    /// The folder it was started in, and the address of the repository there.
    pub folder: String,
    pub repository: Option<String>,
    /// The conversation it is part of: a helper's session belongs to the one it was started from, named by its id.
    pub conversation: String,
}

/// A record's file name without what tells how it is packed.
fn name_of(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    name.strip_suffix(".zst").unwrap_or(&name).to_string()
}

/// The files of all sessions, the latest first: their names begin with when they were started.
fn files(home: &Path) -> Vec<PathBuf> {
    fn walk(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                walk(&path, found);
            } else {
                let name = name_of(&path);
                if name.starts_with("rollout-") && name.ends_with(".jsonl") {
                    found.push(path);
                }
            }
        }
    }
    let mut found = Vec::new();
    for folder in FOLDERS {
        walk(&home.join(folder), &mut found);
    }
    found.sort_by_cached_key(|file| Reverse(file.file_name().map(|name| name.to_os_string())));
    found
}

fn session(file: &Path) -> Option<Session> {
    let mut session = None;
    record_lines::for_each(file, 1 << 16, &|| false, |line| {
        // Not taken apart as a whole: thirty kilobytes of instructions are in it. What looks like a name and its value there
        // has its quotation marks escaped.
        if let (Some(folder), Some(conversation)) = (text(line, "cwd"), text(line, "session_id").or_else(|| text(line, "id"))) {
            session = Some(Session { file: file.to_path_buf(), folder, repository: text(line, "repository_url"), conversation });
        }
        false
    });
    session
}

/// The text a line of JSON has for a name, wherever that first is.
fn text(line: &[u8], name: &str) -> Option<String> {
    let mark = format!("\"{name}\":\"");
    let start = memmem::find(line, mark.as_bytes())? + mark.len();
    let mut end = start;
    while *line.get(end)? != b'"' {
        end += if line[end] == b'\\' { 2 } else { 1 };
    }
    Some(Json::parse(std::str::from_utf8(&line[start - 1..=end]).ok()?)?.as_str()?.to_string())
}

// MARK: - The file

/// A file of a repository, and how to know it in a record.
pub struct Place {
    /// The repository's folder: as it was added, and with the links on the way there followed.
    roots: Vec<String>,
    path: String,
    /// The addresses of the repository's remotes, as `address` writes them.
    remotes: HashSet<String>,
    is_windows: bool,
}

impl Place {
    pub fn new(root: &Path, path: &str, remotes: &[String]) -> Place {
        Place::on(cfg!(windows), root, path, remotes)
    }

    fn on(is_windows: bool, root: &Path, path: &str, remotes: &[String]) -> Place {
        let mut roots = vec![compared(is_windows, &root.to_string_lossy()).into_owned()];
        if let Ok(real) = root.canonicalize() {
            roots.push(compared(is_windows, &real.to_string_lossy()).into_owned());
        }
        // Codex on Windows can do its work inside WSL, where a repository of a distro's goes by the path it has there.
        if let Some(at) = wsl::parse(&root.to_string_lossy()).filter(|_| is_windows) {
            roots.push(compared(is_windows, &at.linux).into_owned());
        }
        roots.dedup();
        Place { roots, path: compared(is_windows, path).into_owned(), remotes: remotes.iter().map(|url| address(url)).collect(), is_windows }
    }

    /// Whether a session was about this repository: started in it, in a folder that holds it, or in another copy of it.
    pub fn concerns(&self, session: &Session) -> bool {
        if self.is_same_repository(session) {
            return true;
        }
        let home = home_dir();
        let (folder, home) = (compared(self.is_windows, &session.folder), compared(self.is_windows, &home.to_string_lossy()).into_owned());
        let is_in = |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
        self.roots.iter().any(|root| {
            // One started in the home folder may have been about anything.
            folder == *root || is_in(&folder, root) || (is_in(root, &folder) && folder != home && !is_in(&home, &folder))
        })
    }

    fn is_same_repository(&self, session: &Session) -> bool {
        session.repository.as_deref().is_some_and(|url| self.remotes.contains(&address(url)))
    }

    /// Where the repository's copy is that `file` is this file of: "" for this one, a folder for another; None for another
    /// file. `is_about` is what `concerns` says of the session.
    fn copy(&self, file: &str, session: &Session, is_about: bool) -> Option<String> {
        let named = compared(self.is_windows, file);
        let folder = named.strip_suffix(self.path.as_str())?.strip_suffix('/')?;
        if self.roots.iter().any(|root| root == folder) {
            return Some(String::new());
        }
        // A linked work tree, or a clone: Codex makes one for work beside the rest, and it is gone once that is merged.
        if !is_about {
            return None;
        }
        // As it is written down, with its own slashes and capitals.
        let mut written = file;
        for _ in self.path.split('/') {
            written = &written[..written.rfind(|c| c == '/' || (self.is_windows && c == '\\'))?];
        }
        let is_started_there = folder == compared(self.is_windows, &session.folder);
        let is_one = if is_started_there && self.is_same_repository(session) {
            true
        } else if Path::new(written).exists() {
            let theirs = git_folder(Path::new(written))?;
            self.roots.iter().any(|root| git_folder(Path::new(root)).as_ref() == Some(&theirs))
        } else {
            // A README.md is in every repository.
            self.path.contains('/')
        };
        is_one.then(|| written.to_string())
    }
}

/// A path as compared here. On Windows with forward slashes, in any case, without what stands before a long one, and by its
/// drive when it was written down inside WSL (`/mnt/c/…`).
fn compared(is_windows: bool, path: &str) -> Cow<'_, str> {
    if !is_windows {
        return Cow::Borrowed(path.trim_end_matches('/'));
    }
    let path = path.replace('\\', "/").to_lowercase();
    let mut path = path.strip_prefix("//?/unc/").map(|rest| format!("//{rest}")).unwrap_or_else(|| path.strip_prefix("//?/").unwrap_or(&path).to_string());
    if let Some((drive, rest)) = path.strip_prefix("/mnt/").and_then(|mounted| mounted.split_at_checked(1)) {
        if drive != "/" && (rest.is_empty() || rest.starts_with('/')) {
            path = format!("{drive}:{rest}");
        }
    }
    Cow::Owned(path.trim_end_matches('/').to_string())
}

/// The git folder the work tree at `folder` goes by, which linked ones have in common.
fn git_folder(folder: &Path) -> Option<PathBuf> {
    let git = folder.join(".git");
    if git.is_dir() {
        return git.canonicalize().ok();
    }
    let said = std::fs::read_to_string(git).ok()?;
    let named = folder.join(said.strip_prefix("gitdir: ")?.trim());
    let linked = named.parent()?;
    let shared = if linked.file_name().is_some_and(|name| name == "worktrees") { linked.parent()? } else { &named };
    shared.canonicalize().ok()
}

/// A repository's address without what differs between the ways to reach it: `github.com/ihou/diffcode`.
fn address(url: &str) -> String {
    let text = url.trim().to_lowercase();
    let text = match (text.split_once("://"), text.split_once(':')) {
        (Some((_, rest)), _) => rest.to_string(),
        (None, Some((host, rest))) if !host.contains('/') => format!("{host}/{rest}"),
        _ => text,
    };
    let mut parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
    if let Some(host) = parts.first_mut() {
        *host = host.rsplit('@').next().and_then(|host| host.split(':').next()).unwrap_or(host);
    }
    let text = parts.join("/");
    text.strip_suffix(".git").map(str::to_string).unwrap_or(text)
}

// MARK: - Turns

/// A turn that changed the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub id: String,
    /// What was asked for; empty when the record does not tell.
    pub prompt: String,
    /// When it last changed the file, in milliseconds since 1970.
    pub date: i64,
    pub comparison: Comparison,
    /// The file was not there before.
    pub is_new: bool,
    /// It was no more after.
    pub is_gone: bool,
    /// The copy of the repository it worked in, when that is another one.
    pub folder: Option<String>,
}

impl Turn {
    /// The first line of what was asked for that says something.
    pub fn title(&self) -> &str {
        self.prompt.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default()
    }
}

/// One change of the file as it is written down.
struct Edit {
    turn: String,
    /// The change's id, and the file it was of.
    key: (String, String),
    date: i64,
    what: What,
    folder: String,
}

enum What {
    Write(String),
    Delete(String),
    Patch(String),
}

/// What tells the kinds of lines apart, near their beginning.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Change,
    Message,
    Turn,
}

impl Kind {
    fn of(line: &[u8]) -> Option<Kind> {
        static MARKS: LazyLock<Vec<(Kind, memmem::Finder<'static>)>> = LazyLock::new(|| {
            [
                (Kind::Change, "\"FileChange\""),
                (Kind::Change, "\"patch_apply_end\""),
                (Kind::Message, "\"UserMessage\""),
                (Kind::Message, "\"user_message\""),
                (Kind::Turn, "\"turn_context\""),
                (Kind::Turn, "\"task_started\""),
                (Kind::Turn, "\"turn_started\""),
            ]
            .map(|(kind, text)| (kind, memmem::Finder::new(text)))
            .into()
        });
        let head = &line[..line.len().min(700)];
        MARKS.iter().find(|(_, mark)| mark.find(head).is_some()).map(|(kind, _)| *kind)
    }
}

/// A line as a whole; what it is about is its `payload`.
fn read(line: &[u8]) -> Option<Json> {
    Json::parse(std::str::from_utf8(line).ok()?).filter(|object| object.get("payload").is_some())
}

/// `2026-12-26T03:28:00.250Z` in milliseconds since 1970.
fn milliseconds(stamp: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| stamp.get(range).and_then(|digits| digits.parse::<i64>().ok());
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // The days since 1970, the years counted from March so that a leap day is the last of one.
    let (years, months) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = years * 365 + years.div_euclid(4) - years.div_euclid(100) + years.div_euclid(400) + (months * 153 + 2) / 5 + day - 719_469;
    let seconds = ((days * 24 + number(11..13)?) * 60 + number(14..16)?) * 60 + number(17..19)?;
    Some(seconds * 1000 + if stamp.get(19..20) == Some(".") { number(20..23).unwrap_or(0) } else { 0 })
}

/// The files a line says were changed, and how; none for a change that failed.
fn changes(payload: &Json) -> &[(String, Json)] {
    let item = payload.get("item").unwrap_or(payload);
    let is_done = item.text("status").is_none_or(|status| status == "completed") && item.get("success") != Some(&Json::Bool(false));
    match item.get("changes") {
        Some(Json::Object(changes)) if is_done => changes,
        _ => &[],
    }
}

/// What a session's record tells: which files it changed, how it changed the one asked about, what was asked for, and which
/// turn another goes back to.
#[derive(Default)]
struct Account {
    /// As the record names them.
    files: HashSet<String>,
    edits: Vec<Edit>,
    /// Each with the turn it was asked in.
    asked: Vec<(String, String)>,
    roots: HashMap<String, String>,
    asked_before: HashMap<String, String>,
}

impl Account {
    fn of(session: &Session, place: &Place, stopped: &dyn Fn() -> bool) -> Account {
        let mut account = Account::default();
        let mut current = String::new();
        let is_about = place.concerns(session);
        record_lines::for_each(&session.file, record_lines::PIECE, stopped, |line| {
            let Some(kind) = Kind::of(line) else { return true };
            let Some(object) = read(line) else { return true };
            let Some(payload) = object.get("payload") else { return true };
            let named = payload.text("turn_id").filter(|turn| !turn.is_empty());
            match kind {
                Kind::Message => {
                    if let Some(text) = message(payload) {
                        account.asked.push((named.unwrap_or(&current).to_string(), text));
                    }
                }
                Kind::Turn => {
                    if let Some(turn) = named {
                        current = turn.to_string();
                        if let Some(root) = payload.text("root_turn_id") {
                            account.roots.insert(current.clone(), root.to_string());
                        }
                        if let Some((asked, _)) = account.asked.last() {
                            account.asked_before.entry(current.clone()).or_insert_with(|| asked.clone());
                        }
                    }
                }
                Kind::Change => {
                    // Older records do not say with a change which turn it is of.
                    let turn = named.unwrap_or(&current);
                    let item = payload.get("item").unwrap_or(payload);
                    let id = item.text("id").or_else(|| item.text("call_id")).unwrap_or_default();
                    let finished = match payload.get("completed_at_ms") {
                        Some(Json::Number(at)) => Some(*at as i64),
                        _ => object.text("timestamp").and_then(milliseconds),
                    };
                    for (file, change) in changes(payload) {
                        let moved = change.text("move_path");
                        account.files.extend([Some(file.as_str()), moved].into_iter().flatten().map(str::to_string));
                        let copy = |file: &str| place.copy(file, session, is_about);
                        let Some(folder) = copy(file).or_else(|| moved.and_then(copy)) else { continue };
                        let Some(what) = what(change) else { continue };
                        let key = (id.to_string(), file.clone());
                        account.edits.push(Edit { turn: turn.to_string(), key, date: finished.unwrap_or(0), what, folder });
                    }
                }
            }
            true
        });
        account
    }
}

fn what(change: &Json) -> Option<What> {
    let text = |name| change.text(name).unwrap_or_default().to_string();
    match change.text("type")? {
        "add" => Some(What::Write(text("content"))),
        "delete" => Some(What::Delete(text("content"))),
        "update" => Some(What::Patch(text("unified_diff"))),
        _ => None,
    }
}

/// What a person wrote, without what an editor put before it on its own account; None for a line that is no message.
fn message(payload: &Json) -> Option<String> {
    let mut text = if payload.text("type") == Some("user_message") {
        payload.text("message").unwrap_or_default().to_string()
    } else {
        let item = payload.get("item").filter(|item| item.text("type") == Some("UserMessage"))?;
        let parts = item.get("content").map_or(&[][..], Json::items);
        let texts: Vec<&str> = parts.iter().filter(|part| part.text("type") == Some("text")).filter_map(|part| part.text("text")).collect();
        texts.join("\n")
    };
    if text.is_empty() {
        let parts = payload.get("item").and_then(|item| item.get("content")).map_or(&[][..], Json::items);
        if parts.iter().any(|part| part.text("type").is_some_and(|kind| kind.ends_with("image"))) {
            text = l("[Image]", "[图片]");
        }
    }
    let request = "## My request for Codex:";
    let asked = text.find(request).map_or(text.as_str(), |at| &text[at + request.len()..]);
    Some(asked.trim().to_string())
}

/// The turns of one conversation that changed the file, by what its sessions tell.
fn turns(accounts: impl Iterator<Item = Account>) -> Vec<Turn> {
    let mut asked: HashMap<String, Vec<String>> = HashMap::new();
    let (mut edits, mut seen) = (Vec::new(), HashSet::new());
    let (mut roots, mut asked_before) = (HashMap::new(), HashMap::new());
    for account in accounts {
        // A session begun from another may have that one's lines in it as well.
        for (turn, text) in account.asked {
            let texts = asked.entry(turn).or_default();
            if !texts.contains(&text) {
                texts.push(text);
            }
        }
        edits.extend(account.edits.into_iter().filter(|edit| edit.key.0.is_empty() || seen.insert((edit.turn.clone(), edit.key.clone()))));
        roots.extend(account.roots);
        for (turn, before) in account.asked_before {
            asked_before.entry(turn).or_insert(before);
        }
    }
    // The turn a person began that led to another. A helper's leads there, and one Codex went on with by itself.
    let origin = |turn: &str| -> String {
        let root = roots.get(turn).map_or(turn, String::as_str);
        if asked.contains_key(root) {
            return root.to_string();
        }
        asked_before.get(turn).cloned().unwrap_or_else(|| root.to_string())
    };
    let mut turns: HashMap<String, Vec<Edit>> = HashMap::new();
    for edit in edits {
        turns.entry(origin(&edit.turn)).or_default().push(edit);
    }
    turns.into_iter().map(|(id, edits)| turn(id, edits, &asked)).collect()
}

fn turn(id: String, mut edits: Vec<Edit>, asked: &HashMap<String, Vec<String>>) -> Turn {
    edits.sort_by_key(|edit| edit.date);
    let (mut made, mut file, mut is_new) = (Comparison::default(), PatchedFile::default(), false);
    for (index, edit) in edits.iter().enumerate() {
        let take = |file: &mut PatchedFile| match &edit.what {
            What::Write(text) => file.write(text),
            What::Delete(text) => file.delete(text),
            What::Patch(diff) => file.apply(diff),
        };
        if !take(&mut file) {
            // Something else changed the file since the patch before: from here on it stands by itself.
            made.append(file.comparison());
            file = PatchedFile::default();
            take(&mut file);
        }
        if index == 0 {
            is_new = file.is_new;
        }
    }
    made.append(file.comparison());
    let prompt: Vec<&str> = asked.get(&id).into_iter().flatten().map(String::as_str).filter(|text| !text.is_empty()).collect();
    Turn {
        prompt: prompt.join("\n\n"),
        date: edits.last().map_or(0, |edit| edit.date),
        comparison: made,
        is_new,
        is_gone: file.is_gone,
        folder: edits.iter().rev().find(|edit| !edit.folder.is_empty()).map(|edit| edit.folder.clone()),
        id,
    }
}

// MARK: - Looking

/// Which files each record tells of, as long as it is this large.
type Changed = HashMap<PathBuf, (u64, Arc<HashSet<String>>)>;

/// The sessions there are, and which files each changed: read once and remembered while DiffCode runs, for as long as no more
/// is written to their records.
#[derive(Default)]
pub struct Sessions {
    known: Mutex<HashMap<String, Session>>,
    changed: Mutex<Changed>,
}

/// What was found so far, the latest first, and how many of the sessions were looked through.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub turns: Vec<Arc<Turn>>,
    pub done: usize,
    pub total: usize,
    /// Those about the file's repository are all through; the rest changes a file of it now and then.
    pub is_nearly_all: bool,
}

/// Asked now and then, from every thread that looks; what is found after it says so is of no use.
pub type Stopped<'a> = &'a (dyn Fn() -> bool + Sync);

/// A conversation while its sessions are looked through, by several threads at once.
struct Conversation {
    sessions: Vec<Session>,
    /// Which of them are through, and what each told: nothing where it is known not to have changed the file.
    read: Mutex<Vec<(usize, Option<Account>)>>,
}

fn size(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |data| data.len())
}

impl Sessions {
    /// Those of this DiffCode.
    pub fn shared() -> &'static Sessions {
        static SESSIONS: LazyLock<Sessions> = LazyLock::new(Sessions::default);
        &SESSIONS
    }

    fn session(&self, file: &Path) -> Option<Session> {
        let name = name_of(file);
        let known = self.known.lock().unwrap().get(&name).cloned();
        // One without a first line yet is only just being started: looked at again next time.
        let mut session = known.or_else(|| session(file))?;
        // It may have been packed since.
        session.file = file.to_path_buf();
        self.known.lock().unwrap().insert(name, session.clone());
        Some(session)
    }

    /// In which of these repositories Codex was ever used.
    pub fn know(&self, places: &[Place], home: &Path) -> Vec<bool> {
        let mut found = vec![false; places.len()];
        for file in files(home) {
            if !found.contains(&false) {
                break;
            }
            let Some(session) = self.session(&file) else { continue };
            for (found, place) in found.iter_mut().zip(places) {
                *found = *found || place.concerns(&session);
            }
        }
        found
    }

    /// Every session, the latest first.
    fn all(&self, home: &Path, stopped: Stopped) -> Vec<Session> {
        let files = files(home);
        let mut sessions = vec![None; files.len()];
        each(&files, stopped, |file| self.session(file), |index, session| sessions[index] = session);
        sessions.into_iter().flatten().collect()
    }

    /// Looks for the turns that changed a file in every session, those about its repository first. `report` hears of what was
    /// found, and now and then of how far it is; the last time when all is done, unless it was stopped.
    pub fn look(&self, place: &Place, home: &Path, stopped: Stopped, report: &mut dyn FnMut(Progress)) {
        let sessions = self.all(home, stopped);
        let mut progress = Progress { total: sessions.len(), ..Progress::default() };
        // A helper's session goes with the one it was started from.
        let (mut conversations, mut at): (Vec<Vec<Session>>, HashMap<String, usize>) = (Vec::new(), HashMap::new());
        for session in sessions {
            let index = *at.entry(session.conversation.clone()).or_insert(conversations.len());
            if index == conversations.len() {
                conversations.push(Vec::new());
            }
            conversations[index].push(session);
        }
        let (about, others): (Vec<_>, Vec<_>) = conversations.into_iter().partition(|sessions| sessions.iter().any(|session| place.concerns(session)));
        let (first_other, mut left) = (about.len(), about.iter().map(Vec::len).sum::<usize>());
        let conversations: Vec<Conversation> = about.into_iter().chain(others).map(|sessions| Conversation { sessions, read: Mutex::default() }).collect();
        let sessions = conversations.iter().enumerate().flat_map(|(at, conversation)| (0..conversation.sessions.len()).map(move |index| (at, index)));
        let mut sessions: Vec<(usize, usize)> = sessions.collect();
        // The odd one of hundreds of megabytes is read beside all the others: begun last, it would be waited for.
        sessions.sort_by_cached_key(|&(at, index)| (at >= first_other, Reverse(size(&conversations[at].sessions[index].file) >> 28)));
        progress.is_nearly_all = left == 0;
        let mut reported = Instant::now();
        let work = |&(at, index): &(usize, usize)| self.turns(place, &conversations[at], index, stopped);
        each(&sessions, stopped, work, |index, turns| {
            progress.done += 1;
            left -= usize::from(sessions[index].0 < first_other);
            progress.is_nearly_all = left == 0;
            let is_found = !turns.is_empty();
            progress.turns.extend(turns.into_iter().map(Arc::new));
            progress.turns.sort_by(|a, b| (b.date, &b.id).cmp(&(a.date, &a.id)));
            if (is_found || reported.elapsed() > Duration::from_millis(100)) && progress.done < progress.total && !stopped() {
                report(progress.clone());
                reported = Instant::now();
            }
        });
        if !stopped() {
            report(progress);
        }
    }

    /// Looks through one session of a conversation. The turns come with the last of them.
    fn turns(&self, place: &Place, conversation: &Conversation, index: usize, stopped: Stopped) -> Vec<Turn> {
        let account = self.may_tell(&conversation.sessions[index], place).then(|| self.account(&conversation.sessions[index], place, stopped));
        let mut read = conversation.read.lock().unwrap();
        read.push((index, account));
        if read.len() < conversation.sessions.len() {
            return Vec::new();
        }
        let mut read = std::mem::take(&mut *read);
        if !read.iter().any(|(_, account)| account.as_ref().is_some_and(|account| !account.edits.is_empty())) {
            return Vec::new();
        }
        read.sort_by_key(|(index, _)| *index);
        turns(read.into_iter().filter_map(|(index, account)| {
            // The conversation's own session has what was asked for, whether it changed the file or not.
            let session = &conversation.sessions[index];
            account.or_else(|| name_of(&session.file).contains(&session.conversation).then(|| self.account(session, place, stopped)))
        }))
    }

    /// Whether a session has something to tell of the file. One that was read before is known to have changed it, or not to.
    fn may_tell(&self, session: &Session, place: &Place) -> bool {
        let known = self.changed.lock().unwrap().get(&session.file).cloned();
        let Some((_, files)) = known.filter(|(known, _)| *known == size(&session.file)) else { return true };
        let is_about = place.concerns(session);
        files.iter().any(|file| place.copy(file, session, is_about).is_some())
    }

    fn account(&self, session: &Session, place: &Place, stopped: Stopped) -> Account {
        let size = size(&session.file);
        let mut account = Account::of(session, place, &|| stopped());
        if !stopped() {
            self.changed.lock().unwrap().insert(session.file.clone(), (size, Arc::new(std::mem::take(&mut account.files))));
        }
        account
    }
}

/// Does `work` for all `items`, some at a time, in half as many threads as there are cores, and hands what comes of each to
/// `done`, here.
fn each<Item: Sync, Made: Send>(items: &[Item], stopped: Stopped, work: impl Fn(&Item) -> Made + Sync, mut done: impl FnMut(usize, Made)) {
    let threads = std::thread::available_parallelism().map_or(2, |cores| (cores.get() / 2).max(2)).min(items.len());
    let next = AtomicUsize::new(0);
    let (send, made) = mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (send, next, work) = (send.clone(), &next, &work);
            scope.spawn(move || {
                while !stopped() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    if send.send((index, work(item))).is_err() {
                        break;
                    }
                }
            });
        }
        drop(send);
        for (index, made) in made {
            done(index, made);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::json_string;

    /// A made-up repository beside made-up records. Nothing of the shop is there but its git folder.
    struct Desk {
        dir: tempfile::TempDir,
    }

    const FILE: &str = "src/a.txt";

    impl Desk {
        fn new() -> Desk {
            let desk = Desk { dir: tempfile::tempdir().unwrap() };
            std::fs::create_dir_all(desk.at("shop/.git")).unwrap();
            desk
        }

        fn at(&self, path: &str) -> PathBuf {
            self.dir.path().join(path)
        }

        fn home(&self) -> PathBuf {
            self.at("codex")
        }

        fn shop(&self) -> String {
            self.at("shop").to_string_lossy().into_owned()
        }

        /// Writes a session. `lines` are what follows its first line.
        fn session(&self, id: &str, folder: &str, day: usize, lines: Vec<String>) -> PathBuf {
            self.session_of(id, folder, None, id, day, lines)
        }

        fn session_of(&self, id: &str, folder: &str, repository: Option<&str>, root: &str, day: usize, lines: Vec<String>) -> PathBuf {
            let file = self.home().join(format!("sessions/2027/01/0{day}/rollout-2027-01-0{day}T10-00-00-{id}.jsonl"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            // The folder comes before the instructions, the repository after them; they may quote anything.
            let instructions = json_string("write \"cwd\":\"/elsewhere\" and \"repository_url\":\"x\"");
            let mut text = format!(
                "{{\"timestamp\":\"2027-01-01T10:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"{root}\",\"id\":\"{id}\",\"cwd\":{},\"base_instructions\":{{\"text\":{instructions}}}",
                json_string(folder)
            );
            if let Some(repository) = repository {
                text += &format!(",\"git\":{{\"branch\":\"main\",\"repository_url\":{}}}", json_string(repository));
            }
            text += "}}";
            for line in lines {
                text += "\n";
                text += &line;
            }
            std::fs::write(&file, text).unwrap();
            file
        }

        fn place(&self, path: &str, remotes: &[&str]) -> Place {
            Place::new(&self.at("shop"), path, &remotes.iter().map(|url| url.to_string()).collect::<Vec<_>>())
        }

        /// As the window looks for them, with nothing known yet.
        fn turns(&self, path: &str, remotes: &[&str]) -> Vec<Arc<Turn>> {
            self.reports(&Sessions::default(), path, remotes).pop().unwrap().turns
        }

        fn titles(&self, path: &str, remotes: &[&str]) -> Vec<String> {
            titles(&self.turns(path, remotes))
        }

        fn reports(&self, sessions: &Sessions, path: &str, remotes: &[&str]) -> Vec<Progress> {
            let mut reports = Vec::new();
            sessions.look(&self.place(path, remotes), &self.home(), &|| false, &mut |progress| reports.push(progress));
            let last = reports.last().expect("the last one always comes");
            assert!(last.done == last.total && last.is_nearly_all);
            reports
        }
    }

    fn titles(turns: &[Arc<Turn>]) -> Vec<String> {
        turns.iter().map(|turn| turn.title().to_string()).collect()
    }

    // MARK: Records as Codex writes them

    /// When a line at `second` was written, 1_800_000_000 s after 1970 and that.
    fn stamp(second: usize) -> String {
        format!("2027-01-15T08:{:02}:{:02}.000Z", second / 60, second % 60)
    }

    fn line(kind: &str, payload: &str, second: usize) -> String {
        format!("{{\"timestamp\":\"{}\",\"type\":\"{kind}\",\"payload\":{{{payload}}}}}", stamp(second))
    }

    fn started(turn: &str, root: Option<&str>, second: usize) -> String {
        let root = root.map_or(String::new(), |root| format!(",\"root_turn_id\":\"{root}\""));
        line("event_msg", &format!("\"type\":\"task_started\",\"turn_id\":\"{turn}\"{root}"), second)
    }

    fn message(content: &str, turn: &str, second: usize) -> String {
        let item = format!("{{\"type\":\"UserMessage\",\"id\":\"m{second}\",\"content\":[{content}]}}");
        line("event_msg", &format!("\"type\":\"item_completed\",\"turn_id\":\"{turn}\",\"item\":{item}"), second)
    }

    fn text_part(text: &str) -> String {
        format!("{{\"type\":\"text\",\"text\":{}}}", json_string(text))
    }

    fn asked(text: &str, turn: &str, second: usize) -> Vec<String> {
        vec![started(turn, None, second), message(&text_part(text), turn, second)]
    }

    fn changed_with(file: &str, change: &str, turn: &str, second: usize, status: &str) -> String {
        let at = (1_800_000_000 + second) * 1000;
        let item = format!("{{\"type\":\"FileChange\",\"id\":\"c{second}\",\"changes\":{{{}:{change}}},\"status\":\"{status}\"}}", json_string(file));
        line("event_msg", &format!("\"type\":\"item_completed\",\"turn_id\":\"{turn}\",\"item\":{item},\"completed_at_ms\":{at}"), second)
    }

    fn changed(file: &str, change: &str, turn: &str, second: usize) -> String {
        changed_with(file, change, turn, second, "completed")
    }

    fn update_at(line: usize, old: &str, new: &str) -> String {
        let diff = json_string(&format!("@@ -{line} +{line} @@\n-{old}\n+{new}\n"));
        format!("{{\"type\":\"update\",\"unified_diff\":{diff},\"move_path\":null}}")
    }

    fn update(old: &str, new: &str) -> String {
        update_at(1, old, new)
    }

    fn lines(parts: Vec<Vec<String>>) -> Vec<String> {
        parts.concat()
    }

    // MARK: Turns

    #[test]
    fn the_turns_that_changed_a_file() {
        let desk = Desk::new();
        let (file, other) = (desk.shop() + "/src/a.txt", desk.shop() + "/src/aa.txt");
        desk.session("s1", &desk.shop(), 1, lines(vec![
            asked("Make it blue\nand quick", "t1", 0),
            vec![changed(&file, &update("red", "blue"), "t1", 5), changed(&file, &update_at(9, "slow", "quick"), "t1", 6)],
            asked("Look at the tests", "t2", 10),
            vec![changed(&other, &update("x", "y"), "t2", 11)],
            asked("Back to red", "t3", 20),
            vec![changed_with(&file, &update("no", "yes"), "t3", 21, "failed"), changed(&file, &update("blue", "red"), "t3", 22)],
        ]));
        let found = desk.turns(FILE, &[]);
        assert_eq!(titles(&found), ["Back to red", "Make it blue"]);
        assert_eq!((found[0].id.as_str(), found[1].id.as_str()), ("t3", "t1"));
        assert_eq!(found[1].prompt, "Make it blue\nand quick");
        assert_eq!(found[1].comparison.left.lines, ["red", "⋯", "slow"]);
        assert_eq!(found[1].comparison.right.numbers, [1, 0, 9]);
        assert_eq!(found[0].comparison.additions(), 1, "what failed changed nothing");
        assert_eq!(found[1].date, 1_800_000_006_000);
        assert_eq!(found[0].folder, None);
        assert_eq!(desk.titles("src/aa.txt", &[]), ["Look at the tests"]);
        assert!(desk.turns("a.txt", &[]).is_empty(), "another file of that name");
    }

    #[test]
    fn a_file_written_and_taken_away() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        desk.session("s1", &desk.shop(), 1, lines(vec![
            asked("Write it", "t1", 0),
            vec![changed(&file, r#"{"type":"add","content":"one\ntwo\n"}"#, "t1", 1), changed(&file, &update_at(2, "two", "2"), "t1", 2)],
            asked("Away with it", "t2", 10),
            vec![changed(&file, r#"{"type":"delete","content":"one\n2\n"}"#, "t2", 11)],
        ]));
        let found = desk.turns(FILE, &[]);
        assert_eq!(found.iter().map(|turn| (turn.is_new, turn.is_gone)).collect::<Vec<_>>(), [(false, true), (true, false)]);
        assert_eq!(found[1].comparison.right.lines, ["one", "2"]);
        assert_eq!(found[0].comparison.deletions(), 2);
    }

    #[test]
    fn a_script_in_between_leaves_two_parts() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        let edits = vec![changed(&file, &update("a", "b"), "t1", 1), changed(&file, &update("c", "d"), "t1", 2)];
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Do it", "t1", 0), edits]));
        let found = desk.turns(FILE, &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].comparison.left.lines, ["a", "⋯", "c"]);
    }

    /// Codex goes on by itself in a turn of its own once a helper is done, and helpers have turns of theirs.
    #[test]
    fn what_came_of_a_turn_is_shown_with_it() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        desk.session("main", &desk.shop(), 1, lines(vec![
            asked("Have it done", "t1", 0),
            vec![started("t2", Some("t1"), 30), changed(&file, &update("b", "c"), "t2", 31)],
            vec![started("t9", None, 40), changed(&file, &update("c", "d"), "t9", 41)],
        ]));
        let helped = vec![started("h1", Some("t1"), 10), changed(&file, &update("a", "b"), "h1", 11)];
        desk.session_of("helper", &desk.shop(), None, "main", 2, helped);
        let found = desk.turns(FILE, &[]);
        assert_eq!(titles(&found), ["Have it done"], "nothing asked for in between: it is all of one turn");
        assert_eq!((&found[0].comparison.left.lines[..], &found[0].comparison.right.lines[..]), (&["a".to_string()][..], &["d".to_string()][..]));
    }

    #[test]
    fn older_records() {
        let desk = Desk::new();
        let (shop, file) = (desk.shop(), desk.shop() + "/src/a.txt");
        let asked = |text: &str, turn: &str, second| {
            vec![
                line("turn_context", &format!("\"turn_id\":\"{turn}\",\"cwd\":{}", json_string(&shop)), second),
                line("event_msg", &format!("\"type\":\"user_message\",\"message\":{}", json_string(text)), second),
            ]
        };
        let changed = |old, new, success: bool, second: usize| {
            let changes = format!("{{{}:{}}}", json_string(&file), update(old, new));
            line("event_msg", &format!("\"type\":\"patch_apply_end\",\"call_id\":\"c{second}\",\"success\":{success},\"changes\":{changes}"), second)
        };
        let context = "# Context from my IDE setup:\n\n## Active file: src/a.txt\n\n## My request for Codex:\nMake it blue\n";
        desk.session("s1", &shop, 1, lines(vec![
            asked(context, "t1", 0),
            vec![changed("red", "blue", true, 1), changed("no", "yes", false, 2)],
            asked("And back", "t2", 10),
            vec![changed("blue", "red", true, 11)],
        ]));
        let found = desk.turns(FILE, &[]);
        assert_eq!(found.iter().map(|turn| turn.prompt.as_str()).collect::<Vec<_>>(), ["And back", "Make it blue"]);
        assert_eq!(found[1].date, 1_800_000_001_000, "when the line was written");
        assert_eq!(found[1].comparison.additions(), 1);
    }

    #[test]
    fn messages_are_read_as_they_were_written() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        let image = r#"{"type":"local_image","path":"/x.png"}"#;
        desk.session("s1", &desk.shop(), 1, vec![
            message(&[text_part("\n  First\n"), image.to_string(), text_part("second")].join(","), "t1", 0),
            message(&text_part("one more thing"), "t1", 1),
            changed(&file, &update("a", "b"), "t1", 2),
            message(image, "t2", 3),
            changed(&file, &update("b", "c"), "t2", 4),
        ]);
        let found = desk.turns(FILE, &[]);
        assert_eq!(found.iter().map(|turn| turn.prompt.clone()).collect::<Vec<_>>(), [l("[Image]", "[图片]"), "First\n\nsecond\n\none more thing".into()]);
        // Nothing tells what was asked for: the change is there all the same.
        desk.session("s2", &desk.shop(), 3, vec![changed(&file, &update("c", "d"), "t5", 50)]);
        let latest = &desk.turns(FILE, &[])[0];
        assert_eq!((latest.prompt.as_str(), latest.title()), ("", ""));
    }

    #[test]
    fn damaged_lines_are_passed_over() {
        let desk = Desk::new();
        let good = changed(&(desk.shop() + "/src/a.txt"), &update("a", "b"), "t1", 2);
        let odd = [&good[..good.len() - 9], "", "[]", "null", &good.replace("\"update\"", "\"renamed\""), &good, &good[..80]].map(str::to_string);
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Do it", "t1", 0), odd.to_vec()]));
        assert_eq!(desk.turns(FILE, &[]).iter().map(|turn| turn.comparison.additions()).collect::<Vec<_>>(), [1]);
        std::fs::write(desk.home().join("sessions/2027/01/01/rollout-x.jsonl"), "no record").unwrap();
        std::fs::write(desk.home().join("sessions/2027/01/01/rollout-y.jsonl"), "").unwrap();
        assert_eq!(desk.titles(FILE, &[]), ["Do it"]);
    }

    #[test]
    fn times_are_read() {
        assert_eq!(milliseconds("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(milliseconds("2027-01-15T08:00:00.250Z"), Some(1_800_000_000_250));
        assert_eq!(milliseconds("2024-02-29T23:59:59Z"), Some(1_709_251_199_000));
        assert_eq!(milliseconds("2024-03-01T00:00:00.5Z"), Some(1_709_251_200_000));
        assert_eq!(milliseconds("2000-12-31T12:00:00.001Z"), Some(978_264_000_001));
        for wrong in ["", "2024-02", "yesterday, at noon, or so", "２０２４-02-29T23:59:59Z"] {
            assert_eq!(milliseconds(wrong), None, "{wrong}");
        }
    }

    // MARK: Other copies of the repository

    #[test]
    fn work_in_another_copy_counts() {
        let desk = Desk::new();
        let (address, remotes) = ("git@github.com:me/shop.git", ["https://github.com/Me/shop"]);
        let folder = |name: &str| desk.at(name).to_string_lossy().into_owned();
        let edits = |name: &str, turn: &str, second| {
            let change = |file: &str, second| changed(&format!("{}/{file}", folder(name)), &update("a", "b"), turn, second);
            vec![change("src/a.txt", second + 1), change("README.md", second + 2)]
        };
        std::fs::create_dir_all(desk.at("other/.git")).unwrap();
        // Started in a copy that is gone by now.
        desk.session_of("s1", &folder("shop-7"), Some(address), "s1", 1, lines(vec![asked("In a copy", "t1", 0), edits("shop-7", "t1", 0)]));
        // Another repository, with a file of the same name.
        let elsewhere = lines(vec![asked("Elsewhere", "t2", 10), edits("other", "t2", 10)]);
        desk.session_of("s2", &folder("other"), Some("git@github.com:me/other.git"), "s2", 2, elsewhere);
        let found = desk.turns(FILE, &remotes);
        assert_eq!(titles(&found), ["In a copy"]);
        assert_eq!(found[0].folder, Some(folder("shop-7")));
        assert_eq!(desk.titles("README.md", &remotes), ["In a copy"], "the session was started there");
        assert!(desk.turns(FILE, &[]).is_empty(), "nothing says it is a copy");

        // From a session here: a linked work tree, one that is gone, and another repository.
        std::fs::create_dir_all(desk.at("shop/.git/worktrees/linked")).unwrap();
        std::fs::create_dir_all(desk.at("linked")).unwrap();
        std::fs::write(desk.at("linked/.git"), format!("gitdir: {}/.git/worktrees/linked\n", desk.shop())).unwrap();
        for (index, name) in ["linked", "gone", "other"].into_iter().enumerate() {
            let (id, second) = (format!("w{index}"), 100 + index * 10);
            desk.session(&id, &desk.shop(), 3 + index, lines(vec![asked(name, &id, second), edits(name, &id, second)]));
        }
        assert_eq!(desk.titles(FILE, &[]), ["gone", "linked"]);
        assert_eq!(desk.titles("README.md", &[]), ["linked"], "a file of that name is in every repository");
    }

    fn begun_in(folder: &str, repository: Option<&str>) -> Session {
        Session { file: PathBuf::new(), folder: folder.to_string(), repository: repository.map(str::to_string), conversation: "x".into() }
    }

    #[test]
    fn which_repository_a_session_was_about() {
        let desk = Desk::new();
        let concerns = |folder: &str, repository, remotes: &[&str]| desk.place("a", remotes).concerns(&begun_in(folder, repository));
        assert!(concerns(&desk.shop(), None, &[]));
        assert!(concerns(&(desk.shop() + "/src"), None, &[]));
        assert!(concerns(&desk.dir.path().to_string_lossy(), None, &[]), "started in the folder it is in");
        assert!(!concerns(&(desk.shop() + "-2"), None, &[]));
        assert!(!concerns("/", None, &[]) && !concerns("", None, &[]));
        assert!(!concerns("/elsewhere", Some("git@github.com:me/shop.git"), &[]));
        assert!(concerns("/elsewhere", Some("git@github.com:me/shop.git"), &["https://github.com/me/shop"]));
        let (home, in_home) = (home_dir(), Place::new(&home_dir().join("shop"), "a", &[]));
        assert!(!in_home.concerns(&begun_in(&home.to_string_lossy(), None)));
        assert!(!in_home.concerns(&begun_in(&home.parent().unwrap().to_string_lossy(), None)));
    }

    #[test]
    fn addresses_of_one_repository() {
        for url in ["https://github.com/me/Shop.git", "https://user:secret@github.com/me/shop", "git@github.com:me/shop.git", "ssh://git@github.com:22/me/shop/", " github.com:me/shop\n"] {
            assert_eq!(address(url), "github.com/me/shop", "{url}");
        }
        assert_ne!(address("https://gitlab.com/me/shop"), address("https://github.com/me/shop"));
        assert_eq!(address("/srv/git/shop.git"), "srv/git/shop");
        assert_eq!(address(""), "");
    }

    #[test]
    fn names_are_found_as_the_records_write_them() {
        let desk = Desk::new();
        let odd = "src/a \"b\" é 购物\\车.txt";
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Odd", "t1", 0), vec![changed(&format!("{}/{odd}", desk.shop()), &update("a", "b"), "t1", 1)]]));
        assert_eq!(desk.titles(odd, &[]), ["Odd"]);
    }

    /// Windows has a file under many names, and they are all the same to it.
    #[test]
    fn paths_as_windows_writes_them() {
        let place = Place::on(true, Path::new(r"C:\Work\Shop"), "src/Ünicode/a.txt", &["https://github.com/me/shop".into()]);
        for folder in [r"C:\Work\Shop", r"c:\work\shop\", r"\\?\C:\Work\Shop\src", "C:/Work/shop", r"C:\Work"] {
            assert!(place.concerns(&begun_in(folder, None)), "{folder}");
        }
        for folder in [r"C:\Work\Shop 2", r"C:\Wo", r"D:\Work\Shop", ""] {
            assert!(!place.concerns(&begun_in(folder, None)), "{folder}");
        }
        let here = begun_in(r"C:\Work\Shop", None);
        for file in [r"C:\Work\Shop\src\Ünicode\a.txt", r"\\?\c:\work\SHOP\SRC\ünicode\A.TXT", "C:/Work/Shop/src/Ünicode/a.txt"] {
            assert_eq!(place.copy(file, &here, true), Some(String::new()), "{file}");
        }
        // Another copy by its own name, as it was written down.
        assert_eq!(place.copy(r"D:\No such\İ-7\src\Ünicode\a.txt", &here, true), Some(r"D:\No such\İ-7".into()));
        assert_eq!(place.copy(r"D:\No such\İ-7\src\Ünicode\a.txt", &here, false), None);
        assert_eq!(place.copy(r"C:\Work\Shop\src\a.txt", &here, true), None);
        let on_a_share = Place::on(true, Path::new(r"\\Server\Work\shop"), "a.txt", &[]);
        assert_eq!(on_a_share.copy(r"\\?\UNC\server\work\shop\a.txt", &here, true), Some(String::new()));
        // Written down inside WSL: a drive by where it is mounted, a distro's own folder by its path there.
        for folder in ["/mnt/c/Work/Shop", "/mnt/c/Work/Shop/src", "/mnt/c/Work"] {
            assert!(place.concerns(&begun_in(folder, None)), "{folder}");
        }
        assert!(!place.concerns(&begun_in("/mnt/d/Work/Shop", None)) && !place.concerns(&begun_in("/mnt/cd/Work/Shop", None)));
        assert_eq!(place.copy("/mnt/c/Work/Shop/src/Ünicode/a.txt", &here, true), Some(String::new()));
        let in_a_distro = Place::on(true, Path::new(r"\\wsl.localhost\Ubuntu\home\me\shop"), "src/a.txt", &[]);
        assert!(in_a_distro.concerns(&begun_in("/home/me/shop", None)) && !in_a_distro.concerns(&begun_in("/home/me/site", None)));
        assert_eq!(in_a_distro.copy("/home/me/shop/src/a.txt", &here, false), Some(String::new()));
        // Elsewhere a backslash is a character like any other, and there are capitals.
        let there = Place::on(false, Path::new("/work/shop"), "a.txt", &[]);
        assert_eq!(there.copy("/work/shop/a.txt", &here, true), Some(String::new()));
        assert_eq!(there.copy("/work/Shop/a.txt", &here, true), None);
        assert_eq!(there.copy("/work/shop\\a.txt", &here, true), None);
    }

    // MARK: Sessions

    #[test]
    fn sessions_are_read_once_and_found_packed() {
        let desk = Desk::new();
        let file = desk.session_of("s1", &desk.shop(), Some("x"), "s1", 1, vec![]);
        desk.session_of("s2", "/work\\shop", None, "s1", 2, vec![]);
        let sessions = Sessions::default();
        let first = sessions.all(&desk.home(), &|| false);
        assert_eq!(first.iter().map(|s| s.folder.as_str()).collect::<Vec<_>>(), ["/work\\shop", &desk.shop()], "the latest first");
        assert!(first.iter().all(|s| s.conversation == "s1"));
        assert_eq!(first.iter().map(|s| s.repository.as_deref()).collect::<Vec<_>>(), [None, Some("x")]);
        // Packed since, and put away: known all the same, and found where it is now.
        let packed = desk.home().join("archived_sessions").join(format!("{}.zst", name_of(&file)));
        std::fs::create_dir_all(packed.parent().unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::write(&packed, "unread").unwrap();
        let again = sessions.all(&desk.home(), &|| false);
        assert_eq!((again.len(), again[1].folder.as_str(), &again[1].file), (2, desk.shop().as_str(), &packed));
        assert!(Sessions::default().all(&desk.at("no codex here"), &|| false).is_empty());
    }

    /// The whole of a session, packed as Codex packs them after a week.
    #[test]
    fn packed_sessions_are_read() {
        let desk = Desk::new();
        let edits = lines(vec![asked("Do it", "t1", 0), vec![changed(&(desk.shop() + "/src/a.txt"), &update("a", "b"), "t1", 1)]]);
        let file = desk.session("s1", &desk.shop(), 1, edits);
        let packed = ruzstd::encoding::compress_to_vec(&std::fs::read(&file).unwrap()[..], ruzstd::encoding::CompressionLevel::Fastest);
        std::fs::remove_file(&file).unwrap();
        std::fs::write(file.with_extension("jsonl.zst"), packed).unwrap();
        assert_eq!(desk.titles(FILE, &[]), ["Do it"]);
    }

    #[test]
    fn what_a_session_changed_is_read_once() {
        let desk = Desk::new();
        let (a, b) = (desk.shop() + "/src/a.txt", desk.shop() + "/src/b.txt");
        let file = desk.session("s1", &desk.shop(), 1, lines(vec![asked("Do it", "t1", 0), vec![changed(&a, &update("a", "b"), "t1", 1)]]));
        let sessions = Sessions::default();
        let found = |path| titles(&desk.reports(&sessions, path, &[]).pop().unwrap().turns);
        assert_eq!(found(FILE), ["Do it"]);
        // As long as before, so taken for the same.
        let mut text = std::fs::read_to_string(&file).unwrap().replace("a.txt", "b.txt");
        std::fs::write(&file, &text).unwrap();
        assert!(found("src/b.txt").is_empty());
        // More is written while the session goes on.
        for line in lines(vec![asked("And that", "t2", 10), vec![changed(&b, &update("b", "c"), "t2", 11)]]) {
            text += "\n";
            text += &line;
        }
        std::fs::write(&file, text).unwrap();
        assert_eq!(found("src/b.txt"), ["And that", "Do it"]);
    }

    #[test]
    fn a_session_that_has_only_just_begun_is_read_later() {
        let desk = Desk::new();
        let edits = lines(vec![asked("Do it", "t1", 0), vec![changed(&(desk.shop() + "/src/a.txt"), &update("a", "b"), "t1", 1)]]);
        let file = desk.session("s1", &desk.shop(), 1, edits);
        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, "").unwrap();
        let sessions = Sessions::default();
        assert_eq!(sessions.know(&[desk.place("", &[])], &desk.home()), [false]);
        assert!(sessions.all(&desk.home(), &|| false).is_empty());
        std::fs::write(&file, whole).unwrap();
        assert_eq!(sessions.know(&[desk.place("", &[])], &desk.home()), [true]);
        assert_eq!(titles(&desk.reports(&sessions, FILE, &[]).pop().unwrap().turns), ["Do it"]);
    }

    #[test]
    fn sessions_about_the_repository_are_looked_through_first() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Here", "t1", 0), vec![changed(&file, &update("a", "b"), "t1", 1)]]));
        desk.session("s2", "/somewhere/else", 5, lines(vec![asked("From elsewhere", "t2", 10), vec![changed(&file, &update("b", "c"), "t2", 11)]]));
        desk.session("s3", &desk.shop(), 2, lines(vec![asked("Here too", "t3", 5), vec![changed(&file, &update("b", "c"), "t3", 6)]]));
        for id in 0..40 {
            desk.session(&format!("n{id}"), "/somewhere/else", 6, vec![]);
        }
        let reports = desk.reports(&Sessions::default(), FILE, &[]);
        assert_eq!(titles(&reports.last().unwrap().turns), ["From elsewhere", "Here too", "Here"]);
        // It is the oldest of all, and yet not the last to be found.
        let here = reports.iter().position(|p| titles(&p.turns).contains(&"Here".to_string())).unwrap();
        assert!(reports[here].done < 30, "{}", reports[here].done);
        let has_both = |p: &Progress| ["Here", "Here too"].iter().all(|title| p.turns.iter().any(|turn| turn.title() == *title));
        assert!(reports.iter().all(|p| p.total == 43 && p.is_nearly_all == has_both(p)));
        assert!(!reports[0].is_nearly_all, "each is told of as it is found");
    }

    /// One begun from another has what came before in it once more.
    #[test]
    fn what_two_sessions_tell_counts_once() {
        let desk = Desk::new();
        let file = desk.shop() + "/src/a.txt";
        let first = lines(vec![asked("Make it blue", "t1", 0), vec![changed(&file, &update("red", "blue"), "t1", 1)]]);
        desk.session("s1", &desk.shop(), 1, first.clone());
        let second = lines(vec![first, asked("And back", "t2", 10), vec![changed(&file, &update("blue", "red"), "t2", 11)]]);
        desk.session_of("s2", &desk.shop(), None, "s1", 2, second);
        let found = desk.turns(FILE, &[]);
        assert_eq!(found.iter().map(|turn| (turn.prompt.as_str(), turn.comparison.additions())).collect::<Vec<_>>(), [("And back", 1), ("Make it blue", 1)]);
    }

    #[test]
    fn nothing_is_reported_once_it_is_stopped() {
        let desk = Desk::new();
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Do it", "t1", 0), vec![changed(&(desk.shop() + "/src/a.txt"), &update("a", "b"), "t1", 1)]]));
        let sessions = Sessions::default();
        // At once, and at every later moment it asks.
        for after in 0..12 {
            let asked = AtomicUsize::new(0);
            let stopped = || asked.fetch_add(1, Ordering::Relaxed) >= after;
            let mut reports = 0;
            sessions.look(&desk.place(FILE, &[]), &desk.home(), &stopped, &mut |_| reports += 1);
            assert!(reports == 0 || !stopped() || asked.load(Ordering::Relaxed) > after, "{after}");
            if after == 0 {
                assert_eq!(reports, 0);
            }
        }
        // And nothing half read is remembered.
        assert_eq!(titles(&desk.reports(&sessions, FILE, &[]).pop().unwrap().turns), ["Do it"]);
    }

    #[test]
    fn whether_codex_was_used_here() {
        let desk = Desk::new();
        let places = [Place::new(&desk.at("other"), "", &[]), desk.place("", &[])];
        assert!(!exist(&desk.home()));
        assert_eq!(Sessions::default().know(&places, &desk.home()), [false, false]);
        desk.session("s1", &(desk.shop() + "/src"), 1, vec![]);
        assert!(exist(&desk.home()));
        let sessions = Sessions::default();
        assert_eq!(sessions.know(&places, &desk.home()), [false, true]);
        desk.session("s2", &desk.at("other").to_string_lossy(), 2, vec![]);
        assert_eq!(sessions.know(&places, &desk.home()), [true, true]);
    }

    /// The folder may have been moved to another disk.
    #[cfg(unix)]
    #[test]
    fn records_behind_a_link_are_found() {
        let desk = Desk::new();
        desk.session("s1", &desk.shop(), 1, lines(vec![asked("Do it", "t1", 0), vec![changed(&(desk.shop() + "/src/a.txt"), &update("a", "b"), "t1", 1)]]));
        std::fs::rename(desk.home().join("sessions"), desk.at("moved")).unwrap();
        std::os::unix::fs::symlink(desk.at("moved"), desk.home().join("sessions")).unwrap();
        assert_eq!(desk.titles(FILE, &[]), ["Do it"]);
    }
}
