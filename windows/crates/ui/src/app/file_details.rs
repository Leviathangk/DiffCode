//! Sizes, write times and last-commit times behind the tree's details column.
//!
//! Nothing here reads the disk or git on the thread that draws: `known_facts` and `commit_dates` only answer from what
//! has already been read, `request` does the reading on threads of its own, and the window redraws when it is done
//! (`busy` is what the tree watches for). What a row shows follows the repository: a changed file drops its size and
//! write time, a new HEAD drops the commit times.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use crate::platform::Waker;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::git;
use crate::core::util::local_time;

#[derive(Default)]
struct Cache {
    /// Path → size and write time.
    facts: HashMap<PathBuf, (u64, SystemTime)>,
    /// Paths that were asked for and could not be read (a file deleted in the work tree, a path on another computer).
    unreadable: HashSet<PathBuf>,
    /// Repository root → relative path → last commit time.
    commits: HashMap<PathBuf, Arc<HashMap<String, SystemTime>>>,
    /// Paths whose size and write time are being read.
    reading: HashSet<PathBuf>,
    /// Repositories whose walk is running.
    walking: HashSet<PathBuf>,
    /// Repository root → generation, raised whenever something it holds is dropped.
    generations: HashMap<PathBuf, u64>,
    /// Repository root → how many times its numbers have changed, so its rows can be built again.
    versions: HashMap<PathBuf, u64>,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

/// How many times a repository's numbers have changed: its rows are built again when it does.
pub fn read_version(root: &Path) -> u64 {
    cache().lock().ok().and_then(|c| c.versions.get(root).copied()).unwrap_or(0)
}

/// Seconds since 1970, as the date formatter counts.
pub fn secs_of(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A size as the tree writes it: "820 B", "13.2 KB", "7.0 MB".
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // A tenth of a unit while the numbers are small: "13.2 KB", not "13 KB"; whole numbers when they are not.
    let number = if unit == 0 {
        format!("{}", value.round() as u64)
    } else if value < 100.0 {
        format!("{value:.1}")
    } else {
        format!("{}", value.round() as u64)
    };
    format!("{number} {}", UNITS[unit])
}

/// A moment as the tree writes it: "2024/10/23 15:14", in local time.
pub fn date_text(time: SystemTime) -> String {
    let t = local_time(secs_of(time));
    format!("{:04}/{:02}/{:02} {:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute)
}

/// What has already been read of a file; `None` until `request` has been round. Never touches the disk.
pub fn known_facts(path: &Path) -> Option<(u64, SystemTime)> {
    cache().lock().ok().and_then(|c| c.facts.get(path).copied())
}

/// Whether a file was asked for and could not be read, so it is not asked for again.
pub fn is_unreadable(path: &Path) -> bool {
    cache().lock().map(|c| c.unreadable.contains(path)).unwrap_or(false)
}

/// The commit times read for a repository so far, shared rather than copied: `None` while none have been.
pub fn commit_dates(root: &Path) -> Option<Arc<HashMap<String, SystemTime>>> {
    cache().lock().ok().and_then(|c| c.commits.get(root).cloned())
}

/// Reads, on threads of its own, whatever is not known yet: `paths` and, once per repository, the commit times.
pub fn request(paths: Vec<PathBuf>, root: &Path, waker: Option<Waker>) {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut walk = false;
    let generation;
    {
        let Ok(mut guard) = cache().lock() else { return };
        generation = guard.generations.get(root).copied().unwrap_or(0);
        for path in paths {
            if !guard.facts.contains_key(&path) && !guard.unreadable.contains(&path) && guard.reading.insert(path.clone()) {
                missing.push(path);
            }
        }
        if !guard.commits.contains_key(root) && guard.walking.insert(root.to_path_buf()) {
            walk = true;
        }
    }
    if missing.is_empty() && !walk {
        return;
    }
    let root = root.to_path_buf();
    if !missing.is_empty() {
        let (root, waker) = (root.clone(), waker.clone());
        std::thread::spawn(move || {
            let mut arrived: Vec<(PathBuf, (u64, SystemTime))> = Vec::new();
            let mut failed: Vec<PathBuf> = Vec::new();
            for path in &missing {
                match std::fs::metadata(path).and_then(|metadata| metadata.modified().map(|modified| (metadata.len(), modified))) {
                    Ok(facts) => arrived.push((path.clone(), facts)),
                    Err(_) => failed.push(path.clone()),
                }
            }
            if keep_facts(arrived, failed, &missing, &root, generation) {
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }
    if walk {
        let (root, waker) = (root, waker);
        std::thread::spawn(move || {
            let map = walk_commits(&root);
            if keep_commits(&root, map, generation) {
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }
}

/// Keeps what the thread read, unless the repository changed while it was reading: an answer that started before an
/// invalidation is about a file that has since been written, and is thrown away. Says whether to wake the window.
fn keep_facts(arrived: Vec<(PathBuf, (u64, SystemTime))>, failed: Vec<PathBuf>, paths: &[PathBuf], root: &Path, generation: u64) -> bool {
    let Ok(mut guard) = cache().lock() else { return false };
    for path in paths {
        guard.reading.remove(path);
    }
    if guard.generations.get(root).copied().unwrap_or(0) != generation {
        return false;
    }
    for (path, facts) in arrived {
        guard.facts.insert(path, facts);
    }
    for path in failed {
        guard.unreadable.insert(path);
    }
    let next = guard.versions.get(root).copied().unwrap_or(0) + 1;
    guard.versions.insert(root.to_path_buf(), next);
    true
}

fn keep_commits(root: &Path, map: HashMap<String, SystemTime>, generation: u64) -> bool {
    let Ok(mut guard) = cache().lock() else { return false };
    guard.walking.remove(root);
    if guard.generations.get(root).copied().unwrap_or(0) != generation {
        return false;
    }
    guard.commits.insert(root.to_path_buf(), Arc::new(map));
    let next = guard.versions.get(root).copied().unwrap_or(0) + 1;
    guard.versions.insert(root.to_path_buf(), next);
    true
}

/// One `git log` walk for the whole repository: newest commit first, so the first time a path is seen is its last.
fn walk_commits(root: &Path) -> HashMap<String, SystemTime> {
    let mut map = HashMap::new();
    let args = ["-c", "core.quotepath=false", "log", "--no-renames", "--name-only", "--format=@@%ct", "-n", "3000"];
    let Ok(text) = git::run_string(root, args) else { return map };
    if text.len() > 24_000_000 {
        return map;
    }
    let mut current = UNIX_EPOCH;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some(secs) = line.strip_prefix("@@") {
            if let Ok(secs) = secs.trim().parse::<u64>() {
                current = UNIX_EPOCH + std::time::Duration::from_secs(secs);
            }
        } else {
            map.entry(line.to_string()).or_insert(current);
        }
    }
    map
}

/// Forgets these files' size and write time — and that they were unreadable, in case they are back — so the next draw
/// reads them again. A save, a rollback, a delete, a checkout all come through here.
pub fn invalidate(paths: &[PathBuf], root: &Path) {
    if paths.is_empty() {
        return;
    }
    if let Ok(mut guard) = cache().lock() {
        for path in paths {
            guard.facts.remove(path);
            guard.unreadable.remove(path);
            guard.reading.remove(path);
        }
        bump(&mut guard, root);
    }
}

/// Forgets every file of a repository: a checkout, a pull or a rollback of many files makes them all uncertain.
pub fn invalidate_all(root: &Path) {
    if let Ok(mut guard) = cache().lock() {
        guard.facts.retain(|path, _| !path.starts_with(root));
        guard.unreadable.retain(|path| !path.starts_with(root));
        guard.reading.retain(|path| !path.starts_with(root));
        bump(&mut guard, root);
    }
}

/// Forgets a repository's commit times, so the next draw walks the log again (a commit, a pull, a checkout).
pub fn forget_commits(root: &Path) {
    if let Ok(mut guard) = cache().lock() {
        guard.commits.remove(root);
        guard.walking.remove(root);
        bump(&mut guard, root);
    }
}

fn bump(guard: &mut Cache, root: &Path) {
    let generation = guard.generations.get(root).copied().unwrap_or(0) + 1;
    let version = guard.versions.get(root).copied().unwrap_or(0) + 1;
    guard.generations.insert(root.to_path_buf(), generation);
    guard.versions.insert(root.to_path_buf(), version);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn wait_for_facts(path: &Path) -> Option<(u64, SystemTime)> {
        for _ in 0..300 {
            if let Some(facts) = known_facts(path) {
                return Some(facts);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[test]
    fn sizes_are_written_as_the_tree_writes_them() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(820), "820 B");
        assert_eq!(size_text(13_540), "13.2 KB");
        assert_eq!(size_text(7 * 1024 * 1024), "7.0 MB");
        assert_eq!(size_text(250 * 1024 * 1024), "250 MB");
    }

    /// Zero-padded, so it sorts and reads the same as the date the Mac app writes.
    #[test]
    fn a_date_is_written_zero_padded_with_slashes() {
        let text = date_text(UNIX_EPOCH + Duration::from_secs(1_729_676_040));
        assert_eq!(text.matches('/').count(), 2, "{text}");
        assert_eq!(text.matches(':').count(), 1, "{text}");
        assert_eq!(text.len(), 16, "{text}");
    }

    /// The numbers are not known until they have been asked for, and asking reads them off this thread.
    #[test]
    fn facts_arrive_from_a_thread_and_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("HELP.md");
        std::fs::write(&file, "# help\n").unwrap();
        assert!(known_facts(&file).is_none(), "nothing is read before it is asked for");
        request(vec![file.clone()], dir.path(), None);
        assert_eq!(wait_for_facts(&file).unwrap().0, 7);
    }

    /// **A file that cannot be read is asked for once.**
    #[test]
    fn a_file_that_cannot_be_read_is_asked_for_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gone.txt");
        request(vec![file.clone()], dir.path(), None);
        for _ in 0..300 {
            if is_unreadable(&file) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(is_unreadable(&file), "the failure itself is remembered");
        // The commit walk of the same request may still be finishing; let it land, so only the second request is measured.
        std::thread::sleep(Duration::from_millis(300));
        let version = read_version(dir.path());
        request(vec![file.clone()], dir.path(), None);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(read_version(dir.path()), version, "not asked for again");

        std::fs::write(&file, "# back\n").unwrap();
        invalidate(std::slice::from_ref(&file), dir.path());
        assert!(!is_unreadable(&file));
        request(vec![file.clone()], dir.path(), None);
        assert_eq!(wait_for_facts(&file).unwrap().0, 7);
    }

    /// **A second save is read again**, even though the status it produces equals the one before it.
    #[test]
    fn a_second_save_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        request(vec![file.clone()], dir.path(), None);
        assert_eq!(wait_for_facts(&file).unwrap().0, 4);

        std::fs::write(&file, "one\ntwo\n").unwrap();
        invalidate(std::slice::from_ref(&file), dir.path());
        assert!(known_facts(&file).is_none());
        request(vec![file.clone()], dir.path(), None);
        assert_eq!(wait_for_facts(&file).unwrap().0, 8);
    }

    /// A commit drops the commit times, a checkout drops every size and write time, and a read from before either is
    /// thrown away rather than stored.
    #[test]
    fn generations_drop_what_came_too_late() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "before\n").unwrap();
        request(vec![file.clone()], dir.path(), None);
        invalidate(std::slice::from_ref(&file), dir.path());
        std::thread::sleep(Duration::from_millis(300));
        assert!(known_facts(&file).is_none(), "the stale answer was dropped");

        request(vec![file.clone()], dir.path(), None);
        assert_eq!(wait_for_facts(&file).unwrap().0, 7);
        forget_commits(dir.path());
        invalidate_all(dir.path());
        assert!(known_facts(&file).is_none());
    }
}
