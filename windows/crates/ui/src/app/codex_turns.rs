//! Which of Codex's turns changed a file (#206): the turns in a list, what was asked for in the one picked, and what it did
//! to the file as any comparison shows, in a window of its own. It all comes from the records Codex keeps on this computer,
//! which are only read. The window is DiffCode started again, as a folder's window is (#27), with no project in it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::project::ProjectId;
use super::{copy_path_items, launch, App, ClipboardCommand, MenuItem, PlatformRequest};
use crate::commit_message::MessageView;
use crate::core::codex_records::{self, Place, Progress, Sessions, Turn};
use crate::core::diff::{join_repo_path, DiffRequest, Source};
use crate::core::git::ChangeKind;
use crate::core::lang::l;
use crate::core::ref_edits::remote_urls;
use crate::core::{lf, ssh, util};

/// Starts DiffCode as such a window; the project's folder and the file's path in it follow.
pub const ARGUMENT: &str = "--codex-turns";

/// What the window shows: the turns that changed the file, and where the list stands.
pub struct CodexTurns {
    /// The project's folder, and the file in it.
    pub root: PathBuf,
    pub path: String,
    /// The latest first.
    pub turns: Vec<Arc<Turn>>,
    /// How many of Codex's sessions were looked through, while it is looking.
    pub progress: Option<(usize, usize)>,
    pub selected: Option<String>,
    pub list_width: Option<f32>,
    /// What was asked for in the turn on screen, as it is drawn.
    pub prompt: MessageView,
    /// A turn was picked by hand: one found later that is newer leaves it on screen.
    is_picked: bool,
    /// The look under way; true ends it.
    look: Option<Arc<AtomicBool>>,
    /// Nobody asked for that one, so it does not show.
    is_quiet: bool,
    /// There was something in the list when it began.
    is_repeated: bool,
}

impl CodexTurns {
    pub fn new(root: PathBuf, path: String) -> CodexTurns {
        CodexTurns {
            root,
            path,
            turns: Vec::new(),
            progress: None,
            selected: None,
            list_width: None,
            prompt: MessageView::default(),
            is_picked: false,
            look: None,
            is_quiet: false,
            is_repeated: false,
        }
    }

    pub fn title(&self) -> String {
        let name = util::file_name(&self.path);
        lf!("Codex Edit History · {name}", "Codex 修改记录 · {name}")
    }

    pub fn shows_look(&self) -> bool {
        self.look.is_some() && !self.is_quiet
    }

    pub fn turn(&self) -> Option<&Arc<Turn>> {
        self.turns.iter().find(|turn| Some(&turn.id) == self.selected.as_ref())
    }

    /// The turn `delta` further down the list; None at either end.
    pub(super) fn step(&self, delta: i32) -> Option<&Arc<Turn>> {
        let Some(at) = self.turns.iter().position(|turn| Some(&turn.id) == self.selected.as_ref()) else { return self.turns.first() };
        at.checked_add_signed(delta as isize).and_then(|at| self.turns.get(at))
    }

    fn take(&mut self, found: Progress, is_last: bool) {
        self.progress = (!is_last).then_some((found.done, found.total));
        // Looked for again: what shows stays until all is known.
        if self.turns.is_empty() || is_last || !self.is_repeated {
            self.turns = found.turns;
        }
        // The latest one, until the sessions about this repository are through: after that a newer one is rare.
        if self.turn().is_none() || !self.is_picked {
            self.selected = self.turns.first().map(|turn| turn.id.clone());
        }
        self.is_picked |= found.is_nearly_all;
    }

    fn stop(&mut self) {
        if let Some(look) = self.look.take() {
            look.store(true, Ordering::Relaxed);
        }
    }
}

/// What tells the window of one file from another's, and from the file's own: the same in every process that asks.
pub fn key(root: &Path, path: &str) -> u64 {
    launch::key_of(Path::new(&format!("codex {}", join_repo_path(root, path).display())))
}

impl Drop for CodexTurns {
    fn drop(&mut self) {
        self.stop();
    }
}

impl App {
    // MARK: Where Codex was used

