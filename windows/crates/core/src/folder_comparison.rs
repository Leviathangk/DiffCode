//! Two folders compared with each other, file by file (#146): what differs, and what only one of them has. Both are
//! only read.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::diff::{join_repo_path, MAX_TEXT_BYTES};
use crate::git::{self, ChangeKind, FileChange};
use crate::text_codec;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// `Modified` is in both and not the same, `Deleted` only on the left, `Added` only on the right.
    pub changes: Vec<FileChange>,
    pub same: usize,
    /// Files and whole folders git leaves out, which were not compared.
    pub ignored: usize,
    /// Files and folders that could not be read: nothing is known of them.
    pub unreadable: Vec<String>,
    /// There were more differences than are listed.
    pub is_cut: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Files whose text differs in white space alone are the same.
    pub ignore_whitespace: bool,
    /// What git leaves out is compared too.
    pub include_ignored: bool,
    pub limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { ignore_whitespace: false, include_ignored: false, limit: 50_000 }
    }
}

/// How far a comparison is, read by the window while it runs; and the way to stop it.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicUsize,
    /// The files that have to be read; 0 until that is known.
    pub total: AtomicUsize,
    pub stopped: AtomicBool,
}

impl Progress {
    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

/// Never compared: what version control and the system keep for themselves.
const NEVER_COMPARED: [&str; 5] = [".git", ".svn", ".hg", ".DS_Store", "Thumbs.db"];

/// `None` when it was stopped. `moved` is called now and then as the files are read, on any thread.
pub fn compare(left: &Path, right: &Path, options: Options, progress: &Progress, moved: impl Fn() + Sync) -> Option<Outcome> {
    let mut outcome = Outcome::default();
    // In both, and to be read to tell.
    let mut pairs: Vec<Pair> = Vec::new();
    let start = [left, right];
    let place = |root: &Path| Some(Place { list: if options.include_ignored { None } else { IgnoreList::of(root, "") }, ignored: false });
    let mut folders = vec![(String::new(), [place(left), place(right)])];
    while let Some((folder, mut places)) = folders.pop() {
        if progress.is_stopped() {
            return None;
        }
        let mut listed: [HashMap<String, Entry>; 2] = Default::default();
        let mut unreadable = false;
        for side in 0..2 {
            let Some(place) = places[side].as_mut() else { continue };
            let path = join_repo_path(start[side], &folder);
            let Some(entries) = entries(&path) else {
                let name = if folder.is_empty() { path.to_string_lossy().into_owned() } else { folder.clone() };
                outcome.unreadable.push(name);
                unreadable = true;
                continue;
            };
            // A repository inside: git answers for what is in it there.
            if !options.include_ignored && !folder.is_empty() && !place.ignored && entries.contains_key(".git") {
                place.list = IgnoreList::of(&path, &folder);
            }
            listed[side] = entries;
        }
        if unreadable {
            // One that could not be read says nothing of what the other has.
            continue;
        }
        let names: BTreeSet<String> = listed.iter().flat_map(|l| l.keys().cloned()).filter(|n| !NEVER_COMPARED.contains(&n.as_str())).collect();
        for name in names {
            let path = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };
            let mut found = [listed[0].remove(&name), listed[1].remove(&name)];
            let ignored: [Option<bool>; 2] = std::array::from_fn(|side| {
                let entry = found[side].as_ref()?;
                places[side].as_ref()?.ignores(&path, matches!(entry, Entry::Folder))
            });
            // Left out where git says so, unless the other side has it and git there does not.
            if ignored.contains(&Some(true)) && !ignored.contains(&Some(false)) {
                outcome.ignored += 1;
                continue;
            }
            let inside: [Option<Place>; 2] = std::array::from_fn(|side| match (&found[side], &places[side]) {
                (Some(Entry::Folder), Some(place)) => Some(Place { list: place.list.clone(), ignored: ignored[side] == Some(true) }),
                _ => None,
            });
            if inside.iter().any(|p| p.is_some()) {
                folders.push((path.clone(), inside));
            }
            for entry in &mut found {
                if matches!(entry, Some(Entry::Folder)) {
                    *entry = None;
                }
            }
            match found {
                [Some(Entry::File(a)), Some(Entry::File(b))] if a == b || options.ignore_whitespace => pairs.push(Pair { path, sizes: (a, b) }),
                [Some(Entry::Link(a)), Some(Entry::Link(b))] if a == b => outcome.same += 1,
                [Some(_), Some(_)] => outcome.changes.push(FileChange::new(path, None, ChangeKind::Modified)),
                [Some(_), None] => outcome.changes.push(FileChange::new(path, None, ChangeKind::Deleted)),
                [None, Some(_)] => outcome.changes.push(FileChange::new(path, None, ChangeKind::Added)),
                [None, None] => {}
            }
        }
    }
    let verdicts = read(&pairs, left, right, options.ignore_whitespace, progress, moved)?;
    for (pair, verdict) in pairs.into_iter().zip(verdicts) {
        match verdict {
            Verdict::Same => outcome.same += 1,
            Verdict::Different => outcome.changes.push(FileChange::new(pair.path, None, ChangeKind::Modified)),
            Verdict::Unreadable => outcome.unreadable.push(pair.path),
        }
    }
    outcome.changes.sort_by(|a, b| a.path.cmp(&b.path));
    outcome.unreadable.sort();
    if outcome.changes.len() > options.limit {
        outcome.changes.truncate(options.limit);
        outcome.is_cut = true;
    }
    Some(outcome)
}

