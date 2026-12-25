//! The pictures a document shows: files of this computer, found from where the document is, read once and again
//! when they change; a commit's version shows the commit's pictures, and pictures on the web come when Settings
//! says so. Those two are read in the background into files of this process's own.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use super::model::Pictures;
use crate::geom::Size;
use crate::paint::{Backend, ImageSource};
use crate::platform::{HttpBytes, Waker};

/// Larger files are not read: a picture that size is not one for a page of text.
const LIMIT: u64 = 48 * 1024 * 1024;

struct Entry {
    modified: Option<SystemTime>,
    length: u64,
    picture: Option<(ImageSource, Size)>,
}

#[derive(Default)]
pub struct PictureStore {
    /// The folder of the document, and of the repository (a path that starts with `/` counts from there).
    base: Option<PathBuf>,
    root: Option<PathBuf>,
    entries: HashMap<PathBuf, Entry>,
    revision: Option<Revision>,
    web: Option<HttpBytes>,
    waker: Option<Waker>,
    /// How many pictures read in the background had arrived when this store last looked.
    seen: u64,
}

/// Where pictures are read from when the document is a commit's version: the same commit, with git (so a picture
/// shows as it was then, and a repository on another computer has them too).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub commit: String,
    /// The document's folder in the repository ("" at the top).
    pub folder: String,
    pub repository: PathBuf,
}

/// Pictures read in the background, by what they were read for, for the whole process.
#[derive(Default)]
struct Fetched {
    files: HashMap<String, PathBuf>,
    failed: HashSet<String>,
    loading: HashSet<String>,
}

fn fetched() -> &'static Mutex<Fetched> {
    static FETCHED: OnceLock<Mutex<Fetched>> = OnceLock::new();
    FETCHED.get_or_init(Default::default)
}

/// How many pictures read in the background have arrived.
static ARRIVALS: AtomicU64 = AtomicU64::new(0);

/// Where a picture read for `key` is kept: named by a digest of the key, with the extension the picture had.
fn picture_file(key: &str, extension: &str) -> PathBuf {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    let name = format!("{:016x}{:04x}", hasher.finish(), key.len() & 0xffff);
    let folder = crate::core::diff::scratch_directory().join("pictures");
    let _ = std::fs::create_dir_all(&folder);
    let kept = extension.len() <= 5 && !extension.is_empty() && extension.chars().all(|c| c.is_ascii_alphanumeric());
    folder.join(if kept { format!("{name}.{}", extension.to_ascii_lowercase()) } else { name })
}

