//! A file in conflict in three panes (#178), as the app has it: what the panes are called, and the switch between three and
//! two. What the viewer does with them is in `viewer.rs`, how they look in `canvas/three_panes.rs`.

use super::App;
use crate::core::lang::l;
use crate::core::lf;
use crate::layout::Region;

impl App {
    /// The names of the three panes: the sides as git's marker lines call them, HEAD with the branch it is on.
    pub fn merge_titles(&self) -> Option<[String; 3]> {
        let (ours, theirs) = &self.viewer.three_way()?.names;
        let project = self.viewer.request.as_ref().and_then(|request| self.projects.iter().find(|p| p.url == request.root));
        let ours = match project.and_then(|p| p.status.branch.as_ref()) {
            Some(branch) if ours.is_empty() || ours == "HEAD" => format!("HEAD · {branch}"),
            _ if ours.is_empty() => "HEAD".to_string(),
            _ => ours.clone(),
        };
        let theirs = if theirs.is_empty() { l("Incoming", "传入") } else { lf!("Incoming · {theirs}", "传入 · {theirs}") };
        Some([ours, l("Result · editable", "合并结果 · 可编辑"), theirs])
    }

    /// The switch over a file in conflict was set to three panes or two. Three need room: where the viewer is narrow, it takes
    /// the window, as Ctrl+Shift+F12 does.
    pub fn show_three_panes(&mut self, on: bool) {
        if on && !self.viewer.fits_three_panes() && self.shown_regions() != [Region::Viewer] {
            self.show_alone(Region::Viewer);
            let keys = self.shortcut_label("view.maximize");
            if !keys.is_empty() {
                self.show_toast(lf!("The viewer has the window now · {keys} brings the rest back", "已让查看器占满窗口 · 按 {keys} 恢复"));
            }
        }
        self.settings.three_pane_merge = on;
        self.settings.save();
        self.viewer.set_three_panes(on);
    }
}