/// What to call the two where there is no room for their paths: their own names, with as many of the folders they are
/// in as it takes to tell one from the other ("old/shop" and "new/shop").
pub fn names(left: &Path, right: &Path) -> (String, String) {
    let parts = |path: &Path| -> Vec<String> { path.to_string_lossy().split(['/', '\\']).filter(|p| !p.is_empty()).map(str::to_string).collect() };
    let (a, b) = (parts(left), parts(right));
    let last = |parts: &[String], count: usize| parts[parts.len().saturating_sub(count)..].join("/");
    let mut count = 1;
    while count < a.len().max(b.len()) && last(&a, count) == last(&b, count) {
        count += 1;
    }
    (last(&a, count), last(&b, count))
}

/// A file in a folder being compared; of a link, where it leads, as git keeps one.
pub fn read_or_link(folder: &Path, path: &str) -> Option<Vec<u8>> {
    let file = join_repo_path(folder, path);
    match std::fs::read_link(&file) {
        Ok(target) => Some(target.to_string_lossy().into_owned().into_bytes()),
        Err(_) => std::fs::read(&file).ok(),
    }
}

// MARK: What git leaves out

#[derive(Clone)]
struct Place {
    /// `None` outside any repository, where nothing is left out.
    list: Option<std::sync::Arc<IgnoreList>>,
    ignored: bool,
}

impl Place {
    /// `None` when git has nothing to say here.
    fn ignores(&self, path: &str, is_folder: bool) -> Option<bool> {
        let list = self.list.as_ref()?;
        Some(self.ignored || if is_folder { list.folders.contains(path) } else { list.files.contains(path) })
    }
}

#[derive(Default)]
struct IgnoreList {
    files: HashSet<String>,
    folders: HashSet<String>,
}

impl IgnoreList {
    /// Asks git in `folder`, which is at `path` from the folder compared; `None` when it is in no repository.
    fn of(folder: &Path, path: &str) -> Option<std::sync::Arc<IgnoreList>> {
        let data = git::run(folder, ["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"]).ok()?;
        let before = if path.is_empty() { String::new() } else { format!("{path}/") };
        let mut list = IgnoreList::default();
        for entry in data.split(|&b| b == 0).filter(|e| !e.is_empty()) {
            let name = String::from_utf8_lossy(entry);
            if name == "./" {
                // The folder itself is one git leaves out: it was picked all the same, so everything in it counts.
                return None;
            }
            match name.strip_suffix('/') {
                Some(folder) => list.folders.insert(format!("{before}{folder}")),
                None => list.files.insert(format!("{before}{name}")),
            };
        }
        Some(std::sync::Arc::new(list))
    }
}

// MARK: Reading

enum Entry {
    /// With its size.
    File(u64),
    Folder,
    /// With where it leads; not followed.
    Link(Option<PathBuf>),
}

struct Pair {
    path: String,
    sizes: (u64, u64),
}

#[derive(Clone, Copy)]
enum Verdict {
    Same,
    Different,
    Unreadable,
}

/// What is in a folder: files, folders and links; nothing else, as reading a pipe would wait for ever. `None` when it
/// can't be read.
fn entries(folder: &Path) -> Option<HashMap<String, Entry>> {
    let mut out = HashMap::new();
    for item in std::fs::read_dir(folder).ok()?.flatten() {
        let Ok(kind) = item.file_type() else { continue };
        let entry = if kind.is_symlink() {
            Entry::Link(std::fs::read_link(item.path()).ok())
        } else if kind.is_dir() {
            Entry::Folder
        } else if kind.is_file() {
            let Ok(info) = item.metadata() else { continue };
            Entry::File(info.len())
        } else {
            continue;
        };
        out.insert(item.file_name().to_string_lossy().into_owned(), entry);
    }
    Some(out)
}

