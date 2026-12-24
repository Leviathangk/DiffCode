//! Compare Text (#135): two texts pasted, typed or dropped in, and what differs between them, in a window of its own.
//! Both sides are edited as a file is, and the diff follows; none of it is in a repository or written to a file. The
//! window is DiffCode started again, as a folder's window is (#27), with no project in it.
//!
//! Compare Files (#174) is the same window with two files read in. They are only looked at: what is typed over them
//! stays in the window, which says so, and a file written elsewhere meanwhile is read again on the way back.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::file_tree::TreeRow;
use super::project::ProjectId;
use super::viewer::{Viewer, ViewerEvent};
use super::{ids, App, ClipboardCommand, MenuItem, PlatformRequest};
use crate::canvas::Mode;
use crate::core::diff::{join_repo_path, Side, SideFile};
use crate::core::git::{self, ChangeKind};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::text_comparison::{self, FileState, FileText};
use crate::geom::Point;

/// Starts DiffCode as such a window.
pub const ARGUMENT: &str = "--compare-text";

/// The commands that do something in the window; the rest are for projects and stay out of its way.
pub const COMMANDS: [&str; 24] = [
    "file.compareText",
    "file.compareFiles",
    "file.compareFolders",
    "app.settings",
    "view.whitespace",
    "view.wrap",
    "view.minimap",
    "view.fold",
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
    "nav.find",
    "nav.findNext",
    "nav.findPrevious",
    "nav.nextDiff",
    "nav.prevDiff",
];

/// What the viewer knows of the two texts besides the text.
#[derive(Default)]
pub struct Texts {
    files: [Option<ReadIn>; 2],
    ignore_whitespace: bool,
    /// Two files were read in: once they are compared, their first difference is shown.
    shows_first: bool,
}

/// The file a side was read from.
#[derive(Clone)]
struct ReadIn {
    path: PathBuf,
    /// How many steps there were to undo once it was read. With fewer the reading was taken back, and the side goes by
    /// its usual title again; with more its text was changed here.
    depth: usize,
    state: Option<FileState>,
    file: SideFile,
    bytes: u64,
    is_empty: bool,
}

impl Viewer {
    /// Shows two empty texts, compared with each other as they are filled.
    pub fn compare_texts(&mut self, ignore_whitespace: bool) {
        self.clear();
        self.unified = false;
        self.texts = Some(Texts { ignore_whitespace, ..Default::default() });
        self.canvas.set_document(Some(text_comparison::document()), Mode::SideBySide, false);
        self.canvas.placeholder = Some(l("Paste or type, or drop a text file here", "在这里粘贴或输入，也可以拖入文本文件"));
        self.canvas.edit_both_sides();
        self.name_texts();
    }

    pub fn compares_texts(&self) -> bool {
        self.texts.is_some()
    }

    /// A side was typed into, or its text replaced.
    pub(super) fn texts_edited(&mut self) {
        let depth = self.text_depths();
        if let Some(texts) = self.texts.as_mut() {
            for (file, depth) in texts.files.iter_mut().zip(depth) {
                if file.as_ref().is_some_and(|f| depth < f.depth) {
                    *file = None;
                }
            }
        }
        self.name_texts();
        self.schedule_diff();
    }

    fn text_depths(&self) -> [usize; 2] {
        [Side::Left, Side::Right].map(|side| self.canvas.text_editor(side).map_or(0, |e| e.undo_depth()))
    }

    /// The file each side shows, and whether its text was changed here since.
    fn files_shown(&self) -> [Option<(&ReadIn, bool)>; 2] {
        let (Some(texts), Some(doc), depths) = (&self.texts, self.canvas.document(), self.text_depths()) else { return [None, None] };
        [Side::Left, Side::Right].map(|side| {
            let file = texts.files[side as usize].as_ref().filter(|f| f.is_empty || !doc.buffer(side).is_blank())?;
            Some((file, depths[side as usize] > file.depth))
        })
    }

    /// Both sides are files read in (#174), rather than texts typed or pasted.
    pub fn compares_files(&self) -> bool {
        self.files_shown().iter().all(|f| f.is_some())
    }

    /// Neither side has anything in it yet.
    pub fn has_blank_texts(&self) -> bool {
        self.compares_texts() && self.document().is_some_and(|d| d.left.is_blank() && d.right.is_blank()) && !self.compares_files()
    }

    /// The files' names as they are told apart.
    fn file_names(&self) -> [Option<String>; 2] {
        let shown = self.files_shown();
        text_comparison::titles([0, 1].map(|i| shown[i].map(|(f, _)| f.path.as_path())))
    }

    fn name_texts(&mut self) {
        let (shown, names) = (self.files_shown(), self.file_names());
        let sides = [Side::Left, Side::Right].map(|side| {
            let i = side as usize;
            let file = shown[i].map(|(f, _)| f.file).unwrap_or_default();
            let title = match (&names[i], shown[i]) {
                (Some(name), Some((_, true))) => lf!("{name} · changes here are not saved", "{name} · 在这里的改动不会保存"),
                (Some(name), _) => name.clone(),
                (None, _) => text_comparison::default_title(side),
            };
            (title, file)
        });
        let Some(doc) = self.canvas.document_mut() else { return };
        let [left, right] = sides;
        (doc.left_title, doc.left_file) = left;
        (doc.right_title, doc.right_file) = right;
    }

