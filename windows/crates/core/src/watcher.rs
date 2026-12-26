//! Recursive file watcher for one repository, or for one file (ReadDirectoryChangesW on Windows, inotify on Linux,
//! FSEvents on the Mac harness).
//!
//! Events are coalesced over a quarter second. Events from inside `.git` are filtered down to the few files that
//! actually signal a state change (HEAD, index, refs), which keeps git's own object churn from triggering refresh
//! storms.
//!
//! The system notes changes down in a buffer. When more happens than fits before we read it, as while a compiler keeps
//! every core busy, it drops them and says no more than that (#202): anything may have changed then, git's state too.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};

/// How long events are gathered before the callback hears of them.
pub const LATENCY: Duration = Duration::from_millis(250);

/// What happened since the callback was last called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Files of the working tree changed.
    pub files: bool,
    /// Git's state changed: HEAD, the index or a ref.
    pub git_state: bool,
    /// Nothing more will be told, or not of everything: the folder is gone or its drive is, or the system has no room
    /// for more watches. Changes have to be looked for from here on.
    pub ended: bool,
}

/// What the system says at a time.
enum Told {
    Paths(Vec<PathBuf>),
    /// It dropped changes, whatever they were.
    Dropped,
    Ended,
}

pub struct FileWatcher {
    // Dropping the watcher closes the channel, which ends the coalescing thread.
    _watcher: notify::RecommendedWatcher,
}

/// What one path means for the app: a file of the working tree that changed, a change of git's state, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relevance {
    File,
    GitState,
    Ignored,
}

/// Sorts a changed path. Works on either kind of separator.
pub fn classify(path: &str) -> Relevance {
    let p = path.replace('\\', "/");
    if let Some(at) = p.find("/.git/") {
        let inner = &p[at + 6..];
        if inner.ends_with(".lock") {
            return Relevance::Ignored;
        }
        let name = inner.rsplit('/').next().unwrap_or(inner);
        // Not FETCH_HEAD: every fetch rewrites it, one that brought nothing too (#51); a fetch that brought something
        // moved a ref under refs/ or in packed-refs.
        if ["HEAD", "index", "ORIG_HEAD", "MERGE_HEAD", "packed-refs"].contains(&name)
            || inner.starts_with("refs/")
        {
            return Relevance::GitState;
        }
        return Relevance::Ignored;
    }
    if p.ends_with("/.git") {
        return Relevance::Ignored;
    }
    Relevance::File
}

/// Reads what the system says; None for what does not matter.
fn told(result: notify::Result<notify::Event>, root: &Path) -> Option<Told> {
    match result {
        Ok(event) if event.need_rescan() => Some(Told::Dropped),
        Ok(event) if event.kind.is_access() => None,
        Ok(event) if event.kind.is_remove() && event.paths.iter().any(|p| p == root) => Some(Told::Ended),
        Ok(event) => Some(Told::Paths(event.paths)),
        Err(_) => Some(Told::Ended),
    }
}

/// The same for one file, of which the folder it is in is watched: what happens to the others there is nothing.
fn told_of_file(result: notify::Result<notify::Event>, folder: &Path, name: &OsStr) -> Option<Told> {
    match told(result, folder)? {
        // By its name alone: wherever the file is, in a `.git` too, it is the one that was asked for.
        Told::Paths(paths) => paths.iter().any(|p| p.file_name().is_some_and(|n| is_same_name(n, name))).then(|| Told::Paths(vec![name.into()])),
        other => Some(other),
    }
}

fn is_same_name(a: &OsStr, b: &OsStr) -> bool {
    a == b || (cfg!(any(windows, target_os = "macos")) && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase())
}

/// What was said within `LATENCY`, in one.
fn sum_up(all: Vec<Told>) -> Changes {
    let mut changes = Changes::default();
    for told in all {
        match told {
            Told::Paths(paths) => {
                for path in paths {
                    // Thousands come at once while something is built.
                    if changes.files && changes.git_state {
                        break;
                    }
                    match classify(&path.to_string_lossy()) {
                        Relevance::File => changes.files = true,
                        Relevance::GitState => changes.git_state = true,
                        Relevance::Ignored => {}
                    }
                }
            }
            Told::Dropped => (changes.files, changes.git_state) = (true, true),
            Told::Ended => changes = Changes { files: true, git_state: true, ended: true },
        }
    }
    changes
}

