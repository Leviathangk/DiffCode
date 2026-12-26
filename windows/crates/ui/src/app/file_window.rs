//! A file in a window of its own: dropped on DiffCode, opened with it in the file manager, or named in a terminal. The
//! window shows that file and nothing else, read again whenever another program writes it, and the main window and its
//! project list stay as they are. It is DiffCode started again, as a folder's window is (#27).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{launch, App, PlatformRequest};
use crate::core::diff::{DiffRequest, Source};
use crate::core::lf;
use crate::core::util::natural_cmp;
use crate::core::watcher::{Changes, FileWatcher};

/// Shows the window's file in its repository, in the main window.
pub const SHOW_IN_PROJECT: &str = "file.showInProject";

/// The commands that do something in the window; the rest are for projects and comparisons.
pub const COMMANDS: [&str; 33] = [
    "file.compareText",
    "file.compareFiles",
    "file.compareFolders",
    "git.refresh",
    "file.save",
    "file.exportHTML",
    "file.exportPDF",
    "file.reveal",
    "file.openInEditor",
    "file.copyWholePath",
    "file.copyPath",
    "file.copyReference",
    SHOW_IN_PROJECT,
    "app.settings",
    "view.closeFile",
    "view.wrap",
    "view.minimap",
    "view.markdown",
    "view.foldBlock",
    "view.unfoldBlock",
    "view.foldAll",
    "view.unfoldAll",
    "view.fontUp",
    "view.fontDown",
    "view.uiFontUp",
    "view.uiFontDown",
    "view.theme",
    "nav.action",
    "nav.line",
    "nav.outline",
    "nav.find",
    "nav.findNext",
    "nav.findPrevious",
];

/// How large the window opens, in points, until one was made another size, and the least it can be made.
pub const USUAL_SIZE: (i32, i32) = (960, 820);
pub const LEAST_SIZE: (i32, i32) = (560, 320);

/// How many files given at once open: each has a window.
pub const MOST_AT_ONCE: usize = 10;

/// How soon a file that was written is looked at once more: it was still being read, or it is gone, as it is for a
/// moment while another takes its place.
const SOON: Duration = Duration::from_millis(300);
/// How often a file is looked at where nothing tells of changes.
const NOW_AND_THEN: Duration = Duration::from_secs(2);

/// The file of a window.
#[derive(Clone, Debug, PartialEq)]
pub struct SingleFile {
    pub path: PathBuf,
    /// The folder above it that is a repository's, when it is in one: its changes and its history are to be had there.
    pub repository: Option<PathBuf>,
    /// Where the file is, whatever link or spelling led there: what tells its window from another file's.
    pub identity: PathBuf,
}

impl SingleFile {
    pub fn new(path: PathBuf) -> SingleFile {
        let identity = path.canonicalize().unwrap_or_else(|_| path.clone());
        SingleFile { repository: repository_above(&path), identity, path }
    }

    /// The identity as a number, the same in every process that asks (a lock's and a window's name).
    pub fn key(&self) -> u64 {
        launch::key_of(&self.identity)
    }

    /// What the viewer shows: the file as it is, whatever git has of it. In a repository its path counts from there, as
    /// a picture or a link that begins with `/` does.
    pub fn request(&self) -> Option<DiffRequest> {
        let root = self.repository.as_deref().or(self.path.parent())?;
        let parts: Vec<String> = self.path.strip_prefix(root).ok()?.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect();
        Some(DiffRequest {
            root: root.to_path_buf(),
            path: parts.join("/"),
            old_path: None,
            kind: None,
            source: Source::File,
            ignore_whitespace: false,
            index_version: None,
        })
    }

    /// What the window goes by: there is a README.md in many a folder.
    pub fn title(&self) -> String {
        let name = |path: Option<&Path>| path.and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned());
        [name(Some(&self.path)), name(self.path.parent())].into_iter().flatten().collect::<Vec<_>>().join(" — ")
    }
}

/// The nearest folder above `file` with a `.git` in it: a folder, or the file a work tree and a submodule have. Only
/// looked at, not handed to git: the window needs none.
fn repository_above(file: &Path) -> Option<PathBuf> {
    if file.components().any(|part| part.as_os_str() == ".git") {
        return None;
    }
    file.ancestors().skip(1).filter(|folder| folder.parent().is_some()).find(|folder| folder.join(".git").exists()).map(Path::to_path_buf)
}