/// How a file in conflict opens, and what its buttons, typing and undo do to the result and to the file. The same cases as in
/// `ThreePaneTests.swift`.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::change_tree::ChangeRow;
    use crate::app::ids;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::core::diff::{self, DiffRequest, Hunk, Side, Source};
    use crate::core::git::{self, ChangeKind};
    use crate::core::remote::{ConflictChoice, ConflictSide};
    use crate::core::text_editing::{TextPosition, MAX_LINE_BYTES};
    use crate::core::three_way::Answer;
    use crate::core::three_way_text::{self, Look};
    use crate::geom::{Point, Rect, Size};
    use crate::input::{Event, Key, Modifiers, MouseButton};
    use crate::ui::{Ui, UiState};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const OURS: ConflictSide = ConflictSide::Ours;
    const THEIRS: ConflictSide = ConflictSide::Theirs;

    /// A repository stopped in a merge, and the app with it open.
    struct Merge {
        app: App,
        root: PathBuf,
        width: f32,
        state: UiState,
        _dir: tempfile::TempDir,
    }

    struct Board(String);

    impl crate::text_field::Clipboard for Board {
        fn get(&mut self) -> Option<String> {
            Some(self.0.clone())
        }
        fn set(&mut self, text: &str) {
            self.0 = text.to_string();
        }
    }

    fn git(root: &Path, args: &[&str]) -> Option<String> {
        git::cmd(root, args.iter().copied()).run().ok().map(|output| String::from_utf8_lossy(&output).into_owned())
    }

    /// Stopped at the conflicts of `story.txt`, whose three versions are given; `also` are other files of the same.
    fn merge(base: Option<&str>, ours: &str, theirs: &str, also: &[&str]) -> Option<Merge> {
        merge_with("false", base, ours, theirs, also)
    }

    /// The same with git's `core.autocrlf` as given.
    fn merge_with(autocrlf: &str, base: Option<&str>, ours: &str, theirs: &str, also: &[&str]) -> Option<Merge> {
        merge_beside(&[], autocrlf, base, ours, theirs, also)
    }

    /// The same with files beside it that both sides have.
    fn merge_beside(beside: &[(&str, &str)], autocrlf: &str, base: Option<&str>, ours: &str, theirs: &str, also: &[&str]) -> Option<Merge> {
        if !git::is_available() {
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let run = |args: &[&str]| assert!(git(&root, args).is_some(), "{args:?}");
        let commit = |text: Option<&str>, message: &str| {
            for path in ["story.txt"].iter().chain(also).filter(|_| text.is_some()) {
                std::fs::write(root.join(path), text.unwrap()).unwrap();
            }
            run(&["add", "-A"]);
            run(&["commit", "-q", "--allow-empty", "-m", message]);
        };
        run(&["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Test Author"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("merge.conflictStyle", "merge"),
            ("core.autocrlf", autocrlf),
        ] {
            run(&["config", key, value]);
        }
        for (path, text) in beside {
            std::fs::write(root.join(path), text).unwrap();
        }
        commit(base, "Start");
        run(&["checkout", "-q", "-b", "other"]);
        commit(Some(theirs), "Theirs");
        run(&["checkout", "-q", "main"]);
        commit(Some(ours), "Ours");
        assert!(git(&root, &["merge", "-q", "other"]).is_none(), "it stops at the conflicts");

        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.projects = vec![Project::new(1, root.clone())];
        app.next_project_id = 2;
        app.selected = Some(1);
        Some(Merge { app, root, width: 900.0, state: UiState::default(), _dir: dir })
    }

    /// Twenty lines, some of them others.
    fn changed(lines: &[(usize, &[&str])]) -> Vec<String> {
        let line = |n: usize| match lines.iter().find(|(at, _)| *at == n) {
            Some((_, new)) => new.iter().map(|s| s.to_string()).collect(),
            None => vec![format!("line {n}")],
        };
        (1..=20).flat_map(line).collect()
    }

    /// Two conflicts and a change of either side between them.
    fn ours() -> Vec<String> {
        changed(&[(3, &["three of ours"]), (8, &["eight of ours"]), (17, &[])])
    }

    fn theirs() -> Vec<String> {
        changed(&[(3, &["three of theirs", "and more"]), (12, &["line 12", "twelve and a half"]), (17, &["seventeen of theirs"])])
    }

    /// The result, with the lines that stand where the conflicts are.
    fn resolved(first: &[&str], second: &[&str]) -> Vec<String> {
        changed(&[(3, first), (8, &["eight of ours"]), (12, &["line 12", "twelve and a half"]), (17, second)])
    }

    /// What the result reads while both are open: the lines the two started from.
    fn unresolved() -> Vec<String> {
        resolved(&["line 3"], &["line 17"])
    }

    const SECOND_OPEN: &[&str] = &["<<<<<<< HEAD", "=======", "seventeen of theirs", ">>>>>>> other"];

    fn text(lines: &[String]) -> String {
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    fn at_two(also: &[&str]) -> Option<Merge> {
        merge(Some(&text(&changed(&[]))), &text(&ours()), &text(&theirs()), also)
    }

    impl Merge {
        /// The repository as the window opens it, at a file in conflict.
        fn open(&mut self) {
            self.app.viewer.text_width = self.width;
            self.settle("in conflict", |app| app.viewer.request.as_ref().is_some_and(|r| r.kind == Some(ChangeKind::Conflicted)));
        }

        /// Waits until the files are listed and the one on screen is read, and `done`.
        fn settle(&mut self, what: &str, done: impl Fn(&App) -> bool) {
            self.app.projects[0].refresh();
            for _ in crate::patience() {
                self.app.tick();
                self.app.drain_events();
                if !self.app.projects[0].is_refreshing && !self.app.is_applying_edit {
                    self.app.sync_viewer();
                    if !self.app.viewer.is_loading && self.app.viewer.document().is_some() {
                        self.frame();
                        if done(&self.app) {
                            return;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("{what}: {:?}, {} conflicts", self.app.viewer.request, self.app.viewer.conflict_count);
        }

        /// A frame of the window, as far as the text is concerned.
        fn frame(&mut self) {
            self.event(None);
        }

        /// The same with something that happens to the text, which has the keyboard.
        fn event(&mut self, event: Option<Event>) {
            if let Some(event) = &event {
                self.state.observe(event);
            }
            let theme = crate::theme::Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
            let size = Size::new(self.width, 500.0);
            let mut painter = crate::markdown::export::NoPainter;
            let mut ui = Ui::begin(&mut self.state, &mut painter, &crate::markdown::layout::tests::FakeBackend, &theme, event, size);
            ui.focus(ids::canvas());
            self.app.viewer.text_width = self.width;
            self.app.viewer.canvas.handle_input(&mut ui, &mut Board(String::new()));
            let actions = self.app.viewer.canvas.show(&mut ui, ids::canvas(), Rect::new(0.0, 0.0, size.w, size.h), true);
            ui.finish();
            self.app.viewer.handle_canvas_actions(actions, &mut 13.0);
        }

        /// What was done to the text by hand is told to the viewer, as the window does.
        fn told(&mut self) {
            let actions = self.app.viewer.canvas.take_actions();
            self.app.viewer.handle_canvas_actions(actions, &mut 13.0);
        }

        fn answer(&mut self, index: usize, side: ConflictSide, take: bool) {
            self.app.viewer.answer_conflict(index, side, take);
            self.told();
        }

        fn answer_open(&mut self, side: ConflictSide) {
            self.app.viewer.answer_open_conflicts(side);
            self.told();
        }

        /// Typed, or with a line break in it pasted.
        fn type_at(&mut self, line: usize, column: usize, text: &str) {
            let canvas = &mut self.app.viewer.canvas;
            canvas.place_caret(line, column);
            if text.contains('\n') {
                canvas.paste(&mut Board(text.to_string()));
            } else {
                canvas.commit_text(text);
            }
            self.told();
        }

        /// What an input method shows so far; nothing ends it.
        fn compose(&mut self, text: &str) {
            self.event(Some(Event::Preedit { text: text.to_string(), caret: (!text.is_empty()).then_some(text.len()) }));
        }

        /// Deletes all there is.
        fn empty(&mut self) {
            self.app.viewer.canvas.select_all();
            self.event(Some(Event::Key { key: Key::Backspace, mods: Modifiers::NONE, repeat: false }));
            assert_eq!(self.result(), [""]);
        }

        /// The comparison that follows a change, as after a pause in the typing.
        fn compare(&mut self) {
            let three = self.app.viewer.three_way().unwrap();
            let changes = three_way_text::changes(&three.versions, &self.result(), three.merge(), &self.root).unwrap();
            self.app.viewer.canvas.place_changes(changes);
        }

        fn undo(&mut self) {
            self.app.viewer.canvas.undo();
            self.told();
        }

        fn redo(&mut self) {
            self.app.viewer.canvas.redo();
            self.told();
        }

        fn step(&mut self, delta: i32) -> usize {
            self.app.viewer.step_difference(delta);
            self.told();
            self.app.drain_events();
            self.caret().row
        }

        /// Picks a file in the list, as a click does.
        fn pick(&mut self, path: &str) {
            self.app.projects[0].selected_change_id = Some(ChangeRow::file_id(path));
            self.app.projects[0].selected_change_ids = [ChangeRow::file_id(path)].into_iter().collect();
            self.app.change_selection_changed(1);
            let path = path.to_string();
            self.settle("another file", |app| app.viewer.request.as_ref().is_some_and(|r| r.path == path));
        }

        fn caret(&self) -> TextPosition {
            self.app.viewer.canvas.edit_selection().expect("a caret").head
        }

        fn story(&self) -> PathBuf {
            self.root.join("story.txt")
        }

        fn file(&self) -> String {
            std::fs::read_to_string(self.story()).unwrap()
        }

        fn result(&self) -> Vec<String> {
            self.app.viewer.document().unwrap().right.lines().to_vec()
        }

        fn left(&self) -> usize {
            self.app.viewer.conflict_count
        }

        fn conflict_rows(&self) -> Vec<std::ops::Range<usize>> {
            self.app.viewer.three_way().unwrap().merge().conflicts.iter().map(|c| c.rows.clone()).collect()
        }

        fn answer_of(&self, index: usize, side: ConflictSide) -> Answer {
            self.app.viewer.three_way().unwrap().merge().conflicts[index].answer(side)
        }
    }

    // MARK: Opening

    #[test]
    fn a_file_in_conflict_opens_in_three_panes() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let viewer = &m.app.viewer;
        let (doc, three) = (viewer.document().unwrap(), viewer.three_way().unwrap());
        assert_eq!(doc.left.lines(), ours());
        assert_eq!(doc.right.lines(), unresolved(), "the conflicts as the common ancestor has them, without git's markers");
        assert_eq!(doc.incoming.as_ref().unwrap().right.lines(), theirs());
        assert_eq!(three.names, ("HEAD".to_string(), "other".to_string()));
        assert_eq!(m.conflict_rows(), [2..3, 17..18]);
        let bands: Vec<_> = three.bands().iter().map(|b| (b.rows.clone(), b.look)).collect();
        assert_eq!(bands, [(2..3, Look::Conflict), (7..8, Look::Modified), (12..13, Look::Added), (17..18, Look::Conflict)]);
        assert_eq!((viewer.conflict_count, viewer.hunk_count()), (2, 4));
        assert!(viewer.shows_conflicts() && viewer.canvas.conflicts.is_empty());
        assert!(!viewer.can_revert_hunks() && !viewer.canvas.shows_revert_buttons);
        assert!(!viewer.can_annotate() && viewer.change_text(0).is_none() && !viewer.is_dirty);
        assert_eq!(m.caret(), TextPosition::new(2, 0), "ready at the first conflict");
        assert_eq!(m.app.merge_titles().unwrap(), ["HEAD · main".to_string(), l("Result · editable", "合并结果 · 可编辑"), l("Incoming · other", "传入 · other")]);
    }

    /// Two panes where three texts cannot be shown, or typed in.
    #[test]
    fn others_open_in_two() {
        let Some(m) = at_two(&[]) else { return };
        let opens_in_three = |kind: ChangeKind| {
            let request = DiffRequest {
                root: m.root.clone(),
                path: "story.txt".into(),
                old_path: None,
                kind: Some(kind),
                source: Source::Worktree { base: "HEAD".into() },
                ignore_whitespace: false,
                index_version: None,
            };
            diff::load_in_panes(&request, true).three_way.is_some()
        };
        let story = m.file();
        assert!(opens_in_three(ChangeKind::Conflicted));
        assert!(!opens_in_three(ChangeKind::Modified));
        // Too long a line to type in, and bytes that are no text.
        std::fs::write(m.story(), format!("{story}{}\n", "x".repeat(MAX_LINE_BYTES + 1))).unwrap();
        assert!(!opens_in_three(ChangeKind::Conflicted));
        std::fs::write(m.story(), format!("{story}\0")).unwrap();
        assert!(!opens_in_three(ChangeKind::Conflicted));
        // Added as it is, no version of either side is left to show.
        std::fs::write(m.story(), text(&changed(&[]))).unwrap();
        git(&m.root, &["add", "story.txt"]).unwrap();
        assert!(!opens_in_three(ChangeKind::Conflicted));
        git(&m.root, &["merge", "--abort"]).unwrap();
        git(&m.root, &["rm", "-q", "story.txt"]).unwrap();
        git(&m.root, &["commit", "-q", "-m", "Gone here"]).unwrap();
        assert!(git(&m.root, &["merge", "-q", "other"]).is_none());
        assert!(!opens_in_three(ChangeKind::Conflicted));
    }

    #[test]
    fn two_panes_by_the_setting_and_where_it_is_narrow() {
        let Some(mut m) = at_two(&[]) else { return };
        m.width = 420.0;
        m.open();
        assert!(m.app.viewer.three_way().is_none(), "no room for three");
        assert!(m.app.viewer.offers_three_panes());
        assert_eq!(m.left(), 2);
        // The switch over it: three all the same, the viewer alone in the window.
        m.app.show_three_panes(true);
        assert_eq!(m.app.shown_regions(), [Region::Viewer]);
        m.settle("three", |app| app.viewer.three_way().is_some());
        m.app.toggle_maximize_viewer();
        m.settle("narrow again", |_| true);
        assert!(m.app.viewer.three_way().is_some(), "one on screen stays as it is");
        std::fs::write(m.story(), m.file().replace("line 20", "line 20 by another program")).unwrap();
        m.settle("read again", |app| app.viewer.document().unwrap().right.lines().last().is_some_and(|l| l.ends_with("another program")));
        assert!(m.app.viewer.three_way().is_some(), "and when it is read again");
        // Off, and it is off for the next one, too.
        m.app.show_three_panes(false);
        m.settle("two", |app| app.viewer.three_way().is_none());
        assert!(!m.app.settings.three_pane_merge && m.app.merge_titles().is_none());
        assert_eq!(m.app.viewer.canvas.conflicts.len(), 2, "with the buttons two panes have");
    }

    /// Asked for again while it is still being read, or left for it: until then another file is on screen.
    #[test]
    fn a_file_asked_for_again_while_it_is_read() {
        let Some(mut m) = at_two(&["zebra.txt"]) else { return };
        std::fs::write(m.root.join("another.txt"), "line 1\n").unwrap();
        m.open();
        let ask = |m: &mut Merge, path: &str| {
            m.app.projects[0].selected_change_id = Some(ChangeRow::file_id(path));
            m.app.projects[0].selected_change_ids = [ChangeRow::file_id(path)].into_iter().collect();
            m.app.change_selection_changed(1);
            m.app.sync_viewer();
            assert!(m.app.viewer.is_loading && m.app.viewer.request.as_ref().unwrap().path == path);
        };
        m.pick("another.txt");
        assert!(m.app.viewer.three_way().is_none());
        ask(&mut m, "story.txt");
        m.app.viewer.reload();
        m.pick("story.txt");
        assert!(m.app.viewer.three_way().is_some());

        // The switch was over a file that is left before it was read again: nothing is said over the next one.
        m.app.show_three_panes(false);
        m.settle("two", |app| app.viewer.three_way().is_none());
        m.app.show_three_panes(true);
        assert!(m.app.viewer.is_loading && m.app.toast.is_none());
        ask(&mut m, "another.txt");
        m.pick("another.txt");
        m.app.drain_events();
        assert!(m.app.toast.is_none());
        // One that cannot be shown in three says so.
        m.pick("story.txt");
        m.app.show_three_panes(false);
        m.settle("two again", |app| app.viewer.three_way().is_none());
        std::fs::write(m.story(), format!("{}{}\n", m.file(), "x".repeat(MAX_LINE_BYTES + 1))).unwrap();
        m.app.show_three_panes(true);
        m.settle("told", |app| app.toast.is_some());
        assert!(m.app.viewer.three_way().is_none());
        assert_eq!(m.app.toast.as_ref().unwrap().text, l("This file cannot be shown in three panes", "这个文件没法用三栏显示"));
    }

    // MARK: Deciding

    #[test]
    fn a_side_taken_goes_into_the_result_and_the_file() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let as_merged = m.file();
        m.answer(0, THEIRS, true);
        assert_eq!(m.result(), resolved(&["three of theirs", "and more"], &["line 17"]));
        assert_eq!(m.left(), 1);
        // The one still open keeps git's markers there.
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more"], SECOND_OPEN)));
        assert_eq!(m.caret(), TextPosition::new(2, 0));
        assert!(!m.app.viewer.is_dirty);

        // The other side below it.
        m.answer(0, OURS, true);
        assert_eq!(m.result(), resolved(&["three of theirs", "and more", "three of ours"], &["line 17"]));
        let both = m.file();
        m.answer(0, OURS, true);
        assert_eq!(m.file(), both, "it has no button any more");

        // Our side of the second has no lines: they go.
        m.answer(1, OURS, true);
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more", "three of ours"], &[])));
        assert_eq!(m.left(), 0);
        assert!(m.app.viewer.shows_conflicts(), "Mark as Resolved is still to be clicked");
        let bands = m.app.viewer.three_way().unwrap().bands().iter();
        let settled: Vec<_> = bands.filter(|b| b.look == Look::Settled).map(|b| b.rows.clone()).collect();
        assert_eq!(settled, [2..5, 19..19]);

        // Each is a step Ctrl+Z takes back, in the file as well.
        m.undo();
        assert_eq!(m.left(), 1);
        m.undo();
        assert!(m.app.viewer.three_way().unwrap().merge().conflicts[0].adds_below(OURS));
        m.undo();
        assert_eq!(m.left(), 2);
        assert_eq!(m.result(), unresolved());
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
        m.redo();
        m.redo();
        assert_eq!(m.left(), 1);
        m.app.viewer.save_now();
        assert_eq!(m.file(), both);
    }

    /// What is on screen the moment a button is clicked, or a step taken back, is what the comparison that follows gives.
    #[test]
    fn a_decision_shows_at_once_as_it_stays() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let shape = |hunks: &[Hunk]| hunks.iter().map(|h| (h.left_start..h.left_end(), h.right_start..h.right_end())).collect::<Vec<_>>();
        let shown = |m: &Merge| {
            let doc = m.app.viewer.document().unwrap();
            let bands: Vec<_> = doc.three_way.as_ref().unwrap().bands().iter().map(|b| (b.rows.clone(), b.look)).collect();
            (shape(doc.hunks()), shape(doc.incoming.as_ref().unwrap().hunks()), bands)
        };
        let check = |m: &mut Merge, step: &str| {
            let at_once = shown(m);
            m.compare();
            assert_eq!(at_once, shown(m), "{step}");
        };
        for (index, side) in [(0, THEIRS), (0, OURS), (1, OURS), (1, THEIRS)] {
            m.answer(index, side, true);
            check(&mut m, &format!("{index} {side:?} taken"));
        }
        for _ in 0..4 {
            m.undo();
            check(&mut m, "undone");
        }
        assert_eq!(m.left(), 2);
        // Its line typed over, and a line put right below it.
        m.type_at(2, 0, "x");
        check(&mut m, "typed");
        m.type_at(3, 0, "another\n");
        check(&mut m, "a line below");
    }

    /// With everything deleted, what is taken is all there is.
    #[test]
    fn a_side_taken_into_an_emptied_result() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let as_merged = m.file();
        m.empty();
        m.answer(1, THEIRS, true);
        assert_eq!(m.file(), "seventeen of theirs\n");
        assert_eq!(m.conflict_rows(), [0..0, 0..1]);
        m.compare();
        m.answer(0, THEIRS, true);
        assert_eq!(m.file(), "three of theirs\nand more\nseventeen of theirs\n");
        assert_eq!(m.conflict_rows(), [0..2, 2..3]);
        m.compare();
        // Emptied again, the other side of one whose lines were in it.
        m.empty();
        m.answer(0, OURS, true);
        assert_eq!(m.file(), "three of ours\n");
        assert_eq!(m.conflict_rows(), [0..1, 1..1]);
        m.compare();
        while m.app.viewer.canvas.can_undo() {
            m.undo();
        }
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
        assert_eq!(m.conflict_rows(), [2..3, 17..18]);
    }

    #[test]
    fn a_side_left_out() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let as_merged = m.file();
        m.answer(0, OURS, false);
        assert!(m.left() == 2 && m.app.viewer.canvas.can_undo(), "the other side may still be wanted");
        assert_eq!(m.file(), as_merged);
        assert!(!m.app.viewer.is_dirty);
        m.answer(0, THEIRS, false);
        assert_eq!(m.left(), 1);
        assert_eq!(m.result(), unresolved(), "with neither, the lines both started from stay");
        assert_eq!(m.file(), text(&resolved(&["line 3"], SECOND_OPEN)));
        m.undo();
        assert_eq!(m.left(), 2);
        assert_eq!(m.answer_of(0, OURS), Answer::Dropped);
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
        m.undo();
        assert_eq!(m.answer_of(0, OURS), Answer::Open);
    }

    #[test]
    fn all_of_them_at_once() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let as_merged = m.file();
        m.answer_open(THEIRS);
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more"], &["seventeen of theirs"])));
        assert_eq!(m.left(), 0);
        assert_eq!(m.caret(), TextPosition::new(2, 0));
        m.undo();
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged, "one step");
        assert!(!m.app.viewer.canvas.can_undo());
        // One already decided is left as it is.
        m.answer(1, THEIRS, true);
        m.answer_open(OURS);
        assert_eq!(m.file(), text(&resolved(&["three of ours"], &["seventeen of theirs"])));
        m.undo();
        m.undo();
        // One whose lines were left out is still open: now they are wanted.
        m.answer(0, THEIRS, false);
        m.answer_open(THEIRS);
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more"], &["seventeen of theirs"])));
        assert_eq!(m.left(), 0);
        m.undo();
        assert_eq!(m.answer_of(0, THEIRS), Answer::Dropped);
        // The one that is left is no other case.
        m.answer(1, OURS, true);
        m.answer_open(THEIRS);
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more"], &[])));
        m.undo();
        m.undo();
        m.undo();
        assert_eq!(m.left(), 2);
        // What was being composed in one is typed by the click, and stays.
        m.app.viewer.canvas.place_caret(2, 4);
        m.compose("ni");
        assert_eq!(m.left(), 2);
        m.answer_open(OURS);
        assert_eq!(m.file(), text(&resolved(&["lineni 3"], &[])));
    }

    /// Lines beside an open conflict were edited, and the file is read again: what was there before does not come back.
    #[test]
    fn a_file_edited_beside_a_conflict_is_read_again() {
        for reads_again in [false, true] {
            let Some(mut m) = at_two(&[]) else { return };
            m.open();
            m.type_at(16, 7, "x");
            m.type_at(18, 7, "x");
            m.app.viewer.save_now();
            m.told();
            let edited = m.result();
            assert_eq!((edited[15..19].join(" "), m.left()), ("line 15 line 16x line 17 line 18x".into(), 2));
            if reads_again {
                m.app.viewer.reload();
                m.settle("read again", |_| true);
                assert_eq!((m.result(), m.left()), (edited, 2));
            }
            m.answer(1, OURS, true);
            assert!(m.file().ends_with("line 15\nline 16x\nline 18x\nline 19\nline 20\n"), "{}", m.file());
        }
    }

    /// Another program changes the file while the incoming version has the keyboard: a space still scrolls.
    #[test]
    fn the_keyboard_stays_where_it_was_when_the_file_is_read_again() {
        let Some(mut m) = at_two(&[]) else { return };
        m.width = 1002.0;
        m.open();
        m.app.viewer.canvas.place_caret(2, 0);
        let at = Point::new(900.0, 200.0);
        for event in [
            Event::MouseMove(at),
            Event::MouseDown { pos: at, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE },
            Event::MouseUp { pos: at, button: MouseButton::Left, mods: Modifiers::NONE },
        ] {
            m.event(Some(event));
        }
        assert!(m.app.viewer.canvas.reads_incoming());
        let changes = |m: &mut Merge, last: &str| {
            let lines = m.file();
            std::fs::write(m.story(), format!("{}{last}\n", lines.strip_suffix(&format!("{}\n", lines.lines().last().unwrap())).unwrap())).unwrap();
            m.settle("read again", |app| app.viewer.document().unwrap().right.lines().last().is_some_and(|l| l == last));
        };
        changes(&mut m, "changed elsewhere");
        assert!(m.app.viewer.canvas.reads_incoming());
        m.event(Some(Event::Text(" ".into())));
        assert_eq!(m.left(), 2);
        assert_eq!(m.caret(), TextPosition::new(2, 0));
        // And with the result, when it was there.
        m.app.viewer.canvas.place_caret(2, 0);
        changes(&mut m, "changed once more");
        assert!(!m.app.viewer.canvas.reads_incoming());
    }

    /// Resolved in two panes, where there was no room for more; and in conflict again, where there is.
    #[test]
    fn in_conflict_again_it_opens_as_the_setting_says() {
        let Some(mut m) = at_two(&[]) else { return };
        m.width = 420.0;
        m.open();
        assert!(m.app.viewer.three_way().is_none());
        m.app.viewer.canvas.select_all();
        m.event(Some(Event::Text("all by hand".into())));
        m.app.viewer.save_now();
        m.app.mark_resolved("story.txt".into(), 1);
        m.settle("resolved", |app| app.viewer.request.as_ref().is_some_and(|r| r.kind != Some(ChangeKind::Conflicted)));
        m.width = 900.0;
        m.app.viewer.text_width = 900.0;
        assert!(git(&m.root, &["checkout", "-m", "story.txt"]).is_some());
        m.settle("in conflict again", |app| app.viewer.request.as_ref().is_some_and(|r| r.kind == Some(ChangeKind::Conflicted)) && app.viewer.conflict_count == 2);
        assert!(m.app.viewer.three_way().is_some());
    }

    #[test]
    fn typing_into_a_conflict_resolves_it() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        // Beside the conflicts it leaves them alone: they move along.
        m.type_at(0, 0, "a line above\n");
        assert_eq!(m.left(), 2);
        m.app.viewer.save_now();
        let first = "a line above\nline 1\nline 2\n<<<<<<< HEAD\nthree of ours\n=======\nthree of theirs\nand more\n>>>>>>> other\nline 4\n";
        assert!(m.file().starts_with(first), "{}", m.file());
        assert_eq!(m.conflict_rows(), [3..4, 18..19]);
        m.type_at(3, 5, "and ");
        assert_eq!(m.left(), 1);
        m.app.viewer.save_now();
        assert!(m.file().starts_with("a line above\nline 1\nline 2\nline and 3\nline 4\n"), "{}", m.file());
        // A side taken now replaces what was typed.
        m.answer(0, OURS, true);
        assert!(m.file().starts_with("a line above\nline 1\nline 2\nthree of ours\nline 4\n"), "{}", m.file());
        m.undo();
        assert_eq!((m.result()[3].as_str(), m.left()), ("line and 3", 1));
        m.undo();
        assert_eq!(m.left(), 2);
    }

    /// What an input method shows while it composes is not typed yet: it decides nothing, and leaves nothing behind.
    #[test]
    fn composing_in_a_conflict_decides_nothing() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let as_merged = m.file();
        let looks = |m: &Merge| m.app.viewer.three_way().unwrap().bands().iter().map(|b| (b.rows.clone(), b.look)).collect::<Vec<_>>();
        let bands = looks(&m);
        m.app.viewer.canvas.place_caret(2, 4);
        m.compose("n");
        m.compose("ni");
        assert_eq!((m.result()[2].as_str(), m.left()), ("lineni 3", 2));
        assert_eq!(looks(&m), bands);
        m.compose("");
        assert_eq!(m.left(), 2);
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
        assert!(!m.app.viewer.canvas.can_undo());
        // What comes of it is typed, and resolves the conflict.
        m.compose("ni");
        m.event(Some(Event::Text("你".into())));
        assert_eq!((m.result()[2].as_str(), m.left()), ("line你 3", 1));
        m.app.viewer.save_now();
        assert_eq!(m.file(), text(&resolved(&["line你 3"], SECOND_OPEN)));
        m.undo();
        assert_eq!(m.left(), 2);
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
        // A button takes in what was being composed first, as a click anywhere does.
        m.compose("ni");
        m.answer(0, OURS, true);
        assert_eq!(m.result()[2], "three of ours");
        m.undo();
        assert_eq!((m.result()[2].as_str(), m.left()), ("lineni 3", 1));
        m.undo();
        assert_eq!(m.left(), 2);
    }

    /// A composition that is given up is no change, nothing to save, and the line is still from the commit it was from.
    #[test]
    fn a_composition_given_up_leaves_no_trace() {
        let Some(mut m) = merge_beside(&[("west.txt", "one\ntwo\nthree\n")], "false", Some(&text(&changed(&[]))), &text(&ours()), &text(&theirs()), &[])
        else {
            return;
        };
        std::fs::write(m.root.join("west.txt"), "one\ntwo\nthree of mine\n").unwrap();
        m.open();
        let looks = |app: &App| app.viewer.three_way().unwrap().bands().iter().map(|b| (b.rows.clone(), b.look)).collect::<Vec<_>>();
        let is_clean = |app: &App| !app.viewer.canvas.editor.as_ref().unwrap().is_dirty();
        let bands = looks(&m.app);
        m.app.viewer.canvas.place_caret(0, 0);
        m.compose("ni");
        assert_ne!(looks(&m.app), bands);
        m.compose("");
        m.settle("as it was", |app| looks(app) == bands && is_clean(app));
        // In two panes as well.
        m.pick("west.txt");
        m.app.viewer.toggle_annotate();
        let commits = |app: &App| app.viewer.canvas.annotations().map(|a| a.lines.clone());
        m.settle("annotated", |app| commits(app).is_some());
        let before = commits(&m.app);
        let is_pinned = |m: &mut Merge| {
            m.app.drain_events();
            m.app.projects[0].viewer_tabs.iter().any(|t| t.pinned && t.request.path == "west.txt")
        };
        m.app.viewer.canvas.place_caret(0, 0);
        m.compose("ni");
        assert_eq!(m.app.viewer.document().unwrap().hunks().len(), 2);
        assert_ne!(commits(&m.app), before);
        m.compose("");
        m.settle("as it was", |app| app.viewer.document().unwrap().hunks().len() == 1 && commits(app) == before && is_clean(app));
        assert!(!is_pinned(&mut m), "still a preview");
        m.compose("ni");
        m.event(Some(Event::Text("\u{4f60}".into())));
        assert!(is_pinned(&mut m));
    }

    /// Whatever is clicked, typed, composed and taken back, in whichever order: the conflicts keep their places in the text, the
    /// file has git's markers for those still open and for no other, and with every step taken back it is as git left it.
    #[test]
    fn any_order_of_clicks_and_typing() {
        let six = "one\ntwo\nthree\nfour\nfive\n";
        let versions = [
            (Some(text(&changed(&[]))), text(&ours()), text(&theirs())),
            (None, "ours\n".into(), "theirs\nand more\n".into()),
            (Some("one\n".into()), String::new(), "theirs\nand more\n".into()),
            (Some(format!("{six}six\n")), format!("zero\n{six}six of ours"), format!("nought\n{six}six of theirs\n")),
        ];
        for (index, (base, ours, theirs)) in versions.into_iter().enumerate() {
            let Some(mut m) = merge(base.as_deref(), &ours, &theirs, &[]) else { return };
            m.open();
            let as_merged = m.file();
            let merge_of = |m: &Merge| m.app.viewer.three_way().unwrap().merge().clone();
            let opened = merge_of(&m);
            let mut seed = 178 + index as u64;
            let mut random = |n: usize| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                (seed >> 33) as usize % n
            };
            let place = |m: &Merge, random: &mut dyn FnMut(usize) -> usize| {
                let lines = m.result();
                let row = random(lines.len());
                TextPosition::new(row, crate::core::text_editing::floor_boundary(&lines[row], random(lines[row].len() + 1)))
            };
            let mut steps: Vec<String> = Vec::new();
            for _ in 0..80 {
                let step = random(12);
                steps.push(match step {
                    0..=3 => {
                        let (conflict, side, take) = (random(opened.conflicts.len()), if random(2) == 0 { OURS } else { THEIRS }, random(3) > 0);
                        m.answer(conflict, side, take);
                        format!("{side:?} of {conflict} {}", if take { "taken" } else { "left out" })
                    }
                    4 => {
                        let side = if random(2) == 0 { OURS } else { THEIRS };
                        m.answer_open(side);
                        format!("all from {side:?}")
                    }
                    5 | 6 => {
                        let at = place(&m, &mut random);
                        let typed = ["x", "\n", "a line\nand another\n"][random(3)];
                        m.type_at(at.row, at.column, typed);
                        format!("typed {typed:?}")
                    }
                    7 => {
                        let (from, to) = (place(&m, &mut random), place(&m, &mut random));
                        m.app.viewer.canvas.set_selection(from, to);
                        m.event(Some(Event::Key { key: Key::Backspace, mods: Modifiers::NONE, repeat: false }));
                        "deleted".into()
                    }
                    8 => {
                        m.empty();
                        "all deleted".into()
                    }
                    9 => {
                        let before = (merge_of(&m), m.result());
                        let at = place(&m, &mut random);
                        m.app.viewer.canvas.set_caret(at);
                        m.compose("n");
                        m.compose("ni");
                        assert_eq!(merge_of(&m), before.0);
                        if random(2) == 0 {
                            m.event(Some(Event::Text("你".into())));
                            "composed".into()
                        } else {
                            m.compose("");
                            assert_eq!((merge_of(&m), m.result()), before);
                            "composed and given up".into()
                        }
                    }
                    10 => {
                        m.undo();
                        "undone".into()
                    }
                    _ => {
                        m.redo();
                        "redone".into()
                    }
                });
                let told = format!("{index}: {:?}", &steps[steps.len().saturating_sub(4)..]);
                let rows = m.conflict_rows();
                assert!(rows.windows(2).all(|r| r[0].end <= r[1].start), "{told} {rows:?}");
                assert!(rows.last().unwrap().end <= m.result().len(), "{told} {rows:?}");
                assert_eq!(m.left(), merge_of(&m).open_count(), "{told}");
                m.app.viewer.save_now();
                assert!(!m.app.viewer.is_dirty, "{told}");
                assert_eq!(m.file().matches("<<<<<<< ").count(), m.left(), "{told}");
                m.compare();
            }
            let last = (m.result(), merge_of(&m), m.file());
            let mut taken = 0;
            while m.app.viewer.canvas.can_undo() {
                m.undo();
                taken += 1;
            }
            m.app.viewer.save_now();
            assert_eq!((m.file(), merge_of(&m)), (as_merged, opened), "{index}");
            for _ in 0..taken {
                m.redo();
            }
            m.app.viewer.save_now();
            assert_eq!((m.result(), merge_of(&m), m.file()), last, "{index}");
        }
    }

    /// At the end of the file, whether it ends with a line break goes with the lines.
    #[test]
    fn the_last_line_ends_as_the_side_taken() {
        let start = "one\ntwo\nthree\nfour\nfive\n";
        let Some(mut m) = merge(Some(&format!("{start}six\n")), &format!("{start}six of ours"), &format!("{start}six of theirs\n"), &[]) else { return };
        m.open();
        m.answer(0, OURS, true);
        assert_eq!(m.file(), format!("{start}six of ours"));
        m.answer(0, THEIRS, true);
        assert_eq!(m.file(), format!("{start}six of ours\nsix of theirs\n"));
        m.undo();
        m.app.viewer.save_now();
        assert_eq!(m.file(), format!("{start}six of ours"));
    }

    /// Both sides added the file, one of them empty: the result has nothing to start from, and may end as nothing.
    #[test]
    fn a_file_both_sides_added() {
        let Some(mut m) = merge(None, "ours\n", "theirs\nand more\n", &[]) else { return };
        m.open();
        assert_eq!(m.result(), [""]);
        m.answer(0, OURS, true);
        assert_eq!(m.file(), "ours\n");
        m.answer(0, THEIRS, true);
        assert_eq!(m.file(), "ours\ntheirs\nand more\n");
        m.undo();
        m.undo();
        assert_eq!((m.result(), m.left()), (vec![String::new()], 1));

        let mut m = merge(Some("one\n"), "", "theirs\nand more\n", &[]).unwrap();
        m.open();
        m.answer(0, OURS, true);
        assert_eq!(m.file(), "");
        m.answer(0, THEIRS, true);
        assert_eq!(m.file(), "theirs\nand more\n");
    }

    #[test]
    fn lines_keep_how_they_end() {
        let crlf = |lines: Vec<String>| text(&lines).replace('\n', "\r\n");
        let Some(mut m) = merge(Some(&crlf(changed(&[]))), &crlf(ours()), &crlf(theirs()), &[]) else { return };
        m.open();
        let as_merged = m.file();
        m.answer_open(THEIRS);
        assert_eq!(m.file(), crlf(resolved(&["three of theirs", "and more"], &["seventeen of theirs"])));
        m.undo();
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
    }

    /// As git sets it up on Windows: the versions have plain line feeds, the file on disk does not.
    #[test]
    fn lines_end_as_on_disk_not_as_in_the_repository() {
        let crlf = |lines: Vec<String>| text(&lines).replace('\n', "\r\n");
        let Some(mut m) = merge_with("true", Some(&crlf(changed(&[]))), &crlf(ours()), &crlf(theirs()), &[]) else { return };
        assert!(m.file().contains("\r\n<<<<<<< HEAD\r\n"), "{}", m.file());
        m.open();
        let as_merged = m.file();
        assert!(m.app.viewer.three_way().unwrap().bands().iter().all(|b| b.rows.len() < 3), "how lines end makes no difference");
        m.answer(0, THEIRS, true);
        m.answer(0, OURS, true);
        m.answer_open(THEIRS);
        assert_eq!(m.file(), crlf(resolved(&["three of theirs", "and more", "three of ours"], &["seventeen of theirs"])));
        for _ in 0..3 {
            m.undo();
        }
        m.app.viewer.save_now();
        assert_eq!(m.file(), as_merged);
    }

    // MARK: Two panes, three panes, and none

    #[test]
    fn the_switch_keeps_the_place_and_the_steps() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        m.answer(0, THEIRS, true);
        m.app.viewer.canvas.place_caret(16, 0);
        assert_eq!(m.app.viewer.canvas.current_file_line(), 17);
        m.app.show_three_panes(false);
        m.settle("two", |app| app.viewer.three_way().is_none());
        assert_eq!(text(&m.result()), m.file());
        assert_eq!(m.caret().row, 16, "the same line");
        assert_eq!(m.app.viewer.canvas.conflicts.len(), 1);
        assert!(!m.app.viewer.canvas.can_undo(), "steps of the other text are none of this one");
        m.app.show_three_panes(true);
        m.settle("three", |app| app.viewer.three_way().is_some());
        assert_eq!(m.caret().row, 16);
        assert!(m.app.viewer.canvas.can_undo(), "the steps are back");
        m.undo();
        assert_eq!((m.left(), m.result()), (2, unresolved()));

        // Resolved in two panes, there is none to open in three.
        m.app.show_three_panes(false);
        m.settle("two again", |app| app.viewer.three_way().is_none());
        m.app.viewer.resolve_conflict(0, ConflictChoice::Ours);
        m.told();
        m.app.viewer.resolve_conflict(0, ConflictChoice::Theirs);
        m.told();
        m.app.show_three_panes(true);
        m.settle("three again", |app| app.viewer.three_way().is_some());
        assert_eq!(m.left(), 0);
        assert_eq!(text(&m.result()), m.file());
    }

    #[test]
    fn marked_as_resolved_it_is_a_diff_again() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        m.answer_open(THEIRS);
        m.app.mark_resolved("story.txt".into(), 1);
        m.settle("resolved", |app| app.viewer.request.as_ref().is_some_and(|r| r.kind == Some(ChangeKind::Modified)));
        assert!(m.app.viewer.three_way().is_none() && !m.app.viewer.shows_conflicts() && m.app.viewer.can_revert_hunks());
        assert_eq!(text(&m.result()), m.file());
        assert_eq!(git(&m.root, &["ls-files", "--unmerged"]).unwrap(), "");
    }

    /// With one left in it, it says so first.
    #[test]
    fn marking_it_as_resolved_with_a_conflict_open_asks_first() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        m.answer(0, OURS, true);
        m.app.mark_resolved("story.txt".into(), 1);
        let asked = m.app.dialog.as_ref().expect("a question").message.clone();
        assert!(asked.starts_with(&l("A conflict that is still open stays in the file", "还没处理的冲突，会连同 git 的")), "{asked}");
        assert_ne!(git(&m.root, &["ls-files", "--unmerged"]).unwrap(), "");
        // Of a file that is not the one on screen it says what is in it.
        std::fs::write(m.root.join("notes.txt"), "<<<<<<< HEAD\none\n=======\ntwo\n>>>>>>> other\n").unwrap();
        m.app.mark_resolved("notes.txt".into(), 1);
        let asked = m.app.dialog.as_ref().expect("a question").message.clone();
        assert!(asked.starts_with(&l("Lines starting with <<<<<<<", "文件里还有以 <<<<<<<")), "{asked}");
    }

    // MARK: Going through them

    #[test]
    fn f7_goes_through_the_open_ones_and_then_through_all_changes() {
        let Some(mut m) = at_two(&["zebra.txt"]) else { return };
        m.open();
        assert_eq!(m.caret().row, 2);
        assert_eq!(m.step(1), 17, "past what git merged by itself");
        assert_eq!(m.step(1), 17, "the first press at the end only says so");
        assert_eq!(m.app.viewer.request.as_ref().unwrap().path, "story.txt");
        // From below the last, one still open further up comes first.
        m.app.viewer.canvas.place_caret(19, 0);
        assert_eq!(m.step(1), 2);
        m.app.viewer.canvas.place_caret(0, 0);
        assert_eq!(m.step(-1), 17);
        assert_eq!(m.step(-1), 2);
        // Scrolled away by hand, it goes on from there.
        m.app.viewer.handle_canvas_actions(vec![crate::canvas::CanvasAction::UserScrolled], &mut 13.0);
        assert_eq!(m.step(1), 2, "the first one below what is on top");
        m.answer_open(OURS);
        m.app.viewer.canvas.place_caret(0, 0);
        assert_eq!([m.step(1), m.step(1), m.step(1), m.step(1)], [2, 7, 12, 17], "with none open, all changes");
        m.step(1);
        m.step(1);
        m.settle("the next file", |app| app.viewer.request.as_ref().is_some_and(|r| r.path == "zebra.txt"));
        assert_eq!(m.caret().row, 2);
    }

    /// At the end of the file there is no line below the last for the caret to be in.
    #[test]
    fn f7_goes_on_from_a_conflict_after_the_last_line() {
        let Some(mut m) = merge(Some("one\ntwo\n"), "one\ntwo\nthree\n", "one\ntwo\nfour\n", &["zebra.txt"]) else { return };
        m.open();
        assert_eq!(m.conflict_rows(), std::slice::from_ref(&(2..2)));
        assert_eq!(m.caret().row, 1);
        m.step(1);
        assert_eq!(m.app.viewer.request.as_ref().unwrap().path, "story.txt");
        m.step(1);
        m.settle("the next file", |app| app.viewer.request.as_ref().is_some_and(|r| r.path == "zebra.txt"));
        m.app.viewer.canvas.place_caret(0, 0);
        assert_eq!(m.step(1), 1);
        m.step(-1);
        assert_eq!(m.app.viewer.request.as_ref().unwrap().path, "zebra.txt");
        m.step(-1);
        m.settle("the file before", |app| app.viewer.request.as_ref().is_some_and(|r| r.path == "story.txt"));
    }

    /// Reached from the file after it, it opens at its end.
    #[test]
    fn shift_f7_opens_a_file_at_its_last_conflict() {
        let Some(mut m) = at_two(&["apple.txt", "zebra.txt"]) else { return };
        m.open();
        m.pick("zebra.txt");
        m.step(-1);
        assert_eq!(m.app.viewer.request.as_ref().unwrap().path, "zebra.txt", "the first press at the start only says so");
        m.step(-1);
        m.settle("the file before", |app| app.viewer.request.as_ref().is_some_and(|r| r.path == "story.txt"));
        assert_eq!(m.caret().row, 17);
    }

    /// The file has git's markers where the result still has a conflict: what is said of its lines outside is the file's.
    #[test]
    fn line_numbers_outside_are_the_files() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let file = m.file();
        let written: Vec<&str> = file.lines().collect();
        let merge = m.app.viewer.three_way().unwrap().merge().clone();
        let result = unresolved();
        for (row, line) in result.iter().enumerate().filter(|(row, _)| *row != 2 && *row != 17) {
            assert_eq!(written[merge.file_line(row)], line);
            assert_eq!(merge.row_of_file_line(merge.file_line(row)), row);
        }
        assert_eq!(written[merge.file_line(2)], "<<<<<<< HEAD");
        for (line, text) in written.iter().enumerate() {
            let row = merge.row_of_file_line(line);
            assert!(row == 2 || row == 17 || result[row] == **text, "{line} {text}");
        }
        m.app.viewer.reveal(9);
        m.frame();
        assert_eq!(m.caret().row, 3, "line 9 of the file is {}", written[8]);
        assert_eq!(m.app.viewer.canvas.current_file_line(), 9);
        assert_eq!(m.app.viewer.canvas.editor_location().0, 9);
        m.app.viewer.reveal_shown(9);
        m.frame();
        assert_eq!(m.caret().row, 8, "Go to Line means the numbers on screen");
        assert_eq!(m.app.viewer.canvas.current_line_number(), 9);
        m.app.viewer.canvas.set_selection(TextPosition::new(3, 0), TextPosition::new(5, 2));
        assert_eq!(m.app.viewer.canvas.selected_line_range(), Some((9, 11)));
    }

    /// The lines of either side of it are in HEAD's history, whichever version two panes would show.
    #[test]
    fn the_history_of_lines_is_of_heads() {
        let Some(mut m) = at_two(&[]) else { return };
        m.app.projects[0].conflict_base = crate::core::remote::ConflictBase::Incoming;
        m.open();
        m.app.show_three_panes(false);
        m.settle("two panes", |app| app.viewer.three_way().is_none());
        // In two panes the lines of that version are in no commit to start from.
        let request = m.app.viewer.request.clone().unwrap();
        assert_eq!(request.source, crate::core::diff::Source::Worktree { base: ":3".into() });
        assert!(!m.app.selection_may_have_history(&request, (Side::Left, (0, 1)), 1));
        assert!(m.app.selection_may_have_history(&request, (Side::Right, (0, 1)), 1));

        m.app.show_three_panes(true);
        m.settle("three panes", |app| app.viewer.three_way().is_some());
        m.app.viewer.canvas.set_selection(TextPosition::new(15, 0), TextPosition::new(16, 2));
        assert_eq!(m.result()[15..17], ["line 15", "line 16"]);
        let has_entry = |m: &mut Merge| {
            let mut items = Vec::new();
            m.app.add_history_items(&mut items, 1);
            items.iter().any(|item| item.title == l("Show History for Selection", "查看所选内容的历史"))
        };
        assert!(has_entry(&mut m));
        m.app.show_history_for_selection();
        let filter = m.app.projects[0].history.clone().expect("a history");
        assert_eq!((filter.lines, filter.rev.as_str()), (Some((15, 16)), "HEAD"));

        // Lines of the incoming version are in no commit of this branch: the file's history it is.
        m.app.projects[0].show_tab(crate::app::project::ProjectTab::Changes);
        m.settle("back at the file", |app| app.viewer.three_way().is_some());
        m.app.viewer.canvas.set_selection(TextPosition::new(15, 0), TextPosition::new(16, 2));
        let (from, to) = (Point::new(m.width - 60.0, 10.0), Point::new(m.width - 60.0, 50.0));
        m.event(Some(Event::MouseMove(from)));
        m.event(Some(Event::MouseDown { pos: from, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }));
        m.event(Some(Event::MouseMove(to)));
        m.event(Some(Event::MouseUp { pos: to, button: MouseButton::Left, mods: Modifiers::NONE }));
        assert!(m.app.viewer.canvas.reads_incoming() && m.app.viewer.canvas.selected_text().is_some());
        let there = m.app.viewer.canvas.edit_selection().unwrap();
        assert_eq!(there.anchor, there.head, "one pane has something selected");
        assert!(!has_entry(&mut m));
        m.app.show_history_for_selection();
        assert_eq!(m.app.projects[0].history.clone().expect("a history").lines, None);
    }

    #[test]
    fn find_lights_up_the_incoming_version_too() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        m.app.viewer.find_field.set_text("theirs");
        m.app.viewer.run_find(false);
        assert_eq!(m.app.viewer.find_count, 0, "the result has none yet");
        let found = |m: &mut Merge| m.app.viewer.canvas.incoming_highlights();
        assert_eq!(found(&mut m), [2, 18]);
        m.answer(0, THEIRS, true);
        m.app.viewer.run_find(false);
        assert_eq!(m.app.viewer.find_count, 1);
        m.app.viewer.hide_find();
        assert_eq!(found(&mut m), Vec::<usize>::new());
    }

    // MARK: Nothing typed is lost

    #[test]
    fn a_change_on_disk_under_typing_comes_in_as_a_step() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        m.type_at(0, 0, "typed ");
        let another = m.file().replace("line 20", "line 20 by another program");
        std::fs::write(m.story(), &another).unwrap();
        m.app.viewer.save_now();
        m.settle("the other version", |app| app.viewer.document().unwrap().right.lines().last().is_some_and(|l| l.ends_with("another program")));
        assert_eq!(m.file(), another);
        assert_eq!((m.result()[0].as_str(), m.left()), ("line 1", 2));
        m.undo();
        assert_eq!((m.result()[0].as_str(), m.left()), ("typed line 1", 2));
        m.app.viewer.save_now();
        let file = m.file();
        assert!(file.starts_with("typed line 1\nline 2\n<<<<<<< HEAD\n") && file.ends_with("line 20\n"), "{file}");
    }

    /// The file cannot be written until the permissions returned here are given back; None where it can all the same.
    fn lock(path: &Path) -> Option<std::fs::Permissions> {
        let before = std::fs::metadata(path).unwrap().permissions();
        let mut locked = before.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(path, locked).unwrap();
        std::fs::OpenOptions::new().write(true).open(path).is_err().then_some(before)
    }

    #[test]
    fn typing_that_could_not_be_written_comes_back() {
        let Some(mut m) = at_two(&["zebra.txt"]) else { return };
        m.open();
        let as_merged = m.file();
        m.type_at(0, 0, "typed ");
        let Some(before) = lock(&m.story()) else { return };
        m.answer(0, THEIRS, true);
        assert!(m.app.viewer.is_dirty);
        m.pick("zebra.txt");
        assert_eq!(m.file(), as_merged);
        std::fs::set_permissions(m.story(), before).unwrap();
        // However files open meanwhile, it comes back as it was typed.
        m.app.viewer.three_pane_merge = false;
        m.pick("story.txt");
        assert_eq!(m.result()[..4], ["typed line 1", "line 2", "three of theirs", "and more"]);
        assert_eq!(m.left(), 1);
        m.app.viewer.save_now();
        assert!(m.file().starts_with("typed line 1\nline 2\nthree of theirs\nand more\nline 4\n"), "{}", m.file());
        m.undo();
        assert_eq!(m.left(), 2);
    }

    /// Over another merge the text goes on with git's markers in it, in two panes.
    #[test]
    fn typing_over_another_merge_comes_back_as_the_file_would_be() {
        let Some(mut m) = at_two(&["zebra.txt"]) else { return };
        m.open();
        let Some(before) = lock(&m.story()) else { return };
        m.answer(0, THEIRS, true);
        assert!(m.app.viewer.is_dirty);
        m.pick("zebra.txt");
        std::fs::set_permissions(m.story(), before).unwrap();
        // Another version of theirs in the index, much shorter than the one the lines were taken from.
        std::fs::write(m.root.join("short.txt"), "line 1\n").unwrap();
        let short = git(&m.root, &["hash-object", "-w", "short.txt"]).unwrap();
        let ours = git(&m.root, &["rev-parse", ":2:story.txt"]).unwrap();
        let index = format!("0 {}\tstory.txt\n100644 {} 2\tstory.txt\n100644 {} 3\tstory.txt\n", "0".repeat(40), ours.trim(), short.trim());
        git::cmd(&m.root, ["update-index", "--index-info"]).stdin(index.into_bytes()).run().unwrap();
        m.pick("story.txt");
        assert!(m.app.viewer.three_way().is_none() && m.app.viewer.is_dirty);
        assert_eq!(m.app.viewer.canvas.conflicts.len(), 1);
        m.app.viewer.save_now();
        assert_eq!(m.file(), text(&resolved(&["three of theirs", "and more"], SECOND_OPEN)));
    }

    /// The result is on the right of one comparison and on the left of the other.
    #[test]
    fn both_comparisons_have_the_same_rows() {
        let Some(mut m) = at_two(&[]) else { return };
        m.open();
        let doc = m.app.viewer.document().unwrap();
        let incoming = doc.incoming.as_ref().unwrap();
        assert_eq!(doc.virtual_line_count(), incoming.virtual_line_count());
        for row in 0..doc.right.len() {
            assert_eq!(doc.virtual_position(row, Side::Right), incoming.virtual_position(row, Side::Left), "row {row}");
        }
    }
}
