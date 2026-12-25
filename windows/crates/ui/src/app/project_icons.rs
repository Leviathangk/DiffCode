//! Icons the user gives projects in DiffCode (#183), in place of the one recognised in them (`project_icon`). A small
//! copy of the picture is kept beside the settings, in a file named for the project's folder: nothing is written into
//! the project, each work tree of a repository can have its own, and the picture it was made from may go.

use super::project::{Project, ProjectId, ICON_PIXELS};
use super::{project_tree, App, PlatformRequest};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::util::sha256_hex;
use crate::platform::{FileKind, Thumbnailer};
use crate::project_icon;
use std::path::{Path, PathBuf};

/// The longest side of the copy that is kept: more than an icon is drawn at.
const KEPT_PIXELS: u32 = 256;

/// A larger file is no picture for an icon: something else was picked.
const LARGEST: u64 = 64 << 20;

/// Where the project with this key (`project_tree::key`) has its own icon, whether or not there is one.
pub fn file(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{}.png", &sha256_hex(key.as_bytes())[..32]))
}

/// The icon the user gave a project, as small as it is drawn; None while there is none, or the file cannot be read as
/// a picture any more (then the recognised one shows again).
pub fn read(file: &Path, thumbnail: Option<&Thumbnailer>) -> Option<Vec<u8>> {
    small(std::fs::read(file).ok()?, ICON_PIXELS, thumbnail)
}

/// A picture file's bytes at most `pixels` on a side; without a thumbnailer the bytes themselves, of a kind we know.
fn small(bytes: Vec<u8>, pixels: u32, thumbnail: Option<&Thumbnailer>) -> Option<Vec<u8>> {
    let kind = project_icon::describe(&bytes[..bytes.len().min(4096)]).map(|(kind, _)| kind);
    // An .ico's best image, when it is a PNG: not every decoder picks the largest of its sizes.
    let bytes = match kind {
        Some(project_icon::Kind::Ico) => crate::paint::png_in_ico(&bytes, pixels).map(<[u8]>::to_vec).unwrap_or(bytes),
        _ => bytes,
    };
    match thumbnail {
        Some(make) => make(&bytes, pixels),
        None => kind.map(|_| bytes),
    }
}

/// Keeps a small copy of the picture in `source` as `file`. The error is what to tell the user.
fn keep(source: &Path, file: &Path, thumbnail: Option<&Thumbnailer>) -> Result<(), String> {
    let name = source.file_name().unwrap_or(source.as_os_str()).to_string_lossy().into_owned();
    let length = std::fs::metadata(source).map_err(|e| e.to_string())?.len();
    let bytes = if length > LARGEST { Vec::new() } else { std::fs::read(source).map_err(|e| e.to_string())? };
    let picture = small(bytes, KEPT_PIXELS, thumbnail)
        .ok_or_else(|| lf!("“{name}” isn't a picture DiffCode can read. PNG, SVG, ICO and JPEG work everywhere.", "“{name}”不是 DiffCode 能读的图片。PNG、SVG、ICO、JPEG 都可以用。"))?;
    write(file, &picture).map_err(|e| e.to_string())
}