    /// Compares the texts as they are now, away from the window's thread; typed into meanwhile, the answer is let go
    /// (the typing asked again).
    pub(super) fn rediff_texts(&mut self) {
        let (Some(texts), Some(doc)) = (&self.texts, self.canvas.document()) else { return };
        if self.canvas.has_composition() {
            self.schedule_diff();
            return;
        }
        let ignore_whitespace = texts.ignore_whitespace;
        let (left, right) = (doc.left.lines().to_vec(), doc.right.lines().to_vec());
        let same_lines = left == right;
        let shown = self.files_shown();
        let both_files = shown.iter().all(|f| f.is_some());
        // The same lines in two files whose bytes are not the same.
        let other_bytes = same_lines && matches!(shown, [Some((a, false)), Some((b, false))] if a.bytes != b.bytes);
        let versions = self.text_versions();
        self.diff_generation += 1;
        let generation = self.diff_generation;
        self.jobs.spawn(
            move || text_comparison::compare(&left, &right, ignore_whitespace, both_files),
            move |viewer: &mut Viewer, found| {
                if viewer.diff_generation != generation || viewer.text_versions() != versions {
                    return;
                }
                let Some((hunks, note)) = found else { return };
                let differs = !hunks.is_empty();
                viewer.canvas.replace_hunks(hunks);
                if let Some(doc) = viewer.canvas.document_mut() {
                    doc.note = if other_bytes { Some(crate::core::diff::only_bytes_differ()) } else { note };
                }
                viewer.diff_revision += 1;
                if viewer.texts.as_mut().is_some_and(|t| std::mem::take(&mut t.shows_first)) && differs {
                    viewer.focus(0, false);
                }
                if viewer.find_visible && !viewer.find_field.text.is_empty() {
                    viewer.run_find(false);
                }
            },
        );
    }

    fn text_versions(&self) -> [Option<(u64, u64)>; 2] {
        [Side::Left, Side::Right].map(|side| self.canvas.text_editor(side).map(|e| (e.id, e.version())))
    }

    pub(super) fn ignore_whitespace_in_texts(&mut self, ignore: bool) {
        if let Some(texts) = self.texts.as_mut().filter(|t| t.ignore_whitespace != ignore) {
            texts.ignore_whitespace = ignore;
            self.diff_at = None;
            self.rediff_texts();
        }
    }

    /// Puts a file's text on a side, coloured as what its name says it is. Ctrl+Z there takes it back.
    pub fn put_text(&mut self, side: Side, file: FileText) {
        if self.texts.is_none() {
            return;
        }
        if let Some(doc) = self.canvas.document_mut() {
            // Coloured in one go once it is there, not first as what was there before.
            doc.buffer_mut(side).states = None;
        }
        self.canvas.replace_side(side, &file.text);
        if let Some(doc) = self.canvas.document_mut() {
            doc.colour(side, file.language);
        }
        if let Some(editor) = self.canvas.text_editor_mut(side) {
            editor.language = Some(file.language);
        }
        self.read_in(side, file);
    }

    /// `side` has the text of `file` now.
    fn read_in(&mut self, side: Side, file: FileText) {
        let depth = self.text_depths()[side as usize];
        if let Some(texts) = self.texts.as_mut() {
            let FileText { path, state, file, bytes, text, .. } = file;
            texts.files[side as usize] = Some(ReadIn { path, depth, state, file, bytes, is_empty: text.is_empty() });
        }
        self.texts_edited();
    }

    /// The files on the sides whose text is still theirs, and how they were on disk when they were read: written since,
    /// they are read again.
    fn files_to_look_at(&self) -> Vec<(Side, PathBuf, Option<FileState>)> {
        let shown = self.files_shown();
        let sides = [Side::Left, Side::Right].into_iter().zip(shown);
        sides.filter_map(|(side, file)| file.filter(|(_, changed)| !changed).map(|(f, _)| (side, f.path.clone(), f.state))).collect()
    }

    /// The file on `side` as it is now, unless that side went on to something else meanwhile, or has it already. What is
    /// in sight stays.
    fn put_text_again(&mut self, side: Side, file: FileText) {
        if !self.files_to_look_at().iter().any(|(s, path, state)| *s == side && *path == file.path && *state != file.state) {
            return;
        }
        self.canvas.refresh_side(side, &file.text);
        self.read_in(side, file);
    }

    /// Exchanges the two sides; again puts them back.
    pub fn swap_texts(&mut self) {
        let Some(texts) = self.texts.as_mut() else { return };
        texts.files.swap(0, 1);
        self.canvas.swap_sides();
        self.name_texts();
        self.diff_at = None;
        self.rediff_texts();
        if self.find_visible {
            self.run_find(false);
        }
    }

    /// Empties both sides. Returns what `restore_texts` needs to bring them back, unless there was nothing in them.
    pub fn clear_texts(&mut self) -> Option<Cleared> {
        self.texts.as_ref()?;
        let filled = [Side::Right, Side::Left].map(|side| (side, self.document().is_some_and(|d| !d.buffer(side).is_blank())));
        let mut cleared = Cleared::default();
        for (side, _) in filled.into_iter().filter(|(_, filled)| *filled) {
            self.canvas.replace_side(side, "");
            cleared.0.extend(self.canvas.text_editor(side).map(|e| (e.id, e.version())));
        }
        if cleared.0.is_empty() {
            return None;
        }
        self.canvas.take_side(Side::Left);
        if let Some(texts) = self.texts.as_mut() {
            cleared.1 = std::mem::take(&mut texts.files);
        }
        self.name_texts();
        self.texts_edited();
        Some(cleared)
    }

