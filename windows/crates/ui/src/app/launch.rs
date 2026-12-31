//! What a launch asks for (#27): the usual window, or a folder's repositories or a file in a window of its own.

use super::file_window::{SingleFile, MOST_AT_ONCE};
use super::terminal_request::{self, TerminalRequest};
use crate::core::{compared_files, git, ssh};
use std::path::{Component, Path, PathBuf};

/// What a launch opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    /// The usual window; with a folder that holds no repository, which it says so of, or what another window has it show
    /// (`IN_MAIN`).
    Main(Vec<PathBuf>),
    /// A folder's repositories in a window of their own.
    Single(SingleRepository),
    /// A file in a window of its own.
    File(SingleFile),
    /// Two texts to compare, in a window of their own (#135); the files named to read them from, if any were (#174).
    Texts(Vec<PathBuf>),
    /// Two folders to compare, in a window of their own (#146); the ones named, if any were.
    Folders(Vec<PathBuf>),
    /// The turns of Codex's that changed a file (#206), in a window of their own: a project's folder, and the file in it.
    CodexTurns(PathBuf, String),
    /// The usual window, with a tab in its terminal (#226).
    Terminal(TerminalRequest),
}

/// Has the main window show what follows, as one window of DiffCode asks for: folders join its project list, and a file
/// opens in the repository it is in.
pub const IN_MAIN: &str = "--in-main";

/// What a launch with these arguments, in that working directory, opens (see `requested_path`). Looks for the
/// folder's repositories before there is a window: the one it is in, or those in it, `depth` levels down; the ones
/// inside those come once the window is up, as looking for them takes git a while. A file opens in a window of its own,
/// in a repository or not. Two of them are compared (#198): two folders, or two files, of which one or both may be on a
/// server (#197).
pub fn decide(args: &[String], cwd: Option<&Path>, home: Option<&Path>, inside: &[PathBuf], depth: usize) -> Launch {
    if let [first, parts @ ..] = args {
        if first == terminal_request::ARGUMENT {
            return TerminalRequest::from_parts(parts).map_or(Launch::Main(Vec::new()), Launch::Terminal);
        }
    }
    // The two that may be named after either argument.
    let named = |argument: &str| -> Option<Vec<PathBuf>> {
        let at = args.iter().position(|a| a == argument)?;
        Some(args[at + 1..].iter().filter(|a| !a.starts_with('-')).map(|a| side(a, cwd)).take(2).collect())
    };
    if let Some(files) = named(super::text_comparison::ARGUMENT) {
        return Launch::Texts(files);
    }
    if let Some(folders) = named(super::folder_comparison::ARGUMENT) {
        return Launch::Folders(folders);
    }
    if let Some(at) = args.iter().position(|a| a == super::codex_turns::ARGUMENT) {
        if let [root, path, ..] = &args[at + 1..] {
            return Launch::CodexTurns(from_here(root, cwd), path.clone());
        }
    }
    if let Some(at) = args.iter().position(|a| a == IN_MAIN) {
        return Launch::Main(args[at + 1..].iter().map(PathBuf::from).filter(|p| p.exists()).collect());
    }
    if let [left, right] = args.iter().filter(|a| !a.starts_with('-')).collect::<Vec<_>>()[..] {
        let named = [side(left, cwd), side(right, cwd)];
        let pair = compared_files::complete(named.clone()).unwrap_or(named).to_vec();
        return if pair.iter().all(|p| p.is_dir()) { Launch::Folders(pair) } else { Launch::Texts(pair) };
    }
    let Some(path) = requested_path(args, cwd, home, inside) else { return Launch::Main(Vec::new()) };
    if !path.is_dir() {
        return Launch::File(SingleFile::new(path));
    }
    match SingleRepository::find(path.clone(), depth) {
        Some(single) => Launch::Single(single),
        None => Launch::Main(vec![path]),
    }
}

/// Three or more files or folders named, as a file manager names all that were picked: each opens as it does alone, and
/// as another DiffCode, but for the first. What is not there is left out.
#[derive(Debug, PartialEq)]
pub struct Shares {
    /// The arguments this DiffCode goes by.
    pub own: Vec<String>,
    /// What the others are started for.
    pub others: Vec<String>,
    /// More were named than windows open at once.
    pub cut: bool,
}