/// Reads the pairs, a few at a time; `None` when it was stopped.
fn read(pairs: &[Pair], left: &Path, right: &Path, ignore_whitespace: bool, progress: &Progress, moved: impl Fn() + Sync) -> Option<Vec<Verdict>> {
    const STEP: usize = 64;
    progress.total.store(pairs.len(), Ordering::Relaxed);
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 4)).min(pairs.len().div_ceil(STEP));
    let mut verdicts = vec![Verdict::Unreadable; pairs.len()];
    let found: Vec<(usize, Vec<Verdict>)> = std::thread::scope(|s| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let start = next.fetch_add(STEP, Ordering::Relaxed);
                if start >= pairs.len() || progress.is_stopped() {
                    return out;
                }
                let some = &pairs[start..(start + STEP).min(pairs.len())];
                out.push((start, some.iter().map(|pair| compare_files(pair, left, right, ignore_whitespace)).collect()));
                progress.done.fetch_add(some.len(), Ordering::Relaxed);
                moved();
            }
        };
        let threads: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    });
    for (start, some) in found {
        verdicts[start..start + some.len()].copy_from_slice(&some);
    }
    (!progress.is_stopped()).then_some(verdicts)
}

fn compare_files(pair: &Pair, left: &Path, right: &Path, ignore_whitespace: bool) -> Verdict {
    let (a, b) = (join_repo_path(left, &pair.path), join_repo_path(right, &pair.path));
    if pair.sizes.0 == pair.sizes.1 {
        match same_bytes(&a, &b) {
            None => return Verdict::Unreadable,
            Some(true) => return Verdict::Same,
            Some(false) => {}
        }
    }
    if !ignore_whitespace || pair.sizes.0.max(pair.sizes.1) > MAX_TEXT_BYTES as u64 {
        return Verdict::Different;
    }
    let (Ok(old), Ok(new)) = (std::fs::read(&a), std::fs::read(&b)) else { return Verdict::Unreadable };
    if !text_codec::looks_binary(&old) && !text_codec::looks_binary(&new) && same_but_for_whitespace(&old, &new) {
        Verdict::Same
    } else {
        Verdict::Different
    }
}

fn same_bytes(a: &Path, b: &Path) -> Option<bool> {
    const SIZE: usize = 128 * 1024;
    let (mut a, mut b) = (File::open(a).ok()?, File::open(b).ok()?);
    let (mut x, mut y) = (Vec::new(), Vec::new());
    loop {
        x.clear();
        y.clear();
        (&mut a).take(SIZE as u64).read_to_end(&mut x).ok()?;
        (&mut b).take(SIZE as u64).read_to_end(&mut y).ok()?;
        if x != y {
            return Some(false);
        }
        if x.len() < SIZE {
            return Some(true);
        }
    }
}