/// What was dropped on a window at once. What is not there is left out.
#[derive(Debug, Default, PartialEq)]
pub struct Given {
    /// Their repositories join the project list.
    pub folders: Vec<PathBuf>,
    /// Each opens in a window of its own.
    pub files: Vec<PathBuf>,
    /// Two files and nothing else: they are compared. By name, as a file manager lists them: which of them was meant to
    /// come first it does not tell.
    pub compared: Option<[PathBuf; 2]>,
}

impl Given {
    pub fn new(mut paths: Vec<PathBuf>) -> Given {
        paths.retain(|path| path.exists());
        let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| path.is_dir());
        match <[PathBuf; 2]>::try_from(files) {
            Ok(mut pair) if folders.is_empty() => {
                pair.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
                Given { compared: Some(pair), ..Default::default() }
            }
            Ok(pair) => Given { folders, files: pair.into(), compared: None },
            Err(files) => Given { folders, files, compared: None },
        }
    }
}

/// The window's file and what tells of changes to it.
pub struct FileWindow {
    pub file: SingleFile,
    watcher: Option<FileWatcher>,
    /// When the file is looked at next, told of a change or not.
    look_at: Option<Instant>,
    /// Nothing tells of changes where the file is.
    polls: bool,
}

impl FileWindow {
    /// From here on the file is looked at now and then.
    fn poll(&mut self) {
        self.watcher = None;
        self.polls = true;
        self.look_at = Some(Instant::now() + NOW_AND_THEN);
    }
}

impl App {
    /// Makes this window the one of `file`. It has no projects, and leaves the project list, the main window's place and
    /// update checks to the main window.
    pub fn open_file_window(&mut self, file: SingleFile) {
        self.settings.single_repository = true;
        self.file_window = Some(FileWindow { file, watcher: None, look_at: None, polls: false });
    }

    pub(super) fn start_file_window(&mut self) {
        let Some(request) = self.file_window.as_ref().and_then(|w| w.file.request()) else { return };
        self.viewer.open_loose(request);
        self.watch_file();
        self.focus_viewer();
    }

    /// Whether the window's file has a project to be looked at in.
    pub fn can_show_in_project(&self) -> bool {
        self.file_window.as_ref().is_some_and(|w| w.file.repository.is_some())
    }

    /// The file in its repository, in the main window: its changes, its history and who wrote what are there.
    pub fn show_in_project(&mut self) {
        if self.can_show_in_project() && self.viewer.save_edits() {
            let file = self.file_window.as_ref().map(|w| w.file.path.clone());
            self.requests.push(PlatformRequest::InMainWindow(file.into_iter().collect()));
        }
    }

    /// What was dropped on this window. Folders dropped on a file's go to the main window's list: that window has none.
    pub(super) fn take_given(&mut self, paths: Vec<PathBuf>) {
        let Given { folders, mut files, compared } = Given::new(paths);
        if let Some(pair) = compared {
            self.requests.push(PlatformRequest::NewTextComparison(pair.into()));
        }
        if !folders.is_empty() {
            if self.file_window.is_some() {
                self.requests.push(PlatformRequest::InMainWindow(folders));
            } else {
                self.add_projects(folders);
            }
        }
        if files.len() > MOST_AT_ONCE {
            files.truncate(MOST_AT_ONCE);
            self.say_files_were_left_out();
        }
        self.requests.extend(files.into_iter().map(PlatformRequest::NewWindow));
    }

    pub fn say_files_were_left_out(&mut self) {
        let most = MOST_AT_ONCE;
        self.show_toast(lf!("Only the first {most} files were opened", "一次最多打开 {most} 个文件"));
    }