/// A reference's path from the top of the repository: from the document's folder, or from the top when it starts
/// with `/`. None when it would leave the repository.
pub fn repository_path(path: &str, folder: &str) -> Option<String> {
    let joined = match path.strip_prefix('/') {
        Some(rooted) => rooted.to_string(),
        None if folder.is_empty() => path.to_string(),
        None => format!("{folder}/{path}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The extension at the end of a path or an address, before any `?` or `#`.
fn extension_of(path: &str) -> String {
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, extension)| extension.to_string()).unwrap_or_default()
}

/// Standard base64, white space ignored.
fn base64_decoded(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        bits = (bits << 6) | value as u32;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// Whether a reference leads to the network (or holds the picture itself), and not to a file.
pub fn is_remote(reference: &str) -> bool {
    let lower = reference.trim_start().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//") || lower.starts_with("data:")
}

/// `%41` as `A`, and so on; what is not a valid escape stays as written.
pub fn percent_decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// A path without `.` and `..` parts, as far as that can be told without asking the disk.
pub fn standardized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl PictureStore {
    /// Where references are counted from. Pictures read from somewhere else are let go.
    pub fn set_place(&mut self, base: Option<PathBuf>, root: Option<PathBuf>) {
        if self.base != base || self.root != root {
            self.base = base;
            self.root = root;
            self.entries.clear();
        }
    }

    /// Where a commit's version reads its pictures from (None: the working tree), how pictures on the web are fetched
    /// (None: they are not), and what to wake when one read in the background arrives. Returns whether what shows
    /// may change.
    pub fn set_sources(&mut self, revision: Option<Revision>, web: Option<HttpBytes>, waker: Option<Waker>) -> bool {
        let changed = self.revision != revision || self.web.is_some() != web.is_some();
        self.revision = revision;
        self.web = web;
        self.waker = waker;
        changed
    }

    /// The folder of the document and of its repository, where they are on this computer.
    pub fn place(&self) -> (Option<&Path>, Option<&Path>) {
        (self.base.as_deref(), self.root.as_deref())
    }

    /// Whether pictures read in the background have arrived since this was last asked.
    pub fn take_arrivals(&mut self) -> bool {
        let now = ARRIVALS.load(Ordering::SeqCst);
        std::mem::replace(&mut self.seen, now) != now
    }

    /// The file a reference names, if it is a file on this computer that exists, or one read for it that has arrived.
    pub fn resolve(&self, reference: &str) -> Option<PathBuf> {
        let trimmed = reference.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("data:") {
            return inline_picture(trimmed);
        }
        if is_remote(trimmed) {
            let web = self.web.clone()?;
            let url = if lower.starts_with("//") { format!("https:{trimmed}") } else { trimmed.to_string() };
            let extension = extension_of(&url);
            return self.fetch(format!("web {url}"), &extension, move || web(&url));
        }
        let cut = trimmed.find(['#', '?']).unwrap_or(trimmed.len());
        let path = percent_decoded(&trimmed[..cut]);
        if let Some(revision) = self.revision.as_ref().filter(|_| !lower.starts_with("file://")) {
            let in_repository = repository_path(&path, &revision.folder)?;
            let object = format!("{}:{in_repository}", revision.commit);
            let repository = revision.repository.clone();
            let key = format!("git {} {object}", repository.display());
            return self.fetch(key, &extension_of(&in_repository), move || {
                crate::core::git::run(&repository, ["cat-file", "blob", object.as_str()]).map_err(|e| e.to_string())
            });
        }
        let file = if let Some(rest) = path.strip_prefix("file://") {
            PathBuf::from(rest)
        } else if let Some(rest) = path.strip_prefix('/') {
            self.root.as_ref()?.join(rest)
        } else {
            self.base.as_ref()?.join(&path)
        };
        let file = standardized(&file);
        file.is_file().then_some(file)
    }

    /// A picture read in the background: its file once it has arrived, None until then and when it cannot be had.
    fn fetch(&self, key: String, extension: &str, load: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static) -> Option<PathBuf> {
        let mut state = fetched().lock().ok()?;
        if let Some(file) = state.files.get(&key) {
            return Some(file.clone());
        }
        if state.failed.contains(&key) || !state.loading.insert(key.clone()) {
            return None;
        }
        drop(state);
        let file = picture_file(&key, extension);
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let read = load().ok().filter(|bytes| !bytes.is_empty() && bytes.len() as u64 <= LIMIT).is_some_and(|bytes| std::fs::write(&file, bytes).is_ok());
            if let Ok(mut state) = fetched().lock() {
                state.loading.remove(&key);
                if read {
                    state.files.insert(key, file);
                } else {
                    state.failed.insert(key);
                }
            }
            if read {
                ARRIVALS.fetch_add(1, Ordering::SeqCst);
                if let Some(wake) = waker {
                    wake();
                }
            }
        });
        None
    }

    /// Whether a picture that was read has changed on disk since (or is gone).
    pub fn any_changed(&self) -> bool {
        self.entries.iter().any(|(path, entry)| {
            let meta = std::fs::metadata(path).ok();
            meta.as_ref().and_then(|m| m.modified().ok()) != entry.modified || meta.map_or(0, |m| m.len()) != entry.length
        })
    }

    /// The picture in a file and its size, read again when the file has changed.
    pub fn picture(&mut self, path: &Path, backend: &dyn Backend) -> Option<(ImageSource, Size)> {
        let meta = std::fs::metadata(path).ok()?;
        let (modified, length) = (meta.modified().ok(), meta.len());
        if let Some(entry) = self.entries.get(path) {
            if entry.modified == modified && entry.length == length {
                return entry.picture.clone();
            }
        }
        let picture = (length <= LIMIT)
            .then(|| std::fs::read(path).ok())
            .flatten()
            .map(|bytes| ImageSource::new(Arc::new(bytes)))
            .and_then(|source| backend.image_size(&source).filter(|s| s.w >= 1.0 && s.h >= 1.0).map(|size| (source, size)));
        self.entries.insert(path.to_path_buf(), Entry { modified, length, picture: picture.clone() });
        picture
    }
}

/// A picture written into its reference (`data:image/png;base64,…`), put in a file of its own.
fn inline_picture(reference: &str) -> Option<PathBuf> {
    let (header, payload) = reference.get(5..)?.split_once(',')?;
    let header = header.to_ascii_lowercase();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    reference.hash(&mut hasher);
    let key = format!("data {:016x} {}", hasher.finish(), reference.len());
    let mut state = fetched().lock().ok()?;
    if let Some(file) = state.files.get(&key) {
        return Some(file.clone());
    }
    if state.failed.contains(&key) {
        return None;
    }
    let bytes = if header.ends_with(";base64") { base64_decoded(payload) } else { Some(percent_decoded(payload).into_bytes()) };
    let extension = ["svg", "png", "gif", "jpeg", "webp", "bmp"].into_iter().find(|kind| header.contains(kind)).unwrap_or("");
    let file = picture_file(&key, extension);
    match bytes.filter(|b| !b.is_empty() && b.len() as u64 <= LIMIT).map(|b| std::fs::write(&file, b)) {
        Some(Ok(())) => {
            state.files.insert(key, file.clone());
            Some(file)
        }
        _ => {
            state.failed.insert(key);
            None
        }
    }
}