/// Writes an icon's file whole: a reader finds the old picture or the new one.
fn write(file: &Path, picture: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = file.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&part, picture)?;
    std::fs::rename(&part, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

impl App {
    /// Tells a project where its own icon is kept.
    pub(super) fn apply_own_icon(&self, project: &mut Project) {
        project.own_icon_file = self.settings.icons_dir().map(|folder| file(&folder, &project_tree::key(&project.url)));
    }

    /// Asks for the picture that is to stand for the project, starting in its folder: it often has a better one than
    /// the one that was recognised.
    pub fn ask_project_icon(&mut self, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let name = &p.name;
        self.requests.push(PlatformRequest::PickFile {
            title: lf!("Choose a picture for “{name}”", "为“{name}”选一张图片"),
            folder: (!crate::core::ssh::is_remote(&p.url)).then(|| p.url.clone()),
            kind: FileKind { name: l("Pictures", "图片"), extension: "png svg ico jpg jpeg webp gif bmp".into() },
            then: Box::new(move |app, source| app.set_project_icon(id, source)),
        });
    }

    /// Gives the project an icon of its own in DiffCode, kept across launches.
    pub fn set_project_icon(&mut self, id: ProjectId, source: PathBuf) {
        let Some(file) = self.project(id).and_then(|p| p.own_icon_file.clone()) else { return };
        let thumbnail = self.icon_thumbnailer.clone().flatten();
        self.jobs.spawn(
            move || keep(&source, &file, thumbnail.as_ref()),
            move |app: &mut App, kept: Result<(), String>| match kept {
                Ok(()) => app.look_for_icon_again(id),
                Err(message) => app.show_failure_text(l("Couldn't change the icon", "无法更换图标"), message),
            },
        );
    }

    /// Back to the icon recognised in the project, or its letters.
    pub fn restore_project_icon(&mut self, id: ProjectId) {
        let Some(file) = self.project(id).and_then(|p| p.own_icon_file.clone()) else { return };
        let _ = std::fs::remove_file(file);
        self.look_for_icon_again(id);
    }

    fn look_for_icon_again(&mut self, id: ProjectId) {
        let thumbnail = self.icon_thumbnailer.clone().flatten();
        if let Some(p) = self.project_mut(id) {
            p.look_for_icon(thumbnail, true);
        }
    }

    /// Find Action's Change Project Icon…: the project on screen.
    pub fn change_current_project_icon(&mut self) {
        if let Some(id) = self.selected {
            self.ask_project_icon(id);
        }
    }

    /// The icons the user gave these projects, for an Undo that brings them back.
    pub(super) fn own_icons(&self, ids: &[ProjectId]) -> Vec<(PathBuf, Vec<u8>)> {
        let files = ids.iter().filter_map(|id| self.project(*id)).filter(|p| p.has_own_icon).filter_map(|p| p.own_icon_file.clone());
        files.filter_map(|file| Some((file.clone(), std::fs::read(file).ok()?))).collect()
    }

    /// Icons back where `own_icons` read them, unless there are others by now.
    pub(super) fn restore_own_icons(&self, icons: Vec<(PathBuf, Vec<u8>)>) {
        for (file, picture) in icons.into_iter().filter(|(file, _)| !file.exists()) {
            let _ = write(&file, &picture);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::Settings;

    /// The start of a PNG of this size, which is all that tells the kinds apart, and something to know it by.
    fn png(side: u32, mark: &str) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(side.to_be_bytes());
        bytes.extend(side.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0]);
        bytes.extend(mark.as_bytes());
        bytes
    }

    fn app(dir: &Path) -> App {
        App::new(Settings::load(&dir.join("settings.ini")))
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Waits for the background work of the app and of its projects.
    fn settle(app: &mut App) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if !app.jobs.busy() && app.projects.iter().all(|p| !p.jobs.busy()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("still busy");
    }

    /// The picture the project's row draws, looked for as the row does when it first shows.
    fn shown(app: &mut App, id: ProjectId) -> Option<Vec<u8>> {
        let p = app.project_mut(id).unwrap();
        p.look_for_icon(None, false);
        settle(app);
        app.project(id).unwrap().icon_pictures.first().cloned()
    }

    /// Every file under `root`, to see that nothing is written there.
    fn files(root: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(root).unwrap().flatten() {
            if entry.path().is_dir() {
                found.extend(files(&entry.path()));
            } else {
                found.push(entry.path());
            }
        }
        found.sort();
        found
    }

    #[test]
    fn a_picked_picture_stands_for_the_project_until_the_default_is_restored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("shop");
        write_file(&root.join(".idea/icon.png"), &png(128, "recognised"));
        write_file(&dir.path().join("mine.png"), &png(512, "mine"));
        let before = files(&root);
        let mut app = app(dir.path());
        let shop = app.install(root.clone());
        assert_eq!(shown(&mut app, shop), Some(png(128, "recognised")));

        app.selected = Some(shop);
        app.change_current_project_icon();
        let Some(PlatformRequest::PickFile { folder, kind, then, .. }) = app.requests.pop() else { panic!("no picker") };
        assert_eq!(folder.as_deref(), Some(root.as_path()), "its folder often has a better one");
        assert_eq!(kind.patterns()[..3], ["*.png", "*.svg", "*.ico"]);
        then(&mut app, dir.path().join("mine.png"));
        settle(&mut app);
        assert_eq!(shown(&mut app, shop), Some(png(512, "mine")), "at once");
        assert!(app.project(shop).unwrap().has_own_icon);
        assert_eq!(files(&root), before, "nothing is written into the project");

        // The picture it was made from may go, and the next launch has it.
        std::fs::remove_file(dir.path().join("mine.png")).unwrap();
        let mut next = self::app(dir.path());
        let again = next.install(root.clone());
        assert_eq!(shown(&mut next, again), Some(png(512, "mine")));

        app.restore_project_icon(shop);
        settle(&mut app);
        assert_eq!(shown(&mut app, shop), Some(png(128, "recognised")));
        assert!(!app.project(shop).unwrap().has_own_icon);
        assert!(files(&dir.path().join("icons")).is_empty(), "no file left for it");
    }

    #[test]
    fn a_file_that_is_no_picture_is_refused_and_the_icon_stays() {
        let dir = tempfile::tempdir().unwrap();
        write_file(&dir.path().join("mine.png"), &png(64, "mine"));
        write_file(&dir.path().join("notes.png"), b"just some notes");
        let mut app = app(dir.path());
        let shop = app.install(dir.path().join("shop"));
        app.set_project_icon(shop, dir.path().join("mine.png"));
        settle(&mut app);

        app.set_project_icon(shop, dir.path().join("notes.png"));
        settle(&mut app);
        let told = app.dialog.take().expect("says so");
        assert!(told.message.contains("notes.png"), "{}", told.message);
        app.set_project_icon(shop, dir.path().join("gone.png"));
        settle(&mut app);
        assert!(app.dialog.is_some(), "a file that is gone is said too");
        assert_eq!(shown(&mut app, shop), Some(png(64, "mine")));
    }

    /// Several work trees of one repository all have its app's icon: that is why each can be given its own.
    #[test]
    fn a_work_tree_shows_only_an_icon_the_user_gave_it() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["shop", "shop-next"] {
            write_file(&dir.path().join(folder).join(".idea/icon.png"), &png(128, "recognised"));
        }
        write_file(&dir.path().join("next.png"), &png(64, "next"));
        let mut app = app(dir.path());
        let shop = app.install(dir.path().join("shop"));
        let next = app.install(dir.path().join("shop-next"));
        let source = crate::paint::ImageSource::new(std::sync::Arc::new(png(128, "recognised")));
        for id in [shop, next] {
            // Found while it stood alone in the list.
            app.project_mut(id).unwrap().icon = Some((source.clone(), crate::geom::Size::new(128.0, 128.0)));
        }
        app.project_mut(next).unwrap().worktree_of = Some(shop);
        assert!(app.project(shop).unwrap().shown_icon().is_some());
        assert!(app.project(next).unwrap().shown_icon().is_none(), "a quiet mark, as before");
        assert_eq!(shown(&mut app, next), None);

        app.set_project_icon(next, dir.path().join("next.png"));
        settle(&mut app);
        assert_eq!(shown(&mut app, next), Some(png(64, "next")));
        app.project_mut(next).unwrap().icon = Some((source, crate::geom::Size::new(64.0, 64.0)));
        assert!(app.project(next).unwrap().shown_icon().is_some());
        assert_eq!(shown(&mut app, shop), Some(png(128, "recognised")), "its repository keeps its own");
    }

    /// One on another computer has nothing recognised in it, but can be given an icon from here.
    #[test]
    fn a_project_on_another_computer_can_have_one() {
        let dir = tempfile::tempdir().unwrap();
        write_file(&dir.path().join("server.png"), &png(64, "server"));
        let mut app = app(dir.path());
        let mut project = Project::new(7, PathBuf::from("ssh://me@example.com/srv/app"));
        app.apply_own_icon(&mut project);
        app.projects.push(project);
        app.ask_project_icon(7);
        let Some(PlatformRequest::PickFile { folder, then, .. }) = app.requests.pop() else { panic!("no picker") };
        assert_eq!(folder, None, "no folder of this computer to start in");
        then(&mut app, dir.path().join("server.png"));
        settle(&mut app);
        assert_eq!(shown(&mut app, 7), Some(png(64, "server")));
    }

    #[test]
    fn a_large_picture_is_kept_small() {
        let dir = tempfile::tempdir().unwrap();
        let (source, kept) = (dir.path().join("photo.jpg"), dir.path().join("icons").join("kept.png"));
        write_file(&source, &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16]);
        let sizes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let asked = sizes.clone();
        let thumbnail: Thumbnailer = std::sync::Arc::new(move |bytes: &[u8], pixels: u32| {
            asked.lock().unwrap().push(pixels);
            (!bytes.is_empty()).then(|| png(pixels, "small"))
        });
        keep(&source, &kept, Some(&thumbnail)).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), png(KEPT_PIXELS, "small"));
        assert_eq!(read(&kept, Some(&thumbnail)), Some(png(ICON_PIXELS, "small")));
        assert_eq!(*sizes.lock().unwrap(), [KEPT_PIXELS, ICON_PIXELS]);
        assert_eq!(files(&dir.path().join("icons")), [kept], "no half-written file beside it");
    }

    /// Taken out of the list, its icon goes too, unless a window of one folder's repositories did it; a closed tab's
    /// Undo brings it back.
    #[test]
    fn a_removed_project_leaves_no_icon_and_the_undo_brings_it_back() {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["shop", "blog"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        write_file(&dir.path().join("mine.png"), &png(64, "mine"));
        let mut app = app(dir.path());
        let shop = app.install(dir.path().join("shop"));
        app.install(dir.path().join("blog"));
        app.set_project_icon(shop, dir.path().join("mine.png"));
        settle(&mut app);
        let kept = app.project(shop).unwrap().own_icon_file.clone().unwrap();
        assert!(kept.exists());

        let mut window = self::app(dir.path());
        window.open_single(crate::app::launch::SingleRepository { folder: dir.path().to_path_buf(), roots: Vec::new(), in_repository: false });
        let there = window.install(dir.path().join("shop"));
        assert_eq!(shown(&mut window, there), Some(png(64, "mine")));
        window.remove_project(there);
        assert!(kept.exists());

        app.selected = Some(shop);
        let key = app.tab_key_of(shop).unwrap();
        app.close_tab(&key);
        assert!(!kept.exists());
        let undo = app.toast.as_mut().and_then(|t| t.action.take()).expect("an Undo in the toast");
        (undo.handler)(&mut app);
        let shop = app.projects.iter().find(|p| p.name == "shop").map(|p| p.id).unwrap();
        assert_eq!(shown(&mut app, shop), Some(png(64, "mine")));
        app.remove_project(shop);
        assert!(!kept.exists());
    }
}