    /// Looks in the background in which of these repositories Codex was ever used: only there files' menus have what it did.
    /// Where it was, that stays so.
    pub fn check_for_codex(&mut self, ids: impl IntoIterator<Item = ProjectId>) {
        let (ids, mut roots): (Vec<ProjectId>, Vec<(ProjectId, PathBuf)>) = (ids.into_iter().collect(), Vec::new());
        for p in self.projects.iter_mut().filter(|p| ids.contains(&p.id) && !p.uses_codex && !p.is_asking_for_codex) {
            // The records of what it did there are there.
            if !ssh::is_remote(&p.url) {
                p.is_asking_for_codex = true;
                roots.push((p.id, p.url.clone()));
            }
        }
        if roots.is_empty() {
            return;
        }
        let home = self.codex_home.clone();
        self.jobs.spawn(
            move || {
                let (ids, roots): (Vec<ProjectId>, Vec<PathBuf>) = roots.into_iter().unzip();
                let mut used = vec![false; ids.len()];
                if codex_records::exist(&home) {
                    let places: Vec<Place> = roots.iter().map(|root| Place::new(root, "", &remotes(root))).collect();
                    used = Sessions::shared().know(&places, &home);
                }
                (ids, used)
            },
            |app: &mut App, (ids, used)| {
                for (id, used) in ids.into_iter().zip(used) {
                    if let Some(p) = app.project_mut(id) {
                        (p.uses_codex, p.is_asking_for_codex) = (used, false);
                    }
                }
            },
        );
    }

    /// The menu item of a file, in a project where Codex was used.
    pub fn add_codex_item(&mut self, items: &mut Vec<MenuItem>, path: &str, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        if !p.uses_codex {
            // Used for the first time since DiffCode came to the front, in its own terminal say: the next menu has it.
            return self.check_for_codex([id]);
        }
        let (root, path) = (p.url.clone(), path.to_string());
        items.push(MenuItem::new(l("Codex Edit History", "Codex 修改记录"), move |app| app.requests.push(PlatformRequest::NewCodexTurns(root, path))));
    }

    // MARK: The window

    /// Makes this window one with the turns of Codex's that changed a file. It has no projects, and leaves the project list,
    /// the main window's place and update checks to the main window.
    pub fn open_codex_turns(&mut self, root: PathBuf, path: String) {
        self.settings.single_repository = true;
        self.codex_turns = Some(CodexTurns::new(root, path));
    }

    pub(super) fn start_codex_turns(&mut self) {
        self.look_for_codex_turns(false);
        self.focus_list();
    }

    /// The window came to the front, and Codex may have been at work meanwhile.
    pub(super) fn look_again_for_codex_turns(&mut self) {
        if self.codex_turns.as_ref().is_some_and(|codex| codex.look.is_none()) {
            self.look_for_codex_turns(true);
        }
    }

    /// Looks through Codex's sessions, for the first time or once more.
    pub fn look_for_codex_turns(&mut self, quietly: bool) {
        let (poster, home) = (self.jobs.poster(), self.codex_home.clone());
        let Some(codex) = self.codex_turns.as_mut() else { return };
        codex.stop();
        let look = Arc::new(AtomicBool::new(false));
        codex.look = Some(look.clone());
        (codex.is_quiet, codex.is_repeated, codex.progress) = (quietly, !codex.turns.is_empty(), None);
        let (root, path, of) = (codex.root.clone(), codex.path.clone(), look.clone());
        self.jobs.spawn(
            move || {
                let (place, mut last) = (Place::new(&root, &path, &remotes(&root)), None);
                Sessions::shared().look(&place, &home, &|| look.load(Ordering::Relaxed), &mut |found| {
                    last = Some(found.clone());
                    let of = look.clone();
                    poster.post(move |app: &mut App| app.codex_turns_found(&of, found, false));
                });
                last
            },
            // This comes before what was posted last, so it brings the same once more.
            move |app: &mut App, last| app.codex_turns_found(&of, last.unwrap_or_default(), true),
        );
    }