/// The store, with what it takes to read a picture's size.
pub struct PictureLoader<'a> {
    pub store: &'a mut PictureStore,
    pub backend: &'a dyn Backend,
}

impl Pictures for PictureLoader<'_> {
    fn resolve(&mut self, reference: &str) -> Option<PathBuf> {
        self.store.resolve(reference)
    }

    fn size(&mut self, path: &Path) -> Option<Size> {
        self.store.picture(path, self.backend).map(|(_, size)| size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_decoded_and_found_from_the_document() {
        assert_eq!(percent_decoded("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decoded("100%"), "100%");
        assert_eq!(percent_decoded("%zz%4"), "%zz%4");
        assert_eq!(percent_decoded("%E4%B8%AD"), "中");
        assert_eq!(standardized(Path::new("/a/b/../c/./d")), PathBuf::from("/a/c/d"));
        assert!(is_remote("https://example.com/a.png") && is_remote("//example.com/a.png") && is_remote("data:image/png;base64,AAAA"));
        assert!(!is_remote("docs/a.png"));

        let folder = std::env::temp_dir().join(format!("diffcode-md-pictures-{}", std::process::id()));
        let docs = folder.join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::write(folder.join("logo one.png"), b"x").unwrap();
        let mut store = PictureStore::default();
        assert_eq!(store.resolve("../logo%20one.png"), None, "nowhere to count from yet");
        store.set_place(Some(docs.clone()), Some(folder.clone()));
        assert_eq!(store.resolve("../logo%20one.png?raw=true"), Some(folder.join("logo one.png")));
        assert_eq!(store.resolve("/logo one.png#top"), Some(folder.join("logo one.png")));
        assert_eq!(store.resolve("missing.png"), None);
        assert_eq!(store.resolve("https://example.com/logo.png"), None);
        assert_eq!(store.resolve(".."), None, "a folder is not a picture");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn paths_stay_in_the_repository_and_written_in_pictures_are_read() {
        assert_eq!(repository_path("img/a.png", "docs").as_deref(), Some("docs/img/a.png"));
        assert_eq!(repository_path("./../a.png", "docs").as_deref(), Some("a.png"));
        assert_eq!(repository_path("/x//y.png", "docs").as_deref(), Some("x/y.png"));
        assert_eq!(repository_path("../../a.png", "docs"), None);
        assert_eq!(extension_of("https://example.com/a/b.PNG?raw=true"), "PNG");
        assert_eq!(base64_decoded("aGVs bG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(base64_decoded("aGk"), Some(b"hi".to_vec()));
        assert_eq!(base64_decoded("a*b"), None);

        let store = PictureStore::default();
        let file = store.resolve("data:image/png;base64,aGVsbG8=").expect("written to a file");
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
        assert_eq!(file.extension().and_then(|e| e.to_str()), Some("png"));
        assert_eq!(store.resolve("data:image/png;base64,aGVsbG8="), Some(file), "read once");
        // Pictures on the web are not fetched unless asked for.
        assert_eq!(store.resolve("https://example.com/a.png"), None);
    }

    #[test]
    fn a_commits_version_reads_the_commits_pictures() {
        let folder = std::env::temp_dir().join(format!("diffcode-md-commit-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("docs/img")).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").args(args).current_dir(&folder).output().unwrap();
            assert!(output.status.success(), "git {args:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Test Author"]);
        git(&["config", "user.email", "test@example.com"]);
        std::fs::write(folder.join("docs/img/dot.png"), b"as committed").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let commit = git(&["rev-parse", "HEAD"]);
        std::fs::write(folder.join("docs/img/dot.png"), b"changed since").unwrap();

        let mut store = PictureStore::default();
        let revision = Revision { commit, folder: "docs".into(), repository: folder.clone() };
        assert!(store.set_sources(Some(revision.clone()), None, None));
        assert!(!store.set_sources(Some(revision), None, None), "nothing changed");
        let mut found = store.resolve("img/dot.png");
        for _ in crate::patience() {
            if found.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            found = store.resolve("img/dot.png");
        }
        let file = found.expect("read in the background");
        assert!(store.take_arrivals() && !store.take_arrivals());
        assert_eq!(std::fs::read(&file).unwrap(), b"as committed");
        assert!(!file.starts_with(&folder));
        assert_eq!(store.resolve("img/missing.png"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
