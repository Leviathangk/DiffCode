//! Sizes, write times and last-commit times behind the tree's details column.
//!
//! Nothing here reads the disk or git on the thread that draws: `known_facts` and `commit_dates` only answer from what
//! has already been read, `request` does the reading on threads of its own, and the window redraws when it is done
//! (`busy` is what the tree watches for). What a row shows follows the repository: a changed file drops its size and
//! write time, a new HEAD drops the commit times.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::git;
use crate::core::util::local_time;

#[derive(Default)]
struct Cache {
    /// Path → size and write time.
    facts: HashMap<PathBuf, (u64, SystemTime)>,
    /// Repository root → relative path → last commit time.
    commits: HashMap<PathBuf, HashMap<String, SystemTime>>,
    /// Paths whose size and write time are being read.
    reading: HashSet<PathBuf>,
    /// Repositories whose walk is running.
    walking: HashSet<PathBuf>,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
static VERSION: AtomicU64 = AtomicU64::new(0);

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

/// Bumped when something arrives: the rows are built again, since the tree's key carries it.
pub fn version() -> u64 {
    VERSION.load(Ordering::SeqCst)
}

/// Whether a read is in flight, so the view keeps drawing frames until it lands.
pub fn busy() -> bool {
    cache().lock().map(|c| !c.reading.is_empty() || !c.walking.is_empty()).unwrap_or(false)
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

/// The commit times read for a repository so far; `None` while none have been.
pub fn commit_dates(root: &Path) -> Option<HashMap<String, SystemTime>> {
    cache().lock().ok().and_then(|c| c.commits.get(root).cloned())
}

/// Reads, on threads of its own, whatever is not known yet: `paths` and, once per repository, the commit times.
pub fn request(paths: Vec<PathBuf>, root: &Path) {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut walk = false;
    {
        let Ok(mut guard) = cache().lock() else { return };
        for path in paths {
            if !guard.facts.contains_key(&path) && guard.reading.insert(path.clone()) {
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
        std::thread::spawn(move || {
            let mut arrived: Vec<(PathBuf, (u64, SystemTime))> = Vec::new();
            for path in &missing {
                if let Ok(metadata) = std::fs::metadata(path) {
                    if let Ok(modified) = metadata.modified() {
                        arrived.push((path.clone(), (metadata.len(), modified)));
                    }
                }
            }
            if let Ok(mut guard) = cache().lock() {
                for (path, facts) in arrived {
                    guard.facts.insert(path.clone(), facts);
                    guard.reading.remove(&path);
                }
                for path in &missing {
                    guard.reading.remove(path);
                }
            }
            VERSION.fetch_add(1, Ordering::SeqCst);
        });
    }
    if walk {
        std::thread::spawn(move || {
            let map = walk_commits(&root);
            if let Ok(mut guard) = cache().lock() {
                guard.commits.insert(root.clone(), map);
                guard.walking.remove(&root);
            }
            VERSION.fetch_add(1, Ordering::SeqCst);
        });
    }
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

/// Forgets a file's size and write time, so the next draw reads it again (a save, a rollback, a delete).
pub fn invalidate(path: &Path) {
    if let Ok(mut guard) = cache().lock() {
        guard.facts.remove(path);
        guard.reading.remove(path);
    }
    VERSION.fetch_add(1, Ordering::SeqCst);
}

/// Forgets every file's size and write time: a checkout, a pull or a rollback of many files makes them all uncertain.
pub fn invalidate_all() {
    if let Ok(mut guard) = cache().lock() {
        guard.facts.clear();
        guard.reading.clear();
    }
    VERSION.fetch_add(1, Ordering::SeqCst);
}

/// Forgets a repository's commit times, so the next draw walks the log again (a commit, a pull, a checkout).
pub fn forget_commits(root: &Path) {
    if let Ok(mut guard) = cache().lock() {
        guard.commits.remove(root);
        guard.walking.remove(root);
    }
    VERSION.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sizes_are_written_as_the_tree_writes_them() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(820), "820 B");
        assert_eq!(size_text(13_540), "13.2 KB");
        assert_eq!(size_text(7 * 1024 * 1024), "7.0 MB");
        assert_eq!(size_text(250 * 1024 * 1024), "250 MB");
    }

    #[test]
    fn a_date_is_written_with_slashes() {
        let text = date_text(UNIX_EPOCH + Duration::from_secs(1_729_676_040));
        assert!(text.contains('/') && text.len() >= 16, "unexpected date text: {text}");
    }

    /// The numbers are not known until they have been asked for, and asking reads them off this thread.
    #[test]
    fn facts_arrive_from_a_thread_and_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("HELP.md");
        std::fs::write(&file, "# help\n").unwrap();
        assert!(known_facts(&file).is_none(), "nothing is read before it is asked for");
        request(vec![file.clone()], dir.path());
        for _ in 0..200 {
            if known_facts(&file).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(known_facts(&file).unwrap().0, 7);
    }

    /// A write drops what was read, so the next look sees the new size.
    #[test]
    fn a_write_drops_the_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "one\n").unwrap();
        request(vec![file.clone()], dir.path());
        for _ in 0..200 {
            if known_facts(&file).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(known_facts(&file).unwrap().0, 4);
        std::fs::write(&file, "one\ntwo\n").unwrap();
        invalidate(&file);
        assert!(known_facts(&file).is_none());
    }
}