    fn codex_turns_found(&mut self, look: &Arc<AtomicBool>, found: Progress, is_last: bool) {
        let Some(codex) = self.codex_turns.as_mut() else { return };
        // Looked for once more meanwhile, or all is known already.
        if !codex.look.as_ref().is_some_and(|current| Arc::ptr_eq(current, look)) {
            return;
        }
        if is_last {
            codex.look = None;
        }
        codex.take(found, is_last);
        self.codex_turn_changed();
    }

    pub fn pick_codex_turn(&mut self, id: Option<String>) {
        let Some(codex) = self.codex_turns.as_mut() else { return };
        (codex.is_picked, codex.selected) = (true, id);
        self.codex_turn_changed();
    }

    /// Shows what the turn picked in the list did.
    fn codex_turn_changed(&mut self) {
        let Some(codex) = &self.codex_turns else { return };
        let Some(turn) = codex.turn() else { return self.viewer.clear() };
        let request = DiffRequest {
            root: codex.root.clone(),
            path: codex.path.clone(),
            old_path: None,
            kind: Some(if turn.is_gone { ChangeKind::Deleted } else if turn.is_new { ChangeKind::Added } else { ChangeKind::Modified }),
            source: Source::Turn(turn.clone()),
            ignore_whitespace: self.settings.ignore_whitespace,
            index_version: None,
        };
        if self.viewer.request.as_ref() != Some(&request) {
            self.viewer.open(request, None, false);
        }
    }

    pub(super) fn step_codex_turn(&mut self, delta: i32) -> bool {
        let Some(id) = self.codex_turns.as_ref().and_then(|codex| codex.step(delta)).map(|turn| turn.id.clone()) else { return false };
        self.pick_codex_turn(Some(id));
        true
    }

    // MARK: Menus

    pub fn codex_turn_menu(&self, turn: &Turn) -> Vec<MenuItem> {
        let prompt = turn.prompt.clone();
        if prompt.is_empty() {
            return Vec::new();
        }
        vec![MenuItem::new(l("Copy Prompt", "复制提问"), move |app| app.copy_text(prompt))]
    }

    pub(super) fn codex_viewer_menu(&mut self) -> Vec<MenuItem> {
        let Some(codex) = self.codex_turns.as_ref().filter(|_| self.viewer.request.is_some()) else { return Vec::new() };
        let mut items = Vec::new();
        if self.viewer.canvas.selected_text().is_some() {
            items.push(MenuItem::new(l("Copy", "复制"), |app| app.canvas_clipboard(ClipboardCommand::Copy)).shortcut("Ctrl+C"));
        }
        if let Some(hunk) = self.context_hunk.filter(|h| self.viewer.change_text(*h).is_some()) {
            items.push(MenuItem::new(l("Copy This Change", "复制这一处变更"), move |app| {
                app.copy_change(hunk);
            }));
        }
        if !items.is_empty() {
            items.push(MenuItem::separator());
        }
        let file = join_repo_path(&codex.root, &codex.path);
        if file.exists() {
            items.push(MenuItem::new(l("Reveal in File Explorer", "在资源管理器中显示"), move |app| app.requests.push(PlatformRequest::Reveal(file))));
        }
        items.extend(copy_path_items(vec![codex.path.clone()], codex.root.clone()));
        items
    }
}