impl FileWatcher {
    /// Starts watching `root`. `callback` runs on the watcher's own thread; never with nothing changed.
    pub fn new(root: &Path, callback: impl Fn(Changes) + Send + 'static) -> notify::Result<Self> {
        let watched = root.to_path_buf();
        Self::start(root, RecursiveMode::Recursive, move |result| told(result, &watched), callback)
    }

    /// Starts watching one file, by its real path: written, replaced, deleted, there again. The system watches the
    /// folder it is in, as most programs replace a file they save, and a watch on the file would go with the old one.
    pub fn of_file(file: &Path, callback: impl Fn(Changes) + Send + 'static) -> notify::Result<Self> {
        let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else { return Err(notify::Error::path_not_found()) };
        let (watched, name) = (folder.to_path_buf(), name.to_os_string());
        Self::start(folder, RecursiveMode::NonRecursive, move |result| told_of_file(result, &watched, &name), callback)
    }

    fn start(
        root: &Path,
        mode: RecursiveMode,
        told: impl Fn(notify::Result<notify::Event>) -> Option<Told> + Send + 'static,
        callback: impl Fn(Changes) + Send + 'static,
    ) -> notify::Result<Self> {
        let (tx, rx) = mpsc::channel::<Told>();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
            if let Some(told) = told(result) {
                let _ = tx.send(told);
            }
        })?;
        watcher.watch(root, mode)?;
        std::thread::Builder::new()
            .name("diffcode-watcher".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let started = Instant::now();
                    let mut all = vec![first];
                    loop {
                        let left = LATENCY.saturating_sub(started.elapsed());
                        if left.is_zero() {
                            break;
                        }
                        match rx.recv_timeout(left) {
                            Ok(more) => all.push(more),
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    let changes = sum_up(all);
                    if changes != Changes::default() {
                        callback(changes);
                    }
                }
            })
            .map_err(|e| notify::Error::generic(&e.to_string()))?;
        Ok(FileWatcher { _watcher: watcher })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_paths() {
        assert_eq!(classify(r"C:\repo\.git\index"), Relevance::GitState);
        assert_eq!(classify("/repo/.git/refs/heads/main"), Relevance::GitState);
        assert_eq!(classify("/repo/.git/index.lock"), Relevance::Ignored);
        assert_eq!(classify("/repo/.git/objects/ab/cdef"), Relevance::Ignored);
        assert_eq!(classify("/repo/.git"), Relevance::Ignored);
        assert_eq!(classify(r"C:\repo\src\main.rs"), Relevance::File);
    }

    #[test]
    fn reports_changes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = FileWatcher::new(&root, move |changes| {
            let _ = tx.send(changes);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(root.join("a.txt"), "x").unwrap();
        assert!(rx.recv_timeout(crate::util::PATIENCE).expect("no event").files);
    }

    /// Written in place, replaced as most programs save, deleted, there again: each is told of. The files beside it and
    /// in folders below are not.
    #[test]
    fn one_file_is_watched_and_those_beside_it_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        let file = folder.join("plan.md");
        std::fs::write(&file, "one").unwrap();
        std::fs::create_dir(folder.join("sub")).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = FileWatcher::of_file(&file, move |changes| {
            let _ = tx.send(changes);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // What was written just before the watch began may still be told of.
        while rx.recv_timeout(LATENCY * 3).is_ok() {}
        std::fs::write(folder.join("other.md"), "x").unwrap();
        std::fs::write(folder.join("sub").join("plan.md"), "x").unwrap();
        assert!(rx.recv_timeout(LATENCY * 3).is_err(), "another file is none of its business");
        let steps: [(&str, &dyn Fn()); 4] = [
            ("written", &|| std::fs::write(&file, "two").unwrap()),
            ("replaced", &|| {
                std::fs::write(folder.join("plan.md.tmp"), "three").unwrap();
                std::fs::rename(folder.join("plan.md.tmp"), &file).unwrap();
            }),
            ("deleted", &|| std::fs::remove_file(&file).unwrap()),
            ("there again", &|| std::fs::write(&file, "four").unwrap()),
        ];
        for (what, step) in steps {
            step();
            let changes = rx.recv_timeout(crate::util::PATIENCE).expect(what);
            assert!(changes.files && !changes.ended, "{what}: {changes:?}");
            while rx.recv_timeout(LATENCY * 2).is_ok() {}
        }
    }

    #[test]
    fn a_watched_file_is_known_by_its_name_alone() {
        use notify::event::{CreateKind, EventKind, Flag, RemoveKind};
        use notify::Event;
        let (folder, name) = (Path::new("/repo/.git"), OsStr::new("config"));
        let hear = |event: Event| told_of_file(Ok(event), folder, name).map(|told| sum_up(vec![told]));
        let at = |kind: EventKind, path: &str| Event::new(kind).add_path(path.into());
        let (made, gone) = (EventKind::Create(CreateKind::Any), EventKind::Remove(RemoveKind::Any));
        let written = Some(Changes { files: true, ..Default::default() });
        assert_eq!(hear(at(made, "/repo/.git/config")), written, "though nothing in .git is a file of the working tree");
        assert_eq!(hear(at(made, "/repo/.git/HEAD")), None);
        assert_eq!(hear(at(gone, "/repo/.git/config")), written);
        assert_eq!(hear(at(gone, "/repo/.git")), Some(Changes { files: true, git_state: true, ended: true }), "with its folder");
        assert!(hear(Event::new(EventKind::Other).set_flag(Flag::Rescan)).is_some_and(|c| c.files), "what was dropped may have been this");
    }

    #[test]
    fn what_the_system_dropped_may_have_been_anything() {
        use notify::event::{AccessKind, CreateKind, EventKind, Flag, RemoveKind};
        use notify::Event;
        let root = Path::new("/repo");
        let sum = |events: Vec<notify::Result<Event>>| sum_up(events.into_iter().filter_map(|e| told(e, root)).collect());
        let at = |kind: EventKind, path: &str| Ok(Event::new(kind).add_path(path.into()));
        let (made, gone) = (EventKind::Create(CreateKind::Any), EventKind::Remove(RemoveKind::Any));
        assert_eq!(sum(vec![at(made, "/repo/a.txt")]), Changes { files: true, ..Default::default() });
        assert_eq!(sum(vec![at(made, "/repo/.git/HEAD")]), Changes { git_state: true, ..Default::default() });
        assert_eq!(sum(vec![at(EventKind::Access(AccessKind::Any), "/repo/a.txt"), at(made, "/repo/.git/objects/ab/c")]), Changes::default());
        // Dropped: no path comes with it, and git's state may be what was lost.
        let dropped = || Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan));
        assert_eq!(sum(vec![dropped()]), Changes { files: true, git_state: true, ended: false });
        // The watch is over: with an error, or with the folder itself.
        let over = Changes { files: true, git_state: true, ended: true };
        assert_eq!(sum(vec![Err(notify::Error::generic("the drive is gone"))]), over);
        assert_eq!(sum(vec![at(gone, "/repo")]), over);
        assert_eq!(sum(vec![at(gone, "/repo/a.txt"), dropped()]), Changes { ended: false, ..over });
    }

    /// As a compiler writes its output while a commit is made: Windows drops part of it, and the branch may be in that.
    #[test]
    fn a_branch_that_moves_while_much_is_written_is_told_of() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let heads = root.join(".git/refs/heads");
        std::fs::create_dir_all(&heads).unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = FileWatcher::new(&root, move |changes| {
            let _ = tx.send(changes);
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        for round in 0..3 {
            let done = AtomicBool::new(false);
            std::thread::scope(|s| {
                for _ in 0..cores * 2 {
                    s.spawn(|| while !done.load(Ordering::Relaxed) { std::hint::spin_loop() });
                }
                let writers: Vec<_> = (0..8)
                    .map(|n| {
                        let folder = root.join(format!("build/{round}/some-longer-folder-name-{n}"));
                        s.spawn(move || {
                            std::fs::create_dir_all(&folder).unwrap();
                            for file in 0..250 {
                                std::fs::write(folder.join(format!("GeneratedOutputOfTheBuildNumber{file:05}.class")), "x").unwrap();
                            }
                        })
                    })
                    .collect();
                std::thread::sleep(Duration::from_millis(40));
                std::fs::write(heads.join("main.lock"), round.to_string()).unwrap();
                std::fs::rename(heads.join("main.lock"), heads.join("main")).unwrap();
                for writer in writers {
                    writer.join().unwrap();
                }
                done.store(true, Ordering::Relaxed);
            });
            let until = Instant::now() + crate::util::PATIENCE;
            while !rx.recv_timeout(until.saturating_duration_since(Instant::now())).expect("the branch moved, and nothing said so").git_state {}
            // What is still on its way of this round is none of the next.
            while rx.recv_timeout(LATENCY * 2).is_ok() {}
        }
    }
}