    /// Brings back what `clear_texts` took away, on each side that was not typed into since.
    pub fn restore_texts(&mut self, mut cleared: Cleared) {
        for side in [Side::Right, Side::Left] {
            if self.canvas.text_editor(side).is_some_and(|e| cleared.0.contains(&(e.id, e.version()))) {
                self.canvas.take_side(side);
                self.canvas.undo();
                if let Some(texts) = self.texts.as_mut() {
                    texts.files[side as usize] = cleared.1[side as usize].take();
                }
            }
        }
        self.texts_edited();
    }

    /// F7 at the last difference: the first press says so, a second goes on from the first one.
    pub(super) fn step_round_texts(&mut self, delta: i32) {
        let count = self.hunk_count();
        if count == 0 {
            let words = self.document().and_then(|d| d.note.clone()).unwrap_or_else(|| l("No differences", "没有差异"));
            self.events.push(ViewerEvent::Toast(words));
        } else if self.armed.is_some_and(|(d, at)| d == delta && at.elapsed() < Duration::from_secs(3)) {
            self.armed = None;
            self.focus(if delta > 0 { 0 } else { count - 1 }, true);
        } else {
            self.armed = Some((delta, Instant::now()));
            self.events.push(ViewerEvent::Toast(if delta > 0 {
                l("Last difference · press F7 again to start over", "已是最后一处差异 · 再按 F7 回到第一处")
            } else {
                l("First difference · press Shift+F7 again for the last one", "已是第一处差异 · 再按 Shift+F7 跳到最后一处")
            }));
        }
    }
}

/// What Clear took away: the sides it emptied, as they were left, and the files they were read from.
#[derive(Default)]
pub struct Cleared(Vec<(u64, u64)>, [Option<ReadIn>; 2]);

impl App {
    /// File > Compare Text: two texts of the user's own compared, in a new window.
    pub fn present_text_comparison(&mut self) {
        self.requests.push(PlatformRequest::NewTextComparison(Vec::new()));
    }

    /// File > Compare Files (#174): two files on this computer, picked together or one after the other, beside each
    /// other. They need not be in a repository.
    pub fn present_file_comparison(&mut self) {
        let folder = self.current_project().map(|p| p.url.clone()).filter(|f| !crate::core::ssh::is_remote(f));
        self.requests.push(PlatformRequest::PickFiles {
            title: l("Choose the two files to compare, or the one on the left first", "选择要比较的两个文件，或先选左侧的一个"),
            folder,
            several: true,
            then: Box::new(|app, files| app.compared_files_picked(files)),
        });
    }