/// The addresses of a repository's remotes.
fn remotes(root: &Path) -> Vec<String> {
    remote_urls(root).into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::belongs;
    use crate::app::ids;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::core::diff::Side;
    use crate::core::git::{self, Commit, FileChange};
    use crate::core::json::json_string;
    use crate::core::text_editing::TextPosition;
    use crate::geom::{Rect, Size};
    use crate::markdown::export::NoPainter;
    use crate::markdown::layout::tests::FakeBackend;
    use crate::theme::Theme;
    use crate::theme_file::builtin;
    use crate::ui::{Ui, UiState};

    /// A made-up repository beside made-up records.
    struct Desk {
        dir: tempfile::TempDir,
    }

    impl Desk {
        fn new() -> Desk {
            let desk = Desk { dir: tempfile::tempdir().unwrap() };
            std::fs::create_dir(desk.shop()).unwrap();
            desk
        }

        fn shop(&self) -> PathBuf {
            self.dir.path().join("shop")
        }

        /// Writes a session with a turn for each prompt, each changing line 5 of the file.
        fn session(&self, id: &str, prompts: &[&str], file: &str, day: usize) {
            let text = |path: PathBuf| json_string(&path.to_string_lossy());
            let mut lines = vec![format!("{{\"type\":\"session_meta\",\"payload\":{{\"session_id\":\"{id}\",\"cwd\":{}}}}}", text(self.shop()))];
            let named = text(join_repo_path(&self.shop(), file));
            for (index, prompt) in prompts.iter().enumerate() {
                let diff = json_string(&format!("@@ -4,3 +4,3 @@\n fun a() {{\n-    {index}\n+    {}\n }}\n", index + 1));
                let asked = format!("\"UserMessage\",\"id\":\"m\",\"content\":[{{\"type\":\"text\",\"text\":{}}}]", json_string(prompt));
                let made = format!("\"FileChange\",\"id\":\"c\",\"status\":\"completed\",\"changes\":{{{named}:{{\"type\":\"update\",\"unified_diff\":{diff}}}}}");
                lines.extend([asked, made].map(|item| {
                    let what = format!("{{\"type\":\"item_completed\",\"turn_id\":\"{id}-{index}\",\"item\":{{\"type\":{item}}}}}");
                    format!("{{\"timestamp\":\"2027-01-0{day}T10:00:0{index}.000Z\",\"type\":\"event_msg\",\"payload\":{what}}}")
                }));
            }
            // Sessions are known by their files' names, which are never the same twice.
            let desk = self.dir.path().file_name().unwrap().to_string_lossy();
            let record = self.dir.path().join(format!("codex/sessions/2027/01/0{day}/rollout-2027-01-0{day}T10-00-00-{desk}-{id}.jsonl"));
            std::fs::create_dir_all(record.parent().unwrap()).unwrap();
            std::fs::write(record, lines.join("\n")).unwrap();
        }

        fn app(&self) -> App {
            let mut app = App::new(Settings::load(&self.dir.path().join("settings.ini")));
            app.codex_home = self.dir.path().join("codex");
            app
        }

        /// The window of a file, looking.
        fn window(&self, file: &str) -> App {
            let mut app = self.app();
            app.open_codex_turns(self.shop(), file.into());
            app.start_codex_turns();
            assert!(codex(&app).shows_look());
            app
        }
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("it never came to that");
    }

    fn codex(app: &App) -> &CodexTurns {
        app.codex_turns.as_ref().unwrap()
    }

    fn is_through(app: &App) -> bool {
        codex(app).look.is_none()
    }

    fn titles(app: &App) -> Vec<&str> {
        codex(app).turns.iter().map(|turn| turn.title()).collect()
    }

    #[test]
    fn the_window_lists_the_turns_and_goes_through_them() {
        let desk = Desk::new();
        desk.session("s1", &["Zero to one", "One to two", "Two to three"], "src/a.kt", 1);
        let mut app = desk.window("src/a.kt");
        assert!(app.has_no_projects() && app.has_own_header() && !app.is_main_window() && !app.is_comparison_window());
        assert!(belongs(&app, "git.refresh") && belongs(&app, "view.unified") && !belongs(&app, "git.push"));
        assert!(codex(&app).title().ends_with(" · a.kt"));
        settle(&mut app, is_through);
        assert_eq!(codex(&app).progress, None);
        assert_eq!(titles(&app), ["Two to three", "One to two", "Zero to one"]);
        assert_eq!(codex(&app).turn().unwrap().title(), "Two to three", "the latest is on screen");
        let Some(Source::Turn(shown)) = app.viewer.request.as_ref().map(|r| r.source.clone()) else { panic!("no turn on screen") };
        assert_eq!(shown.id, "s1-2");
        assert_eq!((app.peek_file(-1), app.peek_file(1).as_deref()), (None, Some("One to two")));
        assert!(!app.step_file(-1) && app.step_file(1));
        assert_eq!(codex(&app).selected.as_deref(), Some("s1-1"));
        let turn = codex(&app).turn().unwrap().clone();
        assert_eq!(app.codex_turn_menu(&turn).into_iter().map(|i| i.title).collect::<Vec<_>>(), ["Copy Prompt"]);

        // Looked for again: there is a newer one, and the one being read stays.
        desk.session("s2", &["Three to four"], "src/a.kt", 2);
        app.refresh_current();
        assert!(codex(&app).shows_look());
        assert_eq!(titles(&app).len(), 3, "until all is known");
        settle(&mut app, is_through);
        assert_eq!(titles(&app), ["Three to four", "Two to three", "One to two", "Zero to one"]);
        assert_eq!(codex(&app).selected.as_deref(), Some("s1-1"));
        assert!(app.step_file(1) && !app.step_file(1), "the last");
        app.step_file_or_toast(1);
        assert_eq!(app.toast.as_ref().unwrap().text, "No more turns");

        // Back in the window: it looks by itself, and says nothing of it.
        app.came_to_front();
        assert!(!is_through(&app) && !codex(&app).shows_look());
        app.refresh_current();
        assert!(codex(&app).shows_look(), "asked for");
        app.came_to_front();
        assert!(codex(&app).shows_look(), "that one goes on");
        settle(&mut app, is_through);
        assert_eq!(titles(&app).len(), 4);
    }

    #[test]
    fn what_is_on_screen_stays_while_it_looks() {
        let desk = Desk::new();
        desk.session("s1", &["Zero to one", "One to two", "Two to three"], "src/a.kt", 1);
        let mut app = desk.window("src/a.kt");
        settle(&mut app, is_through);
        let all = codex(&app).turns.clone();
        let found = |from: usize, is_nearly_all| Progress { turns: all[from..].to_vec(), is_nearly_all, done: 1, total: 3 };
        let take = |app: &mut App, found: Progress, is_last| {
            let codex = app.codex_turns.as_mut().unwrap();
            codex.take(found, is_last);
            (codex.turn().unwrap().title().to_string(), codex.turns.len())
        };
        let is = |title: &str, count| (title.to_string(), count);

        // The latest, until those about this repository are through.
        app.open_codex_turns(desk.shop(), "src/a.kt".into());
        assert_eq!(take(&mut app, found(2, false), false), is("Zero to one", 1));
        assert_eq!(take(&mut app, found(1, true), false), is("One to two", 2));
        assert_eq!(take(&mut app, found(0, true), false), is("One to two", 3));

        // One picked by hand, from then on.
        app.open_codex_turns(desk.shop(), "src/a.kt".into());
        take(&mut app, found(1, false), false);
        app.pick_codex_turn(Some(all[2].id.clone()));
        assert_eq!(take(&mut app, found(0, false), false), is("Zero to one", 3));

        // Looked for again, the list stays whole until all is known.
        app.codex_turns.as_mut().unwrap().is_repeated = true;
        assert_eq!(take(&mut app, found(2, false), false), is("Zero to one", 3));
        assert_eq!(take(&mut app, found(1, false), true), is("Zero to one", 2));
    }

    /// A few of its lines are no page.
    #[test]
    fn a_markdown_file_shows_as_text() {
        let desk = Desk::new();
        desk.session("s1", &["Write it"], "README.md", 1);
        let mut app = desk.window("README.md");
        settle(&mut app, |app| app.viewer.hunk_count() == 1);
        assert_eq!(app.viewer.markdown_mode, None);
        app.viewer.step_difference(1);
        app.viewer.step_difference(1);
        app.drain_events();
        assert!(app.toast.as_ref().unwrap().text.ends_with("for the next turn"));
    }

    #[test]
    fn go_to_line_goes_by_the_numbers_on_screen() {
        let desk = Desk::new();
        desk.session("s1", &["Do it"], "src/a.kt", 1);
        let mut app = desk.window("src/a.kt");
        settle(&mut app, |app| app.viewer.hunk_count() == 1);
        let draw = |app: &mut App| {
            let (theme, room) = (Theme::new(builtin("default").unwrap(), false, 13.0, 13.0), Size::new(900.0, 500.0));
            let (mut state, mut painter) = (UiState::default(), NoPainter);
            let mut ui = Ui::begin(&mut state, &mut painter, &FakeBackend, &theme, None, room);
            app.viewer.canvas.show(&mut ui, ids::canvas(), Rect::new(0.0, 0.0, room.w, room.h), true);
            ui.finish();
        };
        draw(&mut app);
        // Lines 4 to 6 are there.
        for (asked, line) in [(5, 1), (6, 2), (2, 0), (99, 2)] {
            app.viewer.reveal_shown(asked);
            draw(&mut app);
            assert_eq!(app.viewer.canvas.focus_line, Some((Side::Right, line)), "{asked}");
        }
        app.viewer.canvas.set_selection(TextPosition::new(1, 0), TextPosition::new(1, 1));
        assert_eq!(app.viewer.canvas.current_line_number(), 5);
    }

    #[test]
    fn nothing_found_is_said() {
        let desk = Desk::new();
        desk.session("s1", &["Elsewhere"], "src/b.kt", 1);
        let mut app = desk.window("src/a.kt");
        settle(&mut app, is_through);
        assert!(titles(&app).is_empty() && app.viewer.request.is_none() && !app.step_file(1));
        assert!(app.codex_viewer_menu().is_empty());
    }

    #[test]
    fn a_file_has_one_window_and_it_comes_back_as_it_was() {
        let (root, file) = (Path::new("/work/shop"), Path::new("/work/shop/src/a.kt"));
        assert_eq!(key(root, "src/a.kt"), key(root, "src/a.kt"));
        assert_ne!(key(root, "src/a.kt"), key(root, "src/b.kt"));
        assert_ne!(key(root, "src/a.kt"), launch::key_of(file), "the file's own window is another");
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let asked = args(&["--relaunch", ARGUMENT, "/work/shop", "-notes.md"]);
        assert_eq!(launch::Shares::of(&asked, None), launch::Shares { own: asked.clone(), others: Vec::new(), cut: false });
        assert_eq!(launch::decide(&asked, None, None, &[], 3), launch::Launch::CodexTurns("/work/shop".into(), "-notes.md".into()));
    }

    // MARK: The menu item

    #[test]
    fn only_where_codex_was_used_do_menus_have_it() {
        if !git::is_available() {
            return;
        }
        let desk = Desk::new();
        git::run_string(&desk.shop(), ["init", "-q"]).unwrap();
        let mut app = desk.app();
        app.projects.push(Project::new(1, desk.shop()));
        app.projects.push(Project::new(2, PathBuf::from("ssh://me@server/shop")));
        let titles = |app: &mut App| {
            let mut items = Vec::new();
            app.add_codex_item(&mut items, "src/a.kt", 1);
            items.into_iter().map(|i| i.title).collect::<Vec<_>>()
        };
        let was_asked = |app: &App| !app.projects[0].is_asking_for_codex;
        app.check_for_codex([1, 2]);
        assert!(!app.projects[1].is_asking_for_codex, "Codex keeps its records there");
        settle(&mut app, was_asked);
        assert!(!app.projects[0].uses_codex && titles(&mut app).is_empty());
        settle(&mut app, was_asked);

        // Used now: the menu asked for once more has it.
        desk.session("s1", &["Do it"], "src/a.kt", 1);
        assert!(titles(&mut app).is_empty());
        settle(&mut app, was_asked);
        assert_eq!(titles(&mut app), ["Codex Edit History"]);
        let none = String::new;
        let commit = Commit { hash: "abc".into(), parents: Vec::new(), author: none(), email: none(), date: 0, refs: Vec::new(), subject: none(), body: none() };
        let menu = app.commit_file_menu(&FileChange::new("src/a.kt", None, ChangeKind::Modified), &commit, 1);
        let item = menu.into_iter().find(|item| item.title == "Codex Edit History").unwrap();
        (item.action.unwrap())(&mut app);
        let Some(PlatformRequest::NewCodexTurns(root, path)) = app.requests.pop() else { panic!("no window was asked for") };
        assert_eq!((root, path.as_str()), (desk.shop(), "src/a.kt"));
    }
}