impl Shares {
    pub fn of(args: &[String], cwd: Option<&Path>) -> Shares {
        let whole = || Shares { own: args.to_vec(), others: Vec::new(), cut: false };
        let own = [IN_MAIN, super::text_comparison::ARGUMENT, super::folder_comparison::ARGUMENT, super::codex_turns::ARGUMENT, terminal_request::ARGUMENT];
        let is_asked_for = |a: &String| own.contains(&a.as_str());
        let (flags, mut named): (Vec<String>, Vec<String>) = args.iter().cloned().partition(|a| a.starts_with('-'));
        if named.len() < 3 || flags.iter().any(is_asked_for) {
            return whole();
        }
        named.retain(|a| from_here(a, cwd).exists());
        if named.is_empty() {
            return whole();
        }
        let cut = named.len() > MOST_AT_ONCE;
        named.truncate(MOST_AT_ONCE);
        let others = named.split_off(1);
        Shares { own: flags.into_iter().chain(named).collect(), others, cut }
    }

    /// Starts the others, each in the folder this one was started in.
    pub fn hand_out(&self) {
        let Ok(exe) = std::env::current_exe() else { return };
        for path in &self.others {
            let _ = std::process::Command::new(&exe).arg(path).spawn();
        }
    }
}

/// A window of one folder's repositories, opened from a terminal, the file manager or Open Folder in New Window. It
/// lists them alone, and leaves the project list, the main window's place and update checks to the main window.
#[derive(Clone, Debug, PartialEq)]
pub struct SingleRepository {
    /// The folder asked for.
    pub folder: PathBuf,
    /// The repositories adding the folder would list: the one it is in, or those inside it.
    pub roots: Vec<PathBuf>,
    /// The folder is in the first of them (or is it), rather than holding them.
    pub in_repository: bool,
}

impl SingleRepository {
    /// The folder's repositories: the one it is in, or those in it, `depth` levels down; `None` when there are none.
    pub fn find(folder: PathBuf, depth: usize) -> Option<SingleRepository> {
        // A folder inside a repository that holds repositories of its own stands for those (#111).
        let (roots, in_repository) = match git::chosen_repository(&folder, depth) {
            Some(root) => (vec![root], true),
            None => (git::repositories_held(&folder, depth), false),
        };
        (!roots.is_empty()).then_some(SingleRepository { folder, roots, in_repository })
    }

    /// The repositories the window lists: no more than a folder adds to the project list (#113), and whether some
    /// were left out (the search goes one past, to tell).
    pub fn listed(&self) -> (Vec<PathBuf>, bool) {
        let most = git::DISCOVERY_LIMIT;
        (self.roots.iter().take(most).cloned().collect(), self.roots.len() > most)
    }

    /// What tells this window from another folder's: the repository the folder is in (as git names it, whichever of
    /// its folders the launch was in, and whatever link led there), or the folder itself.
    pub fn identity(&self) -> &Path {
        match self.roots.first() {
            Some(root) if self.in_repository => root,
            _ => &self.folder,
        }
    }

    /// The identity as a number, the same in every process that asks (a lock's and a window's name).
    pub fn key(&self) -> u64 {
        key_of(self.identity())
    }
}