    fn compared_files_picked(&mut self, files: Vec<PathBuf>) {
        match &files[..] {
            [] => {}
            [left] => {
                let (left, name) = (left.clone(), left.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                self.requests.push(PlatformRequest::PickFiles {
                    title: lf!("Choose the file to compare “{name}” with", "选择要和“{name}”比较的文件"),
                    folder: left.parent().map(PathBuf::from),
                    several: false,
                    then: Box::new(move |app, files| {
                        if let Some(right) = files.into_iter().next() {
                            app.compare_files(left, right);
                        }
                    }),
                });
            }
            [left, right] => self.compare_files(left.clone(), right.clone()),
            _ => self.show_toast(l("Choose two files, no more", "一次只能比较两个文件")),
        }
    }

    /// Two files beside each other in a window that compares texts: this one, when it is one and still empty.
    pub fn compare_files(&mut self, left: PathBuf, right: PathBuf) {
        if self.viewer.has_blank_texts() {
            self.read_texts(vec![(Side::Left, left), (Side::Right, right)]);
        } else {
            self.requests.push(PlatformRequest::NewTextComparison(vec![left, right]));
        }
    }

    /// Two rows picked in the file tree beside each other, the upper one on the left: two files or two folders. Not
    /// one of each, nor what was deleted, nor on another computer: the window reads them from this one's disk.
    pub fn compare_rows_item(&self, id: ProjectId, rows: &[TreeRow]) -> Option<MenuItem> {
        let [upper, lower] = rows else { return None };
        let root = &self.project(id)?.url;
        let is_there = |row: &TreeRow| !matches!(row.change.as_ref().map(|c| c.kind), Some(ChangeKind::Deleted));
        if upper.is_directory != lower.is_directory || !is_there(upper) || !is_there(lower) || crate::core::ssh::is_remote(root) {
            return None;
        }
        let [left, right] = [upper, lower].map(|row| join_repo_path(root, &row.path));
        Some(if upper.is_directory {
            MenuItem::new(l("Compare These Two Folders", "比较这两个文件夹"), move |app| app.compare_two_folders(left, right))
        } else {
            MenuItem::new(l("Compare These Two Files", "比较这两个文件"), move |app| app.compare_files(left, right))
        })
    }

    /// Makes this window one that compares two texts, read from the files named if any were. It has no projects, and
    /// leaves the project list, the main window's place and update checks to the main window.
    pub fn open_text_comparison(&mut self, named: Vec<PathBuf>) {
        self.settings.single_repository = true;
        self.viewer.compare_texts(self.settings.ignore_whitespace);
        self.read_texts([Side::Left, Side::Right].into_iter().zip(named).collect());
    }

    pub fn compares_texts(&self) -> bool {
        self.viewer.compares_texts()
    }

    /// Two texts or two folders (#146) beside each other: no projects, no terminals.
    pub fn is_comparison_window(&self) -> bool {
        self.compares_texts() || self.folders.is_some()
    }

    /// The window with the project list: not a folder's (#27), nor one comparing two things.
    pub fn is_main_window(&self) -> bool {
        self.single.is_none() && !self.is_comparison_window()
    }

    pub(super) fn start_text_comparison(&mut self) {
        self.git_missing = !git::is_available();
        self.focus_request = Some(ids::canvas());
    }

    /// Files dropped on the window: read into the side they were dropped on; two at once fill both sides.
    pub(super) fn drop_texts(&mut self, paths: Vec<PathBuf>, at: Point) {
        let on = self.viewer.canvas.text_side_at(at).unwrap_or(self.viewer.canvas.edit_side());
        match &paths[..] {
            [] => {}
            [one] => self.read_texts(vec![(on, one.clone())]),
            [first, second, ..] => self.read_texts(vec![(Side::Left, first.clone()), (Side::Right, second.clone())]),
        }
    }

    /// Reads files into the sides named; two of them are then shown from their first difference on.
    pub fn read_texts(&mut self, files: Vec<(Side, PathBuf)>) {
        if files.is_empty() {
            return;
        }
        self.jobs.spawn(
            move || files.into_iter().map(|(side, path)| (side, text_comparison::read(&path))).collect::<Vec<_>>(),
            move |app: &mut App, read| {
                let both = read.len() == 2 && read.iter().all(|(_, file)| file.is_ok());
                // The left one last: the caret is there then.
                for (side, file) in read.into_iter().rev() {
                    match file {
                        Ok(file) => {
                            app.viewer.put_text(side, file);
                            app.focus_request = Some(ids::canvas());
                        }
                        Err(reason) => app.show_toast(reason),
                    }
                }
                if let Some(texts) = app.viewer.texts.as_mut() {
                    texts.shows_first |= both;
                }
            },
        );
    }

    /// Back in this window: a file that was written meanwhile is read again, unless its text was changed here.
    pub(super) fn read_written_texts(&mut self) {
        let files = self.viewer.files_to_look_at();
        if files.is_empty() {
            return;
        }
        self.jobs.spawn(
            move || {
                let written = files.into_iter().filter(|(_, path, state)| text_comparison::state(path).is_some_and(|now| Some(now) != *state));
                written.filter_map(|(side, path, _)| Some((side, text_comparison::read(&path).ok()?))).collect::<Vec<_>>()
            },
            |app: &mut App, read| {
                for (side, file) in read {
                    app.viewer.put_text_again(side, file);
                }
            },
        );
    }

    /// The menu's Open File: into the side typed into.
    pub fn choose_compared_file(&mut self) {
        let side = self.viewer.canvas.edit_side();
        let title = match side {
            Side::Left => l("Choose the file on the left", "选择左侧的文件"),
            Side::Right => l("Choose the file on the right", "选择右侧的文件"),
        };
        let folder = self.viewer.files_shown().iter().flatten().next().and_then(|(f, _)| f.path.parent()).map(PathBuf::from);
        self.requests.push(PlatformRequest::PickFiles {
            title,
            folder,
            several: false,
            then: Box::new(move |app, files| app.read_texts(files.into_iter().take(1).map(|file| (side, file)).collect())),
        });
    }

    /// What the window goes by: its files, or that it compares text.
    pub(super) fn text_comparison_title(&self) -> String {
        match self.viewer.file_names() {
            [Some(left), Some(right)] => format!("{left} ↔ {right}"),
            _ => l("Compare Text", "比较文本"),
        }
    }

    pub fn swap_texts(&mut self) {
        self.viewer.swap_texts();
        self.focus_request = Some(ids::canvas());
    }

    pub fn clear_texts(&mut self) {
        self.focus_request = Some(ids::canvas());
        if let Some(cleared) = self.viewer.clear_texts() {
            self.show_toast_action(l("Cleared", "已清空"), l("Undo", "撤销"), move |app| {
                app.viewer.restore_texts(cleared);
                app.focus_request = Some(ids::canvas());
            });
        }
    }

    pub(super) fn text_context_menu(&self) -> Vec<MenuItem> {
        vec![
            MenuItem::new(l("Cut", "剪切"), |app| app.canvas_clipboard(ClipboardCommand::Cut)).shortcut("Ctrl+X"),
            MenuItem::new(l("Copy", "复制"), |app| app.canvas_clipboard(ClipboardCommand::Copy)).shortcut("Ctrl+C"),
            MenuItem::new(l("Paste", "粘贴"), |app| app.canvas_clipboard(ClipboardCommand::Paste)).shortcut("Ctrl+V"),
            MenuItem::new(l("Select All", "全选"), |app| app.viewer.canvas.select_all()).shortcut("Ctrl+A"),
            MenuItem::separator(),
            MenuItem::new(l("Open File on This Side…", "在这一侧打开文件…"), |app| app.choose_compared_file()),
            MenuItem::new(l("Swap Sides", "交换两侧"), |app| app.swap_texts()),
            MenuItem::new(l("Clear Both Sides", "清空两侧"), |app| app.clear_texts()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::{belongs, commands};
    use crate::app::settings::Settings;
    use crate::input::{Key, Modifiers};
    use crate::platform::Program;
    use crate::text_field::Clipboard;

    const CTRL_SHIFT: Modifiers = Modifiers { ctrl: true, shift: true, ..Modifiers::NONE };

    /// The window as it opens, its settings in a folder of the test's own.
    fn window(dir: &tempfile::TempDir) -> App {
        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.open_text_comparison(Vec::new());
        app
    }

    /// The same window with files named, as "Compare These Two Files" opens it.
    fn window_of(dir: &tempfile::TempDir, files: &[&PathBuf]) -> App {
        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.open_text_comparison(files.iter().map(|f| f.to_path_buf()).collect());
        app
    }

    fn write(dir: &tempfile::TempDir, name: &str, text: &str) -> PathBuf {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    /// Hands the viewer what the canvas noted, as a frame does.
    fn frame(app: &mut App) {
        let actions = app.viewer.canvas.take_actions();
        let mut size = 13.0;
        app.viewer.handle_canvas_actions(actions, &mut size);
    }

    /// What would be on the clipboard: typing takes no line breaks, pasting does.
    struct Pasted(String);

    impl Clipboard for Pasted {
        fn get(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
        fn set(&mut self, _: &str) {}
    }

    fn paste_into(app: &mut App, side: Side, text: &str) {
        app.viewer.canvas.take_side(side);
        app.viewer.canvas.paste(&mut Pasted(text.into()));
        frame(app);
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in 0..1500 {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out");
    }

    /// Waits for the diff the last edit asked for.
    fn compared(app: &mut App) {
        let before = app.viewer.diff_revision;
        settle(app, |a| a.viewer.diff_revision > before);
    }

    /// The differences: where on each side, and how many lines.
    fn differences(app: &App) -> Vec<(usize, usize, usize, usize)> {
        app.viewer.document().unwrap().hunks().iter().map(|h| (h.left_start, h.left_count, h.right_start, h.right_count)).collect()
    }

    fn text(app: &App, side: Side) -> String {
        app.viewer.document().unwrap().buffer(side).lines().join("\n")
    }

    fn titles(app: &App) -> (String, String) {
        let doc = app.viewer.document().unwrap();
        (doc.left_title.clone(), doc.right_title.clone())
    }

    fn usual() -> (String, String) {
        (text_comparison::default_title(Side::Left), text_comparison::default_title(Side::Right))
    }

    #[test]
    fn typing_on_either_side_compares_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = window(&dir);
        assert!(app.compares_texts() && !app.is_main_window() && app.projects.is_empty());
        assert_eq!(titles(&app), usual());
        paste_into(&mut app, Side::Left, "one\ntwo red apples\nthree");
        // Nothing to compare with yet, and so nothing marked.
        std::thread::sleep(Duration::from_millis(250));
        app.tick();
        assert_eq!((differences(&app), app.viewer.diff_revision), (vec![], 0));
        paste_into(&mut app, Side::Right, "one\ntwo green apples\nthree");
        compared(&mut app);
        assert_eq!(differences(&app), [(1, 1, 1, 1)]);
        let changed = app.viewer.document().unwrap().hunks()[0].clone();
        let words = [changed.left_inline, changed.right_inline].map(|side| side.concat().iter().map(|r| (r.start, r.end)).collect::<Vec<_>>());
        assert_eq!(words, [[(4, 7)], [(4, 9)]], "the words that differ");
        // The left side is typed into the same way.
        app.viewer.canvas.take_side(Side::Left);
        app.viewer.canvas.place_caret(0, 0);
        paste_into(&mut app, Side::Left, "zero\n");
        compared(&mut app);
        assert_eq!(differences(&app), [(0, 1, 0, 0), (2, 1, 1, 1)]);
        // Each side takes back its own typing.
        app.viewer.canvas.undo();
        frame(&mut app);
        compared(&mut app);
        assert_eq!((text(&app, Side::Left).as_str(), text(&app, Side::Right).as_str()), ("one\ntwo red apples\nthree", "one\ntwo green apples\nthree"));
        assert_eq!(differences(&app), [(1, 1, 1, 1)]);
        // Nothing is kept to be saved or asked about.
        assert!(app.viewer.save_edits() && app.viewer.request.is_none());
    }

    #[test]
    fn an_answer_about_text_typed_over_since_is_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = window(&dir);
        paste_into(&mut app, Side::Left, "a\nb");
        paste_into(&mut app, Side::Right, "a\nc");
        // Asked, and typed into before the answer is in.
        app.viewer.rediff_texts();
        app.viewer.canvas.commit_text("d");
        let (before, seen) = (app.viewer.diff_revision, app.viewer.diff_generation);
        std::thread::sleep(Duration::from_millis(300));
        app.viewer.diff_at = None;
        app.tick();
        assert_eq!((app.viewer.diff_revision, app.viewer.diff_generation), (before, seen), "the late answer");
        frame(&mut app);
        compared(&mut app);
        assert_eq!((text(&app, Side::Right).as_str(), differences(&app)), ("a\ncd", vec![(1, 1, 1, 1)]));
    }

    #[test]
    fn a_side_emptied_has_nothing_marked_and_the_same_text_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = window(&dir);
        paste_into(&mut app, Side::Left, "same\ntext");
        paste_into(&mut app, Side::Right, "same\ntext");
        compared(&mut app);
        assert_eq!(differences(&app), []);
        assert!(app.viewer.document().unwrap().note.is_some());
        app.viewer.step_difference(1);
        app.drain_events();
        assert_eq!(app.toast.as_ref().map(|t| t.text.clone()), app.viewer.document().unwrap().note.clone());
        paste_into(&mut app, Side::Right, " here");
        compared(&mut app);
        assert_eq!((differences(&app).len(), app.viewer.document().unwrap().note.clone()), (1, None));
        app.viewer.canvas.select_all();
        paste_into(&mut app, Side::Right, "x");
        app.viewer.canvas.undo();
        app.viewer.canvas.undo();
        app.viewer.canvas.undo();
        frame(&mut app);
        assert_eq!((text(&app, Side::Right), differences(&app)), (String::new(), vec![]));
    }

    #[test]
    fn swapping_and_clearing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = window(&dir);
        app.clear_texts();
        assert!(app.toast.is_none(), "nothing to clear");
        paste_into(&mut app, Side::Left, "one\ntwo");
        paste_into(&mut app, Side::Right, "one\ntwo\nthree");
        compared(&mut app);
        assert_eq!(differences(&app), [(2, 0, 2, 1)]);
        app.swap_texts();
        // At once, before the diff is worked out again.
        assert_eq!((text(&app, Side::Left).as_str(), text(&app, Side::Right).as_str()), ("one\ntwo\nthree", "one\ntwo"));
        assert_eq!(differences(&app), [(2, 1, 2, 0)]);
        assert_eq!(app.viewer.canvas.edit_side(), Side::Left, "the caret goes with its text");
        compared(&mut app);
        assert_eq!(differences(&app), [(2, 1, 2, 0)]);

        app.clear_texts();
        assert_eq!((text(&app, Side::Left).as_str(), text(&app, Side::Right).as_str(), differences(&app)), ("", "", vec![]));
        assert_eq!(app.viewer.canvas.document().map(|doc| doc.left.max_columns()), Some(0), "nothing to scroll sideways to");
        assert_eq!(app.viewer.canvas.edit_side(), Side::Left);
        // The toast brings both back.
        let undo = app.toast.take().and_then(|t| t.action).expect("Undo").handler;
        undo(&mut app);
        assert_eq!((text(&app, Side::Left).as_str(), text(&app, Side::Right).as_str()), ("one\ntwo\nthree", "one\ntwo"));
        compared(&mut app);
        assert_eq!(differences(&app), [(2, 1, 2, 0)]);
    }

    #[test]
    fn a_dropped_file_fills_a_side() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let old = write("Cart.kt", b"class Cart\r\nval a = 1\r\n");
        let new = write("Order.kt", b"class Cart\nval a = 2\n");
        let picture = write("logo.png", b"\x89PNG\r\n\x1a\n\0\0\0");
        let mut app = window(&dir);
        paste_into(&mut app, Side::Right, "typed");
        // Two together fill both sides, in their order.
        app.drop_texts(vec![old.clone(), new], Point::new(0.0, 0.0));
        settle(&mut app, |a| titles(a) == ("Cart.kt".into(), "Order.kt".into()));
        compared(&mut app);
        assert_eq!(text(&app, Side::Left), "class Cart\nval a = 1\n");
        assert_eq!(differences(&app), [(1, 1, 1, 1)], "not the line endings");
        assert!(!app.viewer.document().unwrap().right.spans.iter().all(|s| s.is_empty()), "coloured as its name says");
        // Something that is no text says so, and leaves the side as it was.
        app.read_texts(vec![(Side::Left, picture)]);
        settle(&mut app, |a| a.toast.is_some());
        assert_eq!(text(&app, Side::Left), "class Cart\nval a = 1\n");
        // Swapped, the names go along; taken back, the side has its usual title.
        app.swap_texts();
        assert_eq!(titles(&app), ("Order.kt".into(), "Cart.kt".into()));
        app.viewer.canvas.take_side(Side::Left);
        app.viewer.canvas.undo();
        frame(&mut app);
        assert_eq!((text(&app, Side::Left).as_str(), titles(&app)), ("typed", (usual().0, "Cart.kt".into())));
        assert_eq!(std::fs::read(&old).unwrap(), b"class Cart\r\nval a = 1\r\n", "nothing is written");
    }

    /// Two files (#174): the settings of two projects, say, whose names are the same.
    #[test]
    fn two_files_are_shown_from_their_first_difference() {
        let dir = tempfile::tempdir().unwrap();
        let lines = |port: usize| (0..40).map(|i| if i == 30 { format!("port: {port}\n") } else { format!("key{i}: {i}\n") }).collect::<String>();
        let old = write(&dir, "harbor/config/app.yml", &lines(8080));
        let new = write(&dir, "lantern/config/app.yml", &lines(9090));
        let mut app = window_of(&dir, &[&old, &new]);
        assert_eq!(app.text_comparison_title(), l("Compare Text", "比较文本"), "until they are read");
        compared(&mut app);
        let named = |project: &str| [project, "config", "app.yml"].iter().collect::<PathBuf>().to_string_lossy().into_owned();
        assert_eq!(titles(&app), (named("harbor"), named("lantern")));
        assert_eq!(app.text_comparison_title(), format!("{} ↔ {}", named("harbor"), named("lantern")));
        assert!(app.viewer.compares_files());
        assert_eq!((differences(&app), app.viewer.focused_hunk()), (vec![(30, 1, 30, 1)], Some(0)));
        // Changed here, the side says that nothing of it is saved; taken back, it does not.
        paste_into(&mut app, Side::Right, "# note\n");
        let title = titles(&app).1;
        assert!(title.starts_with(&named("lantern")) && title.len() > named("lantern").len(), "{title}");
        assert_eq!(app.text_comparison_title(), format!("{} ↔ {}", named("harbor"), named("lantern")));
        app.viewer.canvas.undo();
        frame(&mut app);
        assert_eq!(titles(&app).1, named("lantern"));
        assert_eq!(std::fs::read_to_string(&new).unwrap(), lines(9090), "nothing is written");
        // Named as they are on the sides they are on.
        app.swap_texts();
        assert_eq!(titles(&app), (named("lantern"), named("harbor")));
    }

    /// Edited in an editor beside the window, a file is read again on the way back.
    #[test]
    fn a_file_written_meanwhile_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (write(&dir, "old.yml", "a: 1\nb: 2\n"), write(&dir, "new.yml", "a: 1\nb: 3\n"));
        let mut app = window_of(&dir, &[&old, &new]);
        compared(&mut app);
        assert_eq!(differences(&app), [(1, 1, 1, 1)]);
        app.viewer.canvas.take_side(Side::Left);
        app.viewer.canvas.place_caret(1, 2);
        // Nothing was written: nothing is read.
        let revision = app.viewer.diff_revision;
        app.read_written_texts();
        std::thread::sleep(Duration::from_millis(200));
        app.tick();
        assert_eq!((app.viewer.diff_revision, titles(&app)), (revision, ("old.yml".into(), "new.yml".into())));

        write(&dir, "new.yml", "a: 1\nb: 2\nc: 30\n");
        app.read_written_texts();
        settle(&mut app, |a| text(a, Side::Right) == "a: 1\nb: 2\nc: 30\n");
        compared(&mut app);
        assert_eq!(differences(&app), [(2, 0, 2, 1)]);
        assert_eq!(titles(&app), ("old.yml".into(), "new.yml".into()), "as it is on disk");
        assert_eq!(app.viewer.canvas.edit_side(), Side::Left);
        assert_eq!(app.viewer.canvas.edit_selection().map(|s| (s.head.row, s.head.column)), Some((1, 2)), "the caret stays");

        // Changed here, it stays as it was made; the other side still follows its file.
        paste_into(&mut app, Side::Right, "# mine\n");
        let mine = text(&app, Side::Right);
        write(&dir, "new.yml", "written over");
        write(&dir, "old.yml", "a: 100\n");
        app.read_written_texts();
        settle(&mut app, |a| text(a, Side::Left) == "a: 100\n");
        assert_eq!(text(&app, Side::Right), mine);
        // Gone, the last text of it stays.
        std::fs::remove_file(&old).unwrap();
        app.read_written_texts();
        std::thread::sleep(Duration::from_millis(200));
        app.tick();
        assert_eq!(text(&app, Side::Left), "a: 100\n");
        assert!(app.toast.is_none());
    }

    #[test]
    fn files_that_only_end_their_lines_otherwise_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let (unix, dos) = (write(&dir, "unix.txt", "one\ntwo\n"), write(&dir, "dos.txt", "one\r\ntwo\r\n"));
        let mut app = window_of(&dir, &[&unix, &dos]);
        compared(&mut app);
        let doc = app.viewer.document().unwrap();
        assert_eq!((doc.hunks().len(), doc.note.clone()), (0, Some(crate::core::diff::only_bytes_differ())));
        assert_eq!(doc.titles(|| None), ("unix.txt · LF".into(), "dos.txt · CRLF".into()));
        // An empty file is a file: what the other has is all new, and it goes by its name.
        let empty = write(&dir, "empty.txt", "");
        let mut app = window_of(&dir, &[&empty, &unix]);
        compared(&mut app);
        assert_eq!((differences(&app), titles(&app)), (vec![(0, 0, 0, 2)], ("empty.txt".into(), "unix.txt".into())));
        // Two texts that happen to have a file on one side are compared as before.
        app.viewer.canvas.take_side(Side::Right);
        app.viewer.canvas.undo();
        frame(&mut app);
        assert!(!app.viewer.compares_files() && titles(&app) == ("empty.txt".into(), usual().1));
    }

