//! What a launch asks for (#27): the usual window, or a folder's repositories in a window of their own.

use crate::core::git;
use std::path::{Component, Path, PathBuf};

/// What a launch opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Launch {
    /// The usual window; with a folder that holds no repository, which it says so of.
    Main(Option<PathBuf>),
    /// A folder's repositories in a window of their own.
    Single(SingleRepository),
}

/// What a launch with these arguments, in that working directory, opens (see `requested_folder`). Looks for the
/// folder's repositories before there is a window: the one it is in, or those in it; the ones inside those come
/// once the window is up, as looking for them takes git a while.
pub fn decide(args: &[String], cwd: Option<&Path>, home: Option<&Path>, inside: &[PathBuf]) -> Launch {
    let Some(folder) = requested_folder(args, cwd, home, inside) else { return Launch::Main(None) };
    match SingleRepository::find(folder.clone()) {
        Some(single) => Launch::Single(single),
        None => Launch::Main(Some(folder)),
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
    /// The folder's repositories: the one it is in, or those in it; `None` when there are none.
    pub fn find(folder: PathBuf) -> Option<SingleRepository> {
        let (roots, in_repository) = match git::repository_root(&folder) {
            Some(root) => (vec![root], true),
            None => (git::nested_repositories(&folder, 3), false),
        };
        (!roots.is_empty()).then_some(SingleRepository { folder, roots, in_repository })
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
        // FNV-1a.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in norm(self.identity()).bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
        hash
    }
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

/// The folder a launch asks to open in a window of its own: the first argument that is not a flag (a file stands for
/// the folder it is in), or else the working directory. Not a working directory a plain launch starts in: the home
/// folder (where the Run box and a new terminal start), a drive's root, or anywhere in `inside` (DiffCode's own
/// folder; on Windows also the system's and the desktop). A restart (`--relaunch`) comes back from its arguments alone.
pub fn requested_folder(args: &[String], cwd: Option<&Path>, home: Option<&Path>, inside: &[PathBuf]) -> Option<PathBuf> {
    if let Some(arg) = args.iter().find(|a| !a.starts_with('-')) {
        let path = PathBuf::from(arg);
        let path = clean(&match cwd {
            Some(cwd) if path.is_relative() => cwd.join(path),
            _ => path,
        });
        return if path.is_dir() {
            Some(path)
        } else if path.is_file() {
            path.parent().map(Path::to_path_buf)
        } else {
            None
        };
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

/// The path without its `.` parts, and with each `..` taking the part before it away.
fn clean(path: &Path) -> PathBuf {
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
fn is_within(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (norm(path), norm(folder));
    !folder.is_empty() && (path == folder || path.starts_with(&format!("{folder}/")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let ask = |a: &[&str], cwd: &Path| requested_folder(&args(a), Some(cwd), Some(&home), &inside);
        // Named: as given, relative to the working directory, or the folder of a file.
        assert_eq!(ask(&[repo.to_str().unwrap()], &home), Some(repo.clone()));
        assert_eq!(ask(&["app"], &home.join("work")), Some(home.join("work").join("app")));
        assert_eq!(ask(&["."], &repo), Some(repo.clone()));
        assert_eq!(ask(&[".."], &repo.join("src")), Some(repo.clone()));
        assert_eq!(ask(&["README.md"], &repo), Some(repo.clone()));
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
        assert_eq!(requested_folder(&[], None, Some(&home), &inside), None);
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
        let open = |cwd: &Path| decide(&[], Some(cwd), Some(&home), &[]);
        let Launch::Single(single) = open(&app.join("src")) else { panic!("not a window of its own") };
        assert_eq!(single.roots.len(), 1);
        assert!(same(&single.roots[0], &app), "{:?}", single.roots);
        assert!(same(single.identity(), &app));
        let Launch::Single(at_root) = open(&app) else { panic!("not a window of its own") };
        assert_eq!(at_root.key(), single.key());
        let Launch::Single(both) = open(&work) else { panic!("not a window of its own") };
        assert_eq!(both.roots, vec![app.clone(), site.clone()]);
        assert_eq!(both.identity(), work.as_path());
        assert_eq!(open(&empty), Launch::Main(Some(empty.clone())));
        assert_eq!(open(&home.clone()), Launch::Main(None));
    }

    /// Git names a temporary folder by its real path (macOS: /private/var for /var).
    fn same(a: &Path, b: &Path) -> bool {
        a.canonicalize().ok() == b.canonicalize().ok()
    }
}