    /// A link of the Markdown file leads to another file: that one opens as this one did. A folder shows in the file
    /// manager.
    pub(super) fn open_linked_file(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.requests.push(PlatformRequest::OpenFolder(path));
        } else if path.exists() {
            self.requests.push(PlatformRequest::NewWindow(path));
        } else {
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            self.show_toast(lf!("There is no {name}", "没有找到 {name}"));
        }
    }

    // MARK: Written by other programs

    /// Has the system tell of changes to the file. Not on WSL's share, where a watch would start and never report
    /// anything.
    fn watch_file(&mut self) {
        let Some(window) = &mut self.file_window else { return };
        let path = window.file.identity.clone();
        if crate::core::wsl::location(&window.file.path).is_some() || crate::core::wsl::location(&path).is_some() {
            return window.poll();
        }
        let poster = self.jobs.poster();
        self.jobs.spawn(
            move || FileWatcher::of_file(&path, move |changes| poster.post(move |app: &mut App| app.file_was_written(changes))).ok(),
            |app: &mut App, watcher| {
                let Some(window) = &mut app.file_window else { return };
                match watcher {
                    Some(watcher) => window.watcher = Some(watcher),
                    None => window.poll(),
                }
                // Written between being read and being watched.
                app.read_file_again();
            },
        );
    }

    /// By another program or from here.
    fn file_was_written(&mut self, changes: Changes) {
        let Some(window) = &mut self.file_window else { return };
        if changes.ended {
            // Its folder went away, and the watch with it.
            window.poll();
        }
        if self.viewer.is_loading || !window.file.path.exists() {
            window.look_at = Some(Instant::now() + SOON);
        } else {
            self.viewer.reload_if_stale(None);
        }
    }

    /// Looks at the file when that is due; when it next is.
    pub(super) fn tick_file_window(&mut self, visible: bool, now: Instant) -> Option<Instant> {
        let window = self.file_window.as_mut()?;
        if window.look_at.is_some_and(|at| at <= now) {
            if self.viewer.is_loading {
                window.look_at = Some(now + SOON);
            } else {
                window.look_at = window.polls.then(|| now + NOW_AND_THEN);
                self.viewer.reload_if_stale(None);
            }
        }
        // Out of sight, a look now and then can wait until the window is back.
        window.look_at.filter(|_| visible || !window.polls)
    }

    /// Back in this window, or asked to: should nothing have told of a change.
    pub(super) fn read_file_again(&mut self) {
        if self.file_window.is_some() {
            self.viewer.reload_if_stale(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::commands::{belongs, commands, default_commands};
    use super::super::settings::Settings;
    use super::super::viewer::ViewerEvent;
    use super::*;
    use crate::core::diff::Content;
    use crate::platform::{OpeningSize, Program, WindowPlace};

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it never came");
    }

    fn lines(app: &App) -> Vec<String> {
        let text = app.viewer.document().filter(|d| matches!(d.content, Content::Text));
        text.map(|d| d.right.lines().iter().map(|line| line.to_string()).collect()).unwrap_or_default()
    }

    fn is_gone(app: &App) -> bool {
        !app.viewer.is_loading && app.viewer.document().is_some_and(|d| matches!(d.content, Content::Message { .. }))
    }

    struct Pasted(&'static str);

    impl crate::text_field::Clipboard for Pasted {
        fn get(&mut self) -> Option<String> {
            Some(self.0.into())
        }
        fn set(&mut self, _: &str) {}
    }

    /// The window of `file`, with its text on screen and the system telling of changes.
    fn window(dir: &Path, file: &Path) -> App {
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        app.open_file_window(SingleFile::new(file.to_path_buf()));
        app.start_file_window();
        settle(&mut app, |a| !a.viewer.is_loading && a.viewer.document().is_some() && a.file_window.as_ref().unwrap().watcher.is_some());
        app
    }

    /// A folder with a repository in it (all a window looks for is its `.git`), and a file outside.
    fn folder() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_path_buf();
        std::fs::create_dir_all(base.join("shop").join(".git")).unwrap();
        std::fs::create_dir_all(base.join("shop").join("docs")).unwrap();
        std::fs::write(base.join("shop").join("docs").join("plan.md"), "# Plan\n").unwrap();
        std::fs::write(base.join("notes.md"), "# Notes\n").unwrap();
        (dir, base)
    }

    #[test]
    fn what_is_dropped_is_sorted() {
        let (_dir, base) = folder();
        let at = |name: &str| base.join(name);
        for name in ["n2.txt", "n10.txt"] {
            std::fs::write(at(name), name).unwrap();
        }
        let given = |names: &[&str]| Given::new(names.iter().map(|n| at(n)).collect());
        let sorted = |folders: &[&str], files: &[&str]| Given { folders: folders.iter().map(|n| at(n)).collect(), files: files.iter().map(|n| at(n)).collect(), compared: None };
        assert_eq!(given(&["notes.md"]), sorted(&[], &["notes.md"]));
        assert_eq!(given(&["shop", "notes.md", "gone.md"]), sorted(&["shop"], &["notes.md"]));
        assert_eq!(given(&["n10.txt", "n2.txt"]).compared, Some([at("n2.txt"), at("n10.txt")]), "by name, as they are listed");
        assert_eq!(given(&["n10.txt", "shop", "n2.txt"]), sorted(&["shop"], &["n10.txt", "n2.txt"]), "with a folder they are not compared");
        assert_eq!(given(&["n10.txt", "n2.txt", "notes.md"]), sorted(&[], &["n10.txt", "n2.txt", "notes.md"]));
        assert_eq!(given(&["shop", "shop/docs"]), sorted(&["shop", "shop/docs"], &[]));
        assert_eq!(given(&["gone.md"]), Given::default());
    }

    #[test]
    fn a_file_is_known_by_where_it_is() {
        let (_dir, base) = folder();
        let (plan, notes) = (SingleFile::new(base.join("shop/docs/plan.md")), SingleFile::new(base.join("notes.md")));
        assert_eq!(plan.repository, Some(base.join("shop")));
        assert_eq!(notes.repository, None);
        assert_eq!(plan.request().map(|r| (r.root, r.path)), Some((base.join("shop"), "docs/plan.md".to_string())));
        assert_eq!(notes.request().map(|r| (r.root, r.path)), Some((base.clone(), "notes.md".to_string())));
        assert_eq!(plan.title(), "plan.md — docs");
        assert_ne!(plan.key(), notes.key());
        // Git's own files belong to no work tree.
        std::fs::write(base.join("shop/.git/config"), "[core]").unwrap();
        assert_eq!(SingleFile::new(base.join("shop/.git/config")).repository, None);
        #[cfg(unix)]
        {
            // Through a link it is the same file, though it shows where it was asked for.
            std::os::unix::fs::symlink(base.join("notes.md"), base.join("shop/CLAUDE.md")).unwrap();
            let link = SingleFile::new(base.join("shop/CLAUDE.md"));
            assert_eq!(link.key(), notes.key());
            assert_eq!((link.repository.clone(), link.title()), (Some(base.join("shop")), "CLAUDE.md — shop".to_string()));
        }
    }

    /// Another program's writes show, however it writes, and so does that the file is gone.
    #[test]
    fn the_window_follows_its_file() {
        let (_dir, base) = folder();
        let file = base.join("notes.md");
        let mut app = window(&base, &file);
        assert!(app.projects.is_empty() && app.viewer.loose);
        assert_eq!(lines(&app), ["# Notes"]);
        std::fs::write(&file, "# Notes\n\nwritten in place\n").unwrap();
        settle(&mut app, |a| lines(a).len() == 3);
        std::fs::write(base.join("notes.md.tmp"), "# Replaced\n").unwrap();
        std::fs::rename(base.join("notes.md.tmp"), &file).unwrap();
        settle(&mut app, |a| lines(a) == ["# Replaced"]);
        std::fs::remove_file(&file).unwrap();
        settle(&mut app, is_gone);
        std::fs::write(&file, "# There again\n").unwrap();
        settle(&mut app, |a| lines(a) == ["# There again"]);
    }

    /// Where nothing tells of changes, the file is looked at now and then, but not while the window is out of sight; and
    /// on the way back into the window.
    #[test]
    fn a_file_that_cannot_be_watched_is_looked_at() {
        let (_dir, base) = folder();
        let file = base.join("notes.md");
        let mut app = window(&base, &file);
        app.file_window.as_mut().unwrap().poll();
        std::fs::write(&file, "# One\n\nmore\n").unwrap();
        let now = Instant::now();
        let due = app.tick_file_window(true, now).expect("it is looked at again");
        assert!(due > now && due <= now + NOW_AND_THEN + SOON);
        assert_eq!(app.tick_file_window(false, now), None, "out of sight there is nothing to wake up for");
        assert_eq!(lines(&app), ["# Notes"]);
        app.tick_file_window(true, due);
        settle(&mut app, |a| lines(a).len() == 3);
        std::fs::write(&file, "# Two\n").unwrap();
        app.came_to_front();
        settle(&mut app, |a| lines(a) == ["# Two"]);
    }

    #[test]
    fn what_is_typed_is_saved_and_not_read_back() {
        let (_dir, base) = folder();
        let file = base.join("shop/docs/plan.md");
        let mut app = window(&base, &file);
        assert!(app.viewer.canvas.editor.is_some(), "it can be typed in");
        app.viewer.canvas.select_all();
        app.viewer.canvas.paste(&mut Pasted("# Typed\n"));
        let actions = app.viewer.canvas.take_actions();
        let mut size = app.settings.font_size;
        app.viewer.handle_canvas_actions(actions, &mut size);
        app.viewer.save_now();
        settle(&mut app, |_| std::fs::read_to_string(&file).is_ok_and(|text| text.starts_with("# Typed")));
        // The system tells of it a moment later: nothing to read again, and what can be undone stays.
        let end = Instant::now() + Duration::from_millis(900);
        while Instant::now() < end {
            app.tick();
            app.drain_events();
            assert!(!app.viewer.is_loading);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(app.viewer.canvas.editor.as_ref().is_some_and(|e| e.has_edits()));
    }

    #[test]
    fn the_window_has_commands_and_a_menu_of_its_own() {
        let (_dir, base) = folder();
        let main = App::new(Settings::load(&base.join("settings.ini")));
        let mut inside = window(&base, &base.join("shop/docs/plan.md"));
        let mut outside = window(&base, &base.join("notes.md"));
        let all = default_commands(&main);
        for id in COMMANDS {
            assert!(all.iter().any(|c| c.id == id), "{id} is a command");
            assert!(belongs(&inside, id), "{id}");
            assert_eq!(belongs(&main, id), id != SHOW_IN_PROJECT, "{id}");
            assert_eq!(belongs(&outside, id), id != SHOW_IN_PROJECT, "{id}");
        }
        for id in ["git.commit", "project.add", "nav.everywhere", "term.new", "view.changes", "git.annotate", "nav.nextFile"] {
            assert!(!belongs(&inside, id), "{id}");
        }
        assert!(inside.has_no_projects() && !inside.is_main_window() && !inside.is_comparison_window());

        let titles = |app: &mut App| app.viewer_context_menu().into_iter().map(|item| item.title).collect::<Vec<_>>();
        let menu = titles(&mut inside);
        for title in ["Show in Project", "Copy Path", "Copy Relative Path"] {
            assert!(menu.iter().any(|t| t == title), "{title}: {menu:?}");
        }
        for title in ["Select in File Tree", "Insert Path into Terminal"] {
            assert!(!menu.iter().any(|t| t == title), "{title}: {menu:?}");
        }
        let menu = titles(&mut outside);
        assert!(!menu.iter().any(|t| t == "Show in Project" || t == "Copy Relative Path"), "{menu:?}");

        let copied = |app: &mut App| {
            app.copy_path(false);
            match app.requests.pop() {
                Some(PlatformRequest::Copy(text)) => text,
                _ => panic!("nothing copied"),
            }
        };
        assert_eq!(copied(&mut inside), "docs/plan.md");
        assert_eq!(PathBuf::from(copied(&mut outside)), base.join("notes.md"));

        let command = |app: &App| commands(app).into_iter().find(|c| c.id == SHOW_IN_PROJECT).unwrap().action;
        command(&inside)(&mut inside);
        assert!(matches!(inside.requests.pop(), Some(PlatformRequest::InMainWindow(paths)) if paths == [base.join("shop/docs/plan.md")]));
        outside.show_in_project();
        assert!(outside.requests.is_empty());
        // Close File closes the window.
        outside.close_viewer_file();
        assert!(matches!(outside.requests.pop(), Some(PlatformRequest::Quit)));
    }

    #[test]
    fn a_link_opens_its_file_on_its_own() {
        let (_dir, base) = folder();
        let mut app = window(&base, &base.join("shop/docs/plan.md"));
        let mut follow = |link: &str| {
            app.toast = None;
            app.viewer.open_markdown_link(link);
            app.drain_events();
            (app.requests.pop(), app.toast.take().map(|t| t.text))
        };
        // Out of its repository too.
        assert!(matches!(follow("../../notes.md#top"), (Some(PlatformRequest::NewWindow(path)), None) if path == base.join("notes.md")));
        assert!(matches!(follow("/docs/plan.md"), (Some(PlatformRequest::NewWindow(path)), None) if path == base.join("shop/docs/plan.md")));
        assert!(matches!(follow("../docs/"), (Some(PlatformRequest::OpenFolder(path)), None) if path == base.join("shop/docs")));
        assert!(matches!(follow("gone%20one.md"), (None, Some(text)) if text.contains("gone one.md")));
        assert!(matches!(follow("https://example.com"), (Some(PlatformRequest::OpenUrl(_)), None)));
        assert!(matches!(follow("?raw=1"), (None, None)));
        assert!(!app.viewer.events.iter().any(|e| matches!(e, ViewerEvent::OpenRepositoryFile(_))));
    }

    /// Files dropped on any window open beside it; folders join a project list, of the main window when this has none.
    #[test]
    fn what_is_dropped_on_a_window_opens_beside_it() {
        let (_dir, base) = folder();
        let at = |name: &str| base.join(name);
        let many: Vec<PathBuf> = (1..=12).map(|n| at(&format!("n{n}.txt"))).collect();
        for file in &many {
            std::fs::write(file, "x").unwrap();
        }
        let mut file = window(&base, &at("notes.md"));
        let mut main = App::new(Settings::load(&at("settings.ini")));
        for app in [&mut file, &mut main] {
            app.take_given(vec![at("notes.md")]);
            assert!(matches!(&app.requests[..], [PlatformRequest::NewWindow(path)] if *path == at("notes.md")));
            app.requests.clear();
            app.take_given(vec![many[2].clone(), many[1].clone()]);
            assert!(matches!(&app.requests[..], [PlatformRequest::NewTextComparison(pair)] if *pair == [many[1].clone(), many[2].clone()]));
            app.requests.clear();
            assert!(app.toast.is_none());
            app.take_given(many.clone());
            assert_eq!(app.requests.len(), MOST_AT_ONCE);
            assert!(app.toast.is_some());
            app.requests.clear();
            assert!(app.projects.is_empty());
        }
        file.take_given(vec![at("shop")]);
        assert!(matches!(&file.requests[..], [PlatformRequest::InMainWindow(paths)] if *paths == [at("shop")]));
        main.take_given(vec![at("shop")]);
        assert!(main.requests.is_empty(), "its own list");
    }

    /// The next window opens as large as the last was made, and the main window keeps its place.
    #[test]
    fn the_window_keeps_its_size_alone() {
        let (_dir, base) = folder();
        let place = |width: i32, height: i32, dpi: u32| WindowPlace { x: 10, y: 20, width, height, maximized: false, dpi };
        let mut main = App::new(Settings::load(&base.join("settings.ini")));
        main.save_window_placement(place(1500, 900, 96));
        assert_eq!((main.window_size(), main.least_size()), (OpeningSize::Content(1280, 820), (720, 480)));
        let mut file = window(&base, &base.join("notes.md"));
        assert_eq!((file.window_placement(), file.window_size()), (None, OpeningSize::Whole(USUAL_SIZE.0, USUAL_SIZE.1)));
        assert_eq!(file.least_size(), LEAST_SIZE);
        file.save_window_placement(place(1050, 1200, 144));
        let mut next = window(&base, &base.join("notes.md"));
        assert_eq!(next.window_size(), OpeningSize::Whole(700, 800));
        // On a screen without room for that, it closes as small as it opened: that is not kept, nor is a maximised one.
        next.window_opened((700, 672));
        next.save_window_placement(place(700, 673, 96));
        next.save_window_placement(WindowPlace { maximized: true, ..place(1280, 672, 96) });
        assert_eq!(window(&base, &base.join("notes.md")).window_size(), OpeningSize::Whole(700, 800));
        next.save_window_placement(place(760, 672, 96));
        assert_eq!(window(&base, &base.join("notes.md")).window_size(), OpeningSize::Whole(760, 672));
        assert_eq!(Settings::load(&base.join("settings.ini")).window, Some(place(1500, 900, 96)));
        // Opened and closed at a scale that does not divide evenly, it neither grows nor shrinks.
        let opened = |points: i32, dpi: u32| (points as f32 * dpi as f32 / 96.0).round() as i32;
        for points in 560..1400 {
            for dpi in [96, 120, 144, 168, 192] {
                assert_eq!(place(opened(points, dpi), 800, dpi).size_in_points().0, points);
            }
        }
    }
}