/// As `git diff -w` has it: the same lines once their white space is taken out.
fn same_but_for_whitespace(a: &[u8], b: &[u8]) -> bool {
    let stripped = |data: &[u8]| {
        let mut out: Vec<u8> = data.iter().copied().filter(|b| !matches!(b, b' ' | b'\t' | 11..=13)).collect();
        if out.last() == Some(&b'\n') {
            out.pop();
        }
        out
    };
    stripped(a) == stripped(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{self, DiffRequest, Source};

    struct Two {
        dir: tempfile::TempDir,
    }

    impl Two {
        fn new() -> Two {
            let two = Two { dir: tempfile::tempdir().unwrap() };
            std::fs::create_dir_all(two.left()).unwrap();
            std::fs::create_dir_all(two.right()).unwrap();
            two
        }

        fn left(&self) -> PathBuf {
            self.dir.path().join("left")
        }

        fn right(&self) -> PathBuf {
            self.dir.path().join("right")
        }

        fn compare(&self, options: Options) -> Outcome {
            compare(&self.left(), &self.right(), options, &Progress::default(), || {}).expect("not stopped")
        }

        fn load(&self, path: &str, kind: ChangeKind) -> diff::DiffDocument {
            diff::load(&DiffRequest {
                root: self.right(),
                path: path.into(),
                old_path: None,
                kind: Some(kind),
                source: Source::Folders { left: self.left() },
                ignore_whitespace: false,
                index_version: None,
            })
        }
    }

    fn write(root: PathBuf, files: &[(&str, &str)]) {
        for (path, text) in files {
            let file = join_repo_path(&root, path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
    }

    fn told(outcome: &Outcome) -> Vec<String> {
        outcome.changes.iter().map(|c| format!("{} {}", c.kind.letter(), c.path)).collect()
    }

    #[test]
    fn what_differs_and_what_only_one_side_has() {
        let two = Two::new();
        write(two.left(), &[
            ("same.txt", "a\n"), ("src/size.txt", "one\n"), ("src/bytes.txt", "abc\n"), ("old/deep/gone.txt", "x\n"), ("empty.txt", ""),
            (".DS_Store", "l"), (".git/HEAD", "x"),
        ]);
        write(two.right(), &[
            ("same.txt", "a\n"), ("src/size.txt", "three\n"), ("src/bytes.txt", "abd\n"), ("new.txt", "x\n"), ("empty.txt", ""), (".DS_Store", "right"),
        ]);
        let outcome = two.compare(Options::default());
        assert_eq!(told(&outcome), ["A new.txt", "D old/deep/gone.txt", "M src/bytes.txt", "M src/size.txt"]);
        assert_eq!((outcome.same, outcome.ignored, outcome.unreadable.len()), (2, 0, 0));
    }

    #[test]
    fn a_file_and_a_folder_of_one_name_are_two_things() {
        let two = Two::new();
        write(two.left(), &[("thing", "a file\n")]);
        write(two.right(), &[("thing/inside.txt", "x\n")]);
        assert_eq!(told(&two.compare(Options::default())), ["D thing", "A thing/inside.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_are_compared_by_where_they_lead_and_not_followed() {
        let two = Two::new();
        for (side, target) in [(two.left(), "a.txt"), (two.right(), "b.txt")] {
            write(side.clone(), &[("a.txt", "a\n")]);
            std::os::unix::fs::symlink(".", side.join("round")).unwrap();
            std::os::unix::fs::symlink(target, side.join("lead")).unwrap();
        }
        let outcome = two.compare(Options::default());
        assert_eq!(told(&outcome), ["M lead"]);
        assert_eq!(outcome.same, 2, "a.txt, and the link that leads round to its own folder");
        let doc = two.load("lead", ChangeKind::Modified);
        assert_eq!((doc.left.lines(), doc.right.lines()), (&["a.txt".to_string()][..], &["b.txt".to_string()][..]));
    }

    #[test]
    fn anything_large_is_read_to_its_end() {
        let two = Two::new();
        let long = "0123456789abcdef".repeat(40_000);
        write(two.left(), &[("same.bin", &long), ("end.bin", &format!("{long}a"))]);
        write(two.right(), &[("same.bin", &long), ("end.bin", &format!("{long}b"))]);
        let outcome = two.compare(Options::default());
        assert_eq!(told(&outcome), ["M end.bin"]);
        assert_eq!(outcome.same, 1);
    }

    #[test]
    fn white_space_alone_can_be_left_out() {
        let two = Two::new();
        write(two.left(), &[("ends.txt", "a\r\nb\r\n"), ("indent.txt", "if x\n    y\n"), ("words.txt", "a b\n"), ("lines.txt", "a\nb\n"), ("last.txt", "a")]);
        write(two.right(), &[("ends.txt", "a\nb\n"), ("indent.txt", "if x\n\ty\n"), ("words.txt", "a c\n"), ("lines.txt", "a\n\nb\n"), ("last.txt", "a\n")]);
        assert_eq!(two.compare(Options::default()).changes.len(), 5);
        let some = two.compare(Options { ignore_whitespace: true, ..Options::default() });
        assert_eq!(told(&some), ["M lines.txt", "M words.txt"], "an empty line is a line, as for git");
        assert_eq!(some.same, 3);
    }

    #[test]
    fn what_git_leaves_out_is_left_out_unless_the_other_side_keeps_it() {
        let two = Two::new();
        for side in [two.left(), two.right()] {
            git::run(&side, ["init", "-q"]).unwrap();
        }
        write(two.left(), &[(".gitignore", "build/\n*.log\n"), ("build/out.o", "1"), ("run.log", "1"), ("kept.log", "1"), ("src/a.txt", "1\n")]);
        write(two.right(), &[(".gitignore", "build/\n"), ("build/out.o", "2"), ("kept.log", "2"), ("src/a.txt", "1\n")]);
        let outcome = two.compare(Options::default());
        assert_eq!(told(&outcome), ["M .gitignore", "M kept.log"], "git keeps kept.log on the right");
        assert_eq!(outcome.ignored, 2, "build and run.log");
        let all = two.compare(Options { include_ignored: true, ..Options::default() });
        assert_eq!(told(&all), ["M .gitignore", "M build/out.o", "M kept.log", "D run.log"]);
        assert_eq!(all.ignored, 0);
    }

    #[test]
    fn what_git_leaves_out_is_left_out_beside_a_plain_copy_and_in_repositories_inside() {
        // On the left a folder of repositories, in no repository itself; on the right a copy without git.
        let two = Two::new();
        write(two.left(), &[("shop/.gitignore", "node_modules/\n"), ("shop/node_modules/x/i.js", "1"), ("shop/a.txt", "1\n")]);
        git::run(&two.left().join("shop"), ["init", "-q"]).unwrap();
        write(two.right(), &[("shop/.gitignore", "node_modules/\n"), ("shop/node_modules/x/i.js", "2"), ("shop/a.txt", "2\n")]);
        let outcome = two.compare(Options::default());
        assert_eq!(told(&outcome), ["M shop/a.txt"]);
        assert_eq!(outcome.ignored, 1);
    }

    #[test]
    fn a_folder_git_leaves_out_is_compared_when_it_is_the_one_picked() {
        let two = Two::new();
        git::run(two.dir.path(), ["init", "-q"]).unwrap();
        write(two.dir.path().to_path_buf(), &[(".gitignore", "left/\nright/\n")]);
        write(two.left(), &[("a.txt", "1\n")]);
        write(two.right(), &[("a.txt", "2\n")]);
        assert_eq!(told(&two.compare(Options::default())), ["M a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn what_cannot_be_read_is_said_so() {
        use std::os::unix::fs::PermissionsExt;
        let two = Two::new();
        write(two.left(), &[("shut.txt", "1\n"), ("closed/a.txt", "1\n"), ("a.txt", "1\n")]);
        write(two.right(), &[("shut.txt", "2\n"), ("closed/a.txt", "1\n"), ("a.txt", "1\n")]);
        let (shut, closed) = (two.left().join("shut.txt"), two.right().join("closed"));
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        // The system's administrator reads everything.
        let reads_all = std::fs::read(&shut).is_ok();
        let outcome = two.compare(Options::default());
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !reads_all {
            assert_eq!(outcome.unreadable, ["closed", "shut.txt"]);
            assert_eq!(told(&outcome), Vec::<String>::new(), "not taken for a folder only the left has");
            assert_eq!(outcome.same, 1);
        }
    }

    #[test]
    fn no_more_are_listed_than_the_limit_and_it_can_be_stopped() {
        let two = Two::new();
        for i in 0..20 {
            write(two.left(), &[(&format!("f{i}.txt"), "x")]);
        }
        let outcome = two.compare(Options { limit: 5, ..Options::default() });
        assert_eq!((outcome.changes.len(), outcome.is_cut), (5, true));
        let progress = Progress::default();
        progress.stopped.store(true, Ordering::Relaxed);
        assert_eq!(compare(&two.left(), &two.right(), Options::default(), &progress, || {}), None);
    }

    #[test]
    fn a_file_of_the_list_shows_both_sides_read_only() {
        let two = Two::new();
        write(two.left(), &[("a.txt", "one\ntwo\n"), ("gone.txt", "x\n")]);
        write(two.right(), &[("a.txt", "one\nthree\n")]);
        let both = two.load("a.txt", ChangeKind::Modified);
        assert_eq!(both.hunks().len(), 1);
        assert!(both.editing.is_none());
        assert_eq!((both.left_title.as_str(), both.right_title.as_str()), ("left", "right"));
        let one = two.load("gone.txt", ChangeKind::Deleted);
        assert_eq!((one.deletions(), one.left_title.as_str()), (1, "left"));
        assert_ne!(one.right_title, "right");
    }

    #[test]
    fn the_two_are_told_apart_by_their_names() {
        let names = |a: &str, b: &str| names(Path::new(a), Path::new(b));
        let two = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(names("/w/shop-old", "/w/shop"), two("shop-old", "shop"));
        assert_eq!(names("/w/old/shop", "/w/new/shop"), two("old/shop", "new/shop"));
        assert_eq!(names("/shop", "/w/shop"), two("shop", "w/shop"));
        assert_eq!(names(r"D:\old\shop", r"D:\new\shop"), two("old/shop", "new/shop"));
        assert_eq!(names("/w/shop", "/w/shop"), two("w/shop", "w/shop"));
    }
}
