//! Compare Text (#135): two texts pasted, typed or dropped in, and what differs between them, in a window of its own.
//! Both sides are edited as a file is, and the diff follows; none of it is in a repository or written to a file. The
//! window is DiffCode started again, as a folder's window is (#27), with no project in it.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::viewer::{Viewer, ViewerEvent};
use super::{ids, App, ClipboardCommand, MenuItem, PlatformRequest};
use crate::canvas::Mode;
use crate::core::diff::Side;
use crate::core::git;
use crate::core::lang::l;
use crate::core::text_comparison::{self, FileText};
use crate::geom::Point;

/// Starts DiffCode as such a window.
pub const ARGUMENT: &str = "--compare-text";

/// The commands that do something in the window; the rest are for projects and stay out of its way.
pub const COMMANDS: [&str; 23] = [
    "file.compareText",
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
    /// The file each side was read from, and how many steps there were to undo once it was: taken back, the side goes
    /// by its usual title again.
    names: [Option<(String, usize)>; 2],
    ignore_whitespace: bool,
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
        let depth = [Side::Left, Side::Right].map(|side| self.canvas.text_editor(side).map_or(0, |e| e.undo_depth()));
        if let Some(texts) = self.texts.as_mut() {
            for (name, depth) in texts.names.iter_mut().zip(depth) {
                if name.as_ref().is_some_and(|(_, read)| depth < *read) {
                    *name = None;
                }
            }
        }
        self.name_texts();
        self.schedule_diff();
    }

    fn name_texts(&mut self) {
        let (Some(texts), Some(doc)) = (&self.texts, self.canvas.document_mut()) else { return };
        let title = |side: Side| match &texts.names[side as usize] {
            Some((name, _)) if !doc.buffer(side).is_blank() => name.clone(),
            _ => text_comparison::default_title(side),
        };
        (doc.left_title, doc.right_title) = (title(Side::Left), title(Side::Right));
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
        let versions = self.text_versions();
        self.diff_generation += 1;
        let generation = self.diff_generation;
        self.jobs.spawn(
            move || text_comparison::compare(&left, &right, ignore_whitespace),
            move |viewer: &mut Viewer, found| {
                if viewer.diff_generation != generation || viewer.text_versions() != versions {
                    return;
                }
                let Some((hunks, note)) = found else { return };
                viewer.canvas.replace_hunks(hunks);
                if let Some(doc) = viewer.canvas.document_mut() {
                    doc.note = note;
                }
                viewer.diff_revision += 1;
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
        let mut depth = 0;
        if let Some(editor) = self.canvas.text_editor_mut(side) {
            editor.language = Some(file.language);
            depth = editor.undo_depth();
        }
        if let Some(texts) = self.texts.as_mut() {
            texts.names[side as usize] = Some((file.name, depth));
        }
        self.texts_edited();
    }

    /// Exchanges the two sides; again puts them back.
    pub fn swap_texts(&mut self) {
        let Some(texts) = self.texts.as_mut() else { return };
        texts.names.swap(0, 1);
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
            cleared.1 = std::mem::take(&mut texts.names);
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
                    texts.names[side as usize] = cleared.1[side as usize].take();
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
pub struct Cleared(Vec<(u64, u64)>, [Option<(String, usize)>; 2]);

impl App {
    /// File > Compare Text: two texts of the user's own compared, in a new window.
    pub fn present_text_comparison(&mut self) {
        self.requests.push(PlatformRequest::NewTextComparison);
    }

    /// Makes this window one that compares two texts. It has no projects, and leaves the project list, the main
    /// window's place and update checks to the main window.
    pub fn open_text_comparison(&mut self) {
        self.settings.single_repository = true;
        self.viewer.compare_texts(self.settings.ignore_whitespace);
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
            [one] => self.read_text(on, one.clone()),
            [first, second, ..] => {
                self.read_text(Side::Left, first.clone());
                self.read_text(Side::Right, second.clone());
            }
        }
    }

    pub fn read_text(&mut self, side: Side, path: PathBuf) {
        self.jobs.spawn(
            move || text_comparison::read(&path),
            move |app: &mut App, read| match read {
                Ok(file) => {
                    app.viewer.put_text(side, file);
                    app.focus_request = Some(ids::canvas());
                }
                Err(reason) => app.show_toast(reason),
            },
        );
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
        app.open_text_comparison();
        app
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
        for _ in 0..500 {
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
        app.read_text(Side::Left, picture);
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
        assert!(matches!(main.requests.last(), Some(PlatformRequest::NewTextComparison)));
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