    /// File > Compare Files: both picked at once, or one after the other.
    #[test]
    fn files_are_picked_together_or_one_by_one() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (write(&dir, "a/old.yml", "a: 1\n"), write(&dir, "b/new.yml", "a: 2\n"));
        let mut main = App::new(Settings::load(&dir.path().join("settings.ini")));
        fn pick(app: &mut App, files: &[&PathBuf]) -> (Option<PathBuf>, bool) {
            let Some(PlatformRequest::PickFiles { folder, several, then, .. }) = app.requests.pop() else { panic!("no picker") };
            then(app, files.iter().map(|f| f.to_path_buf()).collect());
            (folder, several)
        }
        let command = |app: &App| commands(app).into_iter().find(|c| c.id == "file.compareFiles").unwrap();
        (command(&main).action)(&mut main);
        assert_eq!(pick(&mut main, &[&old, &new]), (None, true));
        assert!(matches!(main.requests.pop(), Some(PlatformRequest::NewTextComparison(files)) if files == [old.clone(), new.clone()]));
        // One first: the next is asked for from where that one is.
        main.present_file_comparison();
        pick(&mut main, &[&old]);
        assert_eq!(pick(&mut main, &[&new]), (Some(dir.path().join("a")), false));
        assert!(matches!(main.requests.pop(), Some(PlatformRequest::NewTextComparison(files)) if files == [old.clone(), new.clone()]));
        // Three can't be.
        main.present_file_comparison();
        pick(&mut main, &[&old, &new, &old]);
        assert!(main.requests.is_empty() && main.toast.is_some());
        // An empty comparison window takes them itself.
        let mut app = window(&dir);
        app.compare_files(old.clone(), new.clone());
        compared(&mut app);
        assert!(app.requests.is_empty() && app.viewer.compares_files());
        app.compare_files(new.clone(), old.clone());
        assert!(matches!(app.requests.pop(), Some(PlatformRequest::NewTextComparison(files)) if files == [new.clone(), old.clone()]));
        // The menu's Open File: into the side typed into.
        app.viewer.canvas.take_side(Side::Right);
        app.choose_compared_file();
        assert_eq!(pick(&mut app, &[&old]), (Some(dir.path().join("a")), false));
        settle(&mut app, |a| text(a, Side::Right) == "a: 1\n");
    }

    /// Two rows picked in the file tree: two files, or two folders, that are there and on this computer.
    #[test]
    fn two_rows_of_the_tree_are_compared() {
        use crate::app::file_tree::{rows, FileTreeIndex};
        use crate::core::git::FileChange;
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        let here = app.install(dir.path().join("shop"));
        let there = app.install(PathBuf::from("ssh://build@example.com/srv/shop"));
        let index = FileTreeIndex::new(["dev/a.yml", "prod/a.yml", "gone.yml", "one.yml", "two.yml"].map(String::from).to_vec(), Vec::new(), None);
        let listed = rows(&index, &Default::default(), &[FileChange::new("gone.yml", None, ChangeKind::Deleted)]);
        let picked = |paths: &[&str]| listed.iter().filter(|r| paths.contains(&r.path.as_str())).cloned().collect::<Vec<_>>();
        assert_eq!(picked(&["dev", "prod", "gone.yml", "one.yml", "two.yml"]).len(), 5);
        let mut asked = |id, paths: &[&str]| {
            let item = app.compare_rows_item(id, &picked(paths))?;
            (item.action.unwrap())(&mut app);
            app.requests.pop()
        };
        let at = |path: &str| dir.path().join("shop").join(path);
        // The upper one goes on the left.
        assert!(matches!(asked(here, &["two.yml", "one.yml"]), Some(PlatformRequest::NewTextComparison(files)) if files == [at("one.yml"), at("two.yml")]));
        assert!(matches!(asked(here, &["dev", "prod"]), Some(PlatformRequest::NewFolderComparison(folders)) if folders == [at("dev"), at("prod")]));
        for paths in [&["dev", "one.yml"][..], &["gone.yml", "one.yml"], &["one.yml"], &["gone.yml", "one.yml", "two.yml"]] {
            assert!(asked(here, paths).is_none(), "{paths:?}");
        }
        assert!(asked(there, &["one.yml", "two.yml"]).is_none(), "the window reads this computer's disk");
    }

    #[test]
    fn whitespace_and_going_round_the_differences() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = window(&dir);
        paste_into(&mut app, Side::Left, "a  b\nsame\nold\nsame\nlast 1");
        paste_into(&mut app, Side::Right, "a b\nsame\nnew\nsame\nlast 2");
        compared(&mut app);
        assert_eq!(differences(&app).len(), 3);
        app.toggle_whitespace();
        compared(&mut app);
        assert_eq!(differences(&app), [(2, 1, 2, 1), (4, 1, 4, 1)]);
        app.viewer.focus(1, false);
        app.viewer.step_difference(1);
        app.drain_events();
        assert_eq!(app.viewer.focused_hunk(), Some(1), "the first press only says so");
        assert!(app.toast.is_some());
        app.viewer.step_difference(1);
        assert_eq!(app.viewer.focused_hunk(), Some(0));
        app.viewer.step_difference(-1);
        app.viewer.step_difference(-1);
        assert_eq!(app.viewer.focused_hunk(), Some(1));
    }

    #[test]
    fn the_command_opens_a_window_and_the_window_has_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut main = App::new(Settings::load(&dir.path().join("settings.ini")));
        let find = |app: &App| commands(app).into_iter().find(|c| c.id == "file.compareText").unwrap();
        let command = find(&main);
        assert!(command.matches(Key::Char('d'), CTRL_SHIFT));
        let list = commands(&main);
        assert_eq!(list.iter().filter(|c| !c.in_terminal && c.matches(Key::Char('d'), CTRL_SHIFT)).count(), 1, "nobody else's key");
        (command.action)(&mut main);
        assert!(matches!(main.requests.last(), Some(PlatformRequest::NewTextComparison(files)) if files.is_empty()));
        // Changed like any other (#74).
        main.settings.shortcuts.push(("file.compareText".into(), "F9".into()));
        assert_eq!(find(&main).shortcut_label(), "F9");

        let app = window(&dir);
        for id in COMMANDS {
            assert!(list.iter().any(|c| c.id == id), "{id} is a command");
            assert!(belongs(&app, id) && belongs(&main, id));
        }
        for id in ["git.commit", "project.add", "nav.everywhere", "term.new", "view.changes"] {
            assert!(!belongs(&app, id) && belongs(&main, id), "{id}");
        }
        assert_eq!(app.window_placement(), None, "the main window's place stays the main window's");
        assert!(!app.language_needs_restart());
    }
}