/// A path as a number, the same in every process that asks.
pub fn key_of(path: &Path) -> u64 {
    // FNV-1a.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in norm(path).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// A window's title: the file shown and its project, then, in a window of a folder holding several repositories, that
/// folder, so that the taskbar tells it from the window of one of them; a folder window with nothing selected names
/// what it opened.
pub fn window_title(file: Option<&str>, project: Option<&str>, single: Option<&SingleRepository>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(project) = project {
        parts.extend(file.map(str::to_string));
        parts.push(project.to_string());
    }
    if let Some(single) = single {
        if !single.in_repository || parts.is_empty() {
            parts.extend(single.identity().file_name().map(|name| name.to_string_lossy().into_owned()));
        }
    }
    parts.push("DiffCode".to_string());
    parts.join(" — ")
}

/// The folder a launch asks to open in a window of its own, or the file it asks to open: the first argument that is
/// not a flag, or else the working directory. Not a working directory a plain launch starts in: the home folder (where
/// the Run box and a new terminal start), a drive's root, or anywhere in `inside` (DiffCode's own folder; on Windows
/// also the system's and the desktop). A restart (`--relaunch`) comes back from its arguments alone.
pub fn requested_path(args: &[String], cwd: Option<&Path>, home: Option<&Path>, inside: &[PathBuf]) -> Option<PathBuf> {
    if let Some(arg) = args.iter().find(|a| !a.starts_with('-')) {
        return Some(from_here(arg, cwd)).filter(|path| path.exists());
    }
    if args.iter().any(|a| a == "--relaunch") {
        return None;
    }
    let cwd = cwd?;
    if cwd.parent().is_none() || home.is_some_and(|h| norm(cwd) == norm(h)) || inside.iter().any(|p| is_within(cwd, p)) {
        return None;
    }
    Some(cwd.to_path_buf())
}

/// What an argument names, from where the terminal is.
fn from_here(argument: &str, cwd: Option<&Path>) -> PathBuf {
    clean(&cwd.map_or_else(|| PathBuf::from(argument), |cwd| cwd.join(argument)))
}

/// A side of a comparison: a path from where the terminal is, or a server's file, as scp takes it.
fn side(argument: &str, cwd: Option<&Path>) -> PathBuf {
    let here = from_here(argument, cwd);
    if here.exists() {
        return here;
    }
    compared_files::parse(argument).filter(|p| ssh::is_remote(p)).unwrap_or(here)
}

/// The path without its `.` parts, and with each `..` taking the part before it away.
pub(crate) fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// A path as compared here: forward slashes, no slash at the end, and on Windows in any case.
fn norm(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/');
    if cfg!(windows) { text.to_lowercase() } else { text.to_string() }
}

/// Whether `path` is `folder` or inside it.
pub(super) fn is_within(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (norm(path), norm(folder));
    !folder.is_empty() && (path == folder || path.starts_with(&format!("{folder}/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window of a folder holding more repositories than a folder adds lists that many, and says some were left out
    /// (#113).
    #[test]
    fn a_folders_window_lists_no_more_than_a_folder_adds() {
        let most = git::DISCOVERY_LIMIT;
        let base = PathBuf::from("/work");
        let many = SingleRepository { folder: base.clone(), roots: (0..=most).map(|i| base.join(format!("svc-{i}"))).collect(), in_repository: false };
        let (listed, cut) = many.listed();
        assert_eq!((listed.len(), cut), (most, true));
        assert_eq!(listed[0], base.join("svc-0"));
        let few = SingleRepository { folder: base.clone(), roots: vec![base.join("app"), base.join("site")], in_repository: false };
        assert_eq!(few.listed(), (vec![base.join("app"), base.join("site")], false));
    }

    /// The main window and a repository's window are titled by what is shown; a window of a folder holding several
    /// repositories adds the folder, and one with nothing selected names what it opened, by its last component alone.
    #[test]
    fn titles_tell_folder_windows_apart() {
        let base = PathBuf::from("/home/me/work");
        let holding = SingleRepository { folder: base.clone(), roots: vec![base.join("app"), base.join("site")], in_repository: false };
        let inside = SingleRepository { folder: base.join("app/src"), roots: vec![base.join("app")], in_repository: true };
        assert_eq!(window_title(Some("README.md"), Some("app"), None), "README.md — app — DiffCode");
        assert_eq!(window_title(None, None, None), "DiffCode");
        assert_eq!(window_title(Some("README.md"), Some("app"), Some(&inside)), "README.md — app — DiffCode");
        assert_eq!(window_title(Some("README.md"), Some("app"), Some(&holding)), "README.md — app — work — DiffCode");
        assert_eq!(window_title(None, Some("site"), Some(&holding)), "site — work — DiffCode");
        assert_eq!(window_title(None, None, Some(&holding)), "work — DiffCode");
        // The repository, not the folder in it the launch was in.
        assert_eq!(window_title(None, None, Some(&inside)), "app — DiffCode");
        // A file is shown only with its project.
        assert_eq!(window_title(Some("README.md"), None, Some(&holding)), "work — DiffCode");
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Asked to compare two texts (#135), it does, whatever folder it is started in.
    #[test]
    fn a_launch_can_ask_for_two_texts_to_compare() {
        let dir = tempfile::tempdir().unwrap();
        let ask = |a: &[&str]| decide(&args(a), Some(dir.path()), None, &[], 3);
        assert_eq!(ask(&[super::super::text_comparison::ARGUMENT]), Launch::Texts(vec![]));
        assert_eq!(ask(&[dir.path().to_str().unwrap(), "--compare-text"]), Launch::Texts(vec![]));
        assert!(!matches!(ask(&[]), Launch::Texts(_)));
        // Two files (#174), named from where the terminal is.
        let (old, new) = (dir.path().join("old.yml"), dir.path().join("new.yml"));
        assert_eq!(ask(&["--compare-text", old.to_str().unwrap(), "new.yml", "more"]), Launch::Texts(vec![old, new.clone()]));
        // One on a server (#197), as another DiffCode names it.
        assert_eq!(ask(&["--compare-text", "ssh://me@web1/etc/app.yml", "new.yml"]), Launch::Texts(vec!["ssh://me@web1/etc/app.yml".into(), new]));
    }

    /// `DiffCode a b` (#198).
    #[test]
    fn two_files_or_folders_named_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["dev", "prod"] {
            std::fs::create_dir(at(name)).unwrap();
        }
        for name in ["old.yml", "new.yml"] {
            std::fs::write(at(name), name).unwrap();
        }
        let ask = |a: &[&str]| decide(&args(a), Some(dir.path()), None, &[], 3);
        assert_eq!(ask(&["old.yml", "dev/../new.yml"]), Launch::Texts(vec![at("old.yml"), at("new.yml")]));
        assert_eq!(ask(&[at("dev").to_str().unwrap(), "prod"]), Launch::Folders(vec![at("dev"), at("prod")]));
        let there = |path: &str| PathBuf::from(format!("ssh://{path}"));
        assert_eq!(ask(&["old.yml", "me@web1:/etc/app.yml"]), Launch::Texts(vec![at("old.yml"), there("me@web1/etc/app.yml")]));
        assert_eq!(ask(&["web1:/etc/app.yml", "web2:"]), Launch::Texts(vec![there("web1/etc/app.yml"), there("web2/etc/app.yml")]));
        // What is not there, or not two of a kind, the window says.
        assert_eq!(ask(&["old.yml", "gone.yml"]), Launch::Texts(vec![at("old.yml"), at("gone.yml")]));
        assert_eq!(ask(&["dev", "old.yml"]), Launch::Texts(vec![at("dev"), at("old.yml")]));
        // One has a window of its own.
        assert_eq!(ask(&["old.yml"]), Launch::File(SingleFile::new(at("old.yml"))));
        assert_eq!(ask(&["dev/../old.yml"]), Launch::File(SingleFile::new(at("old.yml"))));
        assert_eq!(ask(&["gone.yml"]), Launch::Main(vec![]));
    }

    /// Three or more named at once, as a file manager names all that were picked: each opens as it does alone, the first
    /// here and the others in a DiffCode of their own; no more than ten.
    #[test]
    fn of_several_named_each_opens_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        let files: Vec<String> = (1..=12).map(|n| format!("n{n:02}.txt")).collect();
        for name in &files {
            std::fs::write(dir.path().join(name), name).unwrap();
        }
        let share = |a: &[&str]| Shares::of(&args(a), Some(dir.path()));
        let of = |own: &[&str], others: &[&str], cut: bool| Shares { own: args(own), others: args(others), cut };
        assert_eq!(share(&["n01.txt", "docs", "n02.txt"]), of(&["n01.txt"], &["docs", "n02.txt"], false));
        assert_eq!(share(&["gone.txt", "n01.txt", "n02.txt", "--flag"]), of(&["--flag", "n01.txt"], &["n02.txt"], false), "what is gone is left out");
        let all: Vec<&str> = files.iter().map(String::as_str).collect();
        assert_eq!(share(&all), of(&all[..1], &all[1..10], true));
        // One, two to compare, none that is there, and what one DiffCode asks of another stay as they are.
        let in_main = [IN_MAIN, "n01.txt", "n02.txt", "docs"];
        let compared = ["--compare-text", "n01.txt", "n02.txt", "n03.txt"];
        for asked in [&["n01.txt"][..], &["n01.txt", "n02.txt"], &["a", "b", "c"], &in_main, &compared, &[]] {
            assert_eq!(share(asked), of(asked, &[], false));
        }
    }

    /// What one window has the main window do: folders to add, a file to show in its repository.
    #[test]
    fn a_launch_can_ask_the_main_window_to_show_something() {
        let dir = tempfile::tempdir().unwrap();
        let (file, folder) = (dir.path().join("plan.md"), dir.path().join("shop"));
        std::fs::write(&file, "# Plan").unwrap();
        std::fs::create_dir(&folder).unwrap();
        let ask = |paths: &[&Path]| {
            let asked: Vec<&str> = std::iter::once(IN_MAIN).chain(paths.iter().map(|p| p.to_str().unwrap())).collect();
            decide(&args(&asked), Some(dir.path()), None, &[], 3)
        };
        assert_eq!(ask(&[&file]), Launch::Main(vec![file.clone()]));
        assert_eq!(ask(&[&folder, &file, &dir.path().join("gone")]), Launch::Main(vec![folder.clone(), file.clone()]));
        assert_eq!(ask(&[]), Launch::Main(vec![]));
    }

    #[test]
    fn a_launch_can_ask_for_two_folders_to_compare() {
        let dir = tempfile::tempdir().unwrap();
        let named = |a: &[&str]| match decide(&args(a), Some(dir.path()), None, &[], 3) {
            Launch::Folders(named) => named,
            _ => panic!("not asked for"),
        };
        let argument = super::super::folder_comparison::ARGUMENT;
        assert!(named(&[argument]).is_empty(), "both are picked in the window");
        // Named from where the terminal is.
        assert_eq!(named(&[argument, "old", "new"]), [dir.path().join("old"), dir.path().join("new")]);
    }

    /// A folder named on the command line, or the folder a terminal is in; not where a plain launch starts.
    #[test]
    fn a_launch_asks_for_the_folder_it_names_or_is_in() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let repo = home.join("work").join("app");
        let own = dir.path().join("Programs").join("DiffCode");
        let desktop = home.join("Desktop");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::create_dir_all(own.join("bin")).unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        std::fs::write(repo.join("README.md"), "hi").unwrap();
        let inside = [own.clone(), desktop.clone()];
        let ask = |a: &[&str], cwd: &Path| requested_path(&args(a), Some(cwd), Some(&home), &inside);
        // Named: as given, relative to the working directory, a file too.
        assert_eq!(ask(&[repo.to_str().unwrap()], &home), Some(repo.clone()));
        assert_eq!(ask(&["app"], &home.join("work")), Some(home.join("work").join("app")));
        assert_eq!(ask(&["."], &repo), Some(repo.clone()));
        assert_eq!(ask(&[".."], &repo.join("src")), Some(repo.clone()));
        assert_eq!(ask(&["README.md"], &repo), Some(repo.join("README.md")));
        assert_eq!(ask(&["--relaunch", repo.to_str().unwrap()], &own), Some(repo.clone()));
        assert_eq!(ask(&["missing"], &home), None);
        // The folder a terminal or the file manager's address bar is in.
        assert_eq!(ask(&[], &repo.join("src")), Some(repo.join("src")));
        // Where a plain launch starts: the usual window.
        assert_eq!(ask(&[], &home), None);
        assert_eq!(ask(&[], &own), None);
        assert_eq!(ask(&[], &own.join("bin")), None);
        assert_eq!(ask(&[], &desktop), None);
        assert_eq!(ask(&[], Path::new("/")), None);
        assert_eq!(ask(&["--relaunch"], &repo), None);
        assert_eq!(requested_path(&[], None, Some(&home), &inside), None);
    }

    /// A window is known by the repository its folder is in, wherever in it the launch was; a plain folder by itself.
    #[test]
    fn a_window_is_known_by_its_repository() {
        let root = PathBuf::from("/work/app");
        let at_root = SingleRepository { folder: root.clone(), roots: vec![root.clone(), root.join("vendor/lib")], in_repository: true };
        let in_src = SingleRepository { folder: root.join("src"), roots: vec![root.clone()], in_repository: true };
        assert_eq!(at_root.identity(), root.as_path());
        assert_eq!(in_src.identity(), root.as_path());
        assert_eq!(at_root.key(), in_src.key());
        let plain = SingleRepository { folder: PathBuf::from("/work"), roots: vec![root.clone(), PathBuf::from("/work/site")], in_repository: false };
        assert_eq!(plain.identity(), Path::new("/work"));
        assert_ne!(plain.key(), at_root.key());
    }

    /// A folder in a repository opens that repository; one holding repositories opens them; one with none, the
    /// usual window, which says so.
    #[test]
    fn a_launch_opens_the_repositories_the_folder_stands_for() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let work = home.join("work");
        let app = work.join("app");
        let site = work.join("site");
        let empty = home.join("empty");
        for repo in [&app, &site] {
            std::fs::create_dir_all(repo.join("src")).unwrap();
            let status = std::process::Command::new(git::executable()).arg("init").arg("-q").current_dir(repo).status().unwrap();
            assert!(status.success());
        }
        std::fs::create_dir_all(&empty).unwrap();
        let open = |cwd: &Path| decide(&[], Some(cwd), Some(&home), &[], 3);
        let Launch::Single(single) = open(&app.join("src")) else { panic!("not a window of its own") };
        assert_eq!(single.roots.len(), 1);
        assert!(same(&single.roots[0], &app), "{:?}", single.roots);
        assert!(same(single.identity(), &app));
        let Launch::Single(at_root) = open(&app) else { panic!("not a window of its own") };
        assert_eq!(at_root.key(), single.key());
        let Launch::Single(both) = open(&work) else { panic!("not a window of its own") };
        assert_eq!(both.roots, vec![app.clone(), site.clone()]);
        assert_eq!(both.identity(), work.as_path());
        assert_eq!(open(&empty), Launch::Main(vec![empty.clone()]));
        assert_eq!(open(&home.clone()), Launch::Main(vec![]));
        // A file, in a repository or not, opens on its own: neither the repository it is in nor those beside it.
        let notes = work.join("notes.md");
        std::fs::write(&notes, "# Notes\n").unwrap();
        std::fs::write(app.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        let named = |file: &Path| match decide(&args(&[file.to_str().unwrap()]), Some(&home), Some(&home), &[], 3) {
            Launch::File(file) => file,
            other => panic!("{other:?}"),
        };
        assert_eq!((named(&notes).path, named(&notes).repository), (notes.clone(), None));
        let source = app.join("src").join("main.rs");
        assert_eq!((named(&source).path, named(&source).repository), (source.clone(), Some(app.clone())));
        // A folder inside a repository that holds repositories of its own opens them, as a plain folder does (#111).
        let outer = home.join("outer");
        let inner = outer.join("tools");
        for repo in [&outer, &inner.join("one"), &inner.join("two")] {
            std::fs::create_dir_all(repo).unwrap();
            let status = std::process::Command::new(git::executable()).arg("init").arg("-q").current_dir(repo).status().unwrap();
            assert!(status.success());
        }
        let Launch::Single(tools) = open(&inner) else { panic!("not a window of its own") };
        assert!(!tools.in_repository);
        assert_eq!(tools.roots, vec![inner.join("one"), inner.join("two")]);
        let Launch::Single(plain) = open(&outer) else { panic!("not a window of its own") };
        assert!(plain.in_repository && same(&plain.roots[0], &outer));
    }

    /// Git names a temporary folder by its real path (macOS: /private/var for /var).
    fn same(a: &Path, b: &Path) -> bool {
        a.canonicalize().ok() == b.canonicalize().ok()
    }
}
