//! Add by Path… (#227): many projects at once from a list, one folder to a line, as another program keeps them. What
//! could not be added comes back in the same field, with the reason.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::dialog::{DialogRequest, DialogStyle};
use super::App;
use crate::core::git;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::path_list::{self, Line};
use crate::icons::Icon;

/// What became of the folders of a list.
#[derive(Default)]
pub(super) struct Outcome {
    /// The repositories that were not in the list of projects before.
    pub added: usize,
    /// The folders that are not there, those without a repository, and those git would not open.
    pub missing: Vec<PathBuf>,
    pub empty: Vec<PathBuf>,
    pub refused: Vec<PathBuf>,
    /// Git's reason for the first of these.
    pub refusal: Option<git::Refusal>,
}

pub(super) type Report = Box<dyn FnOnce(&mut App, Outcome)>;

/// What git says of a folder that is to be added.
pub(super) struct Looked {
    /// It stands for the repository it is in, rather than for those inside it.
    pub chosen: bool,
    /// That repository, and the folder's path there ("" for its own folder).
    pub place: Option<(PathBuf, String)>,
    /// The repository chosen, or those in a plain folder, and the repositories inside them.
    pub found: Vec<PathBuf>,
    /// There were more than one folder adds.
    pub cut: bool,
    /// With none found, why, where that is not just that there is none.
    pub refusal: Option<git::Refusal>,
}

fn look(directory: &Path, depth: usize) -> Looked {
    let chosen = git::chosen_repository(directory, depth).is_some();
    let place = if chosen { git::folder_in_repository(directory) } else { None };
    // A folder inside a repository is all that its project then shows, so none elsewhere in it are looked for.
    let (found, cut) = match &place {
        Some((root, folder)) if !folder.is_empty() => (vec![root.clone()], false),
        _ => git::discover(directory, depth),
    };
    let refusal = if found.is_empty() { git::refusal(directory, &[]) } else { None };
    Looked { chosen, place, found, cut, refusal }
}

/// Every folder with what git says of it, in their order. Several are asked about at a time: each takes git five or six
/// starts, which on Windows made a list of a hundred take half a minute.
pub(super) fn look_at(folders: Vec<PathBuf>, depth: usize) -> Vec<(PathBuf, Looked)> {
    let next = AtomicUsize::new(0);
    let workers = folders.len().min(6);
    let mut looked: Vec<(usize, Looked)> = std::thread::scope(|s| {
        let work = || {
            let mut mine = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(folder) = folders.get(at) else { return mine };
                mine.push((at, look(folder, depth)));
            }
        };
        let running: Vec<_> = (0..workers).map(|_| s.spawn(work)).collect();
        running.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    looked.sort_by_key(|(at, _)| *at);
    looked.into_iter().map(|(at, l)| (folders[at].clone(), l)).collect()
}

impl App {
    pub fn present_add_paths(&mut self) {
        let message = l(
            "One folder to a line: repositories, or folders holding several.",
            "一行一个文件夹：可以是仓库，也可以是装着几个仓库的文件夹。",
        );
        self.ask_for_paths("", message, None, l("Cancel", "取消"));
    }

    fn ask_for_paths(&mut self, text: &str, message: String, output: Option<String>, cancel: String) {
        let example = if cfg!(windows) { "D:\\code\\shop-app" } else { "~/code/shop-app" };
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::TextBulletListSquare, l("Add by Path", "按路径添加"), l("Add", "添加"))
            .message(message)
            .with_lines(example, text, 10)
            .answer(|app, answer| app.add_listed(&answer.text));
        if let Some(input) = request.input.as_mut() {
            input.problem = Box::new(|text| path_list::parse(text).is_empty().then(String::new));
        }
        request.output = output;
        request.cancel_title = Some(cancel);
        request.width = Some(560.0);
        self.ask(request);
    }

    /// Adds the folders named in `text`, one to a line.
    pub fn add_listed(&mut self, text: &str) {
        let lines = path_list::parse(text);
        let paths: Vec<PathBuf> = lines.iter().filter_map(|l| l.path.clone()).collect();
        if paths.len() > 1 {
            let n = paths.len();
            self.show_toast(lf!("Adding {n} folders…", "正在添加 {n} 个文件夹…"));
        }
        self.add_folders(paths, true, Some(Box::new(move |app, outcome| app.listed_added(lines, outcome))));
    }

    fn listed_added(&mut self, lines: Vec<Line>, outcome: Outcome) {
        let Outcome { added, missing, empty, refused, refusal } = outcome;
        // By reason, so that the lines stand in the order the reasons are told in.
        let among = |paths: &[PathBuf]| -> Vec<&str> {
            lines.iter().filter(|l| l.path.as_ref().is_some_and(|p| paths.contains(p))).map(|l| l.text.as_str()).collect()
        };
        let mut gone = among(&missing);
        gone.extend(lines.iter().filter(|l| l.path.is_none()).map(|l| l.text.as_str()));
        let (empty, refused) = (among(&empty), among(&refused));
        let left: Vec<&str> = [&gone, &empty, &refused].into_iter().flatten().copied().collect();
        let done = match added {
            0 => None,
            1 => Some(l("Added 1 repository", "已添加 1 个仓库")),
            n => Some(lf!("Added {n} repositories", "已添加 {n} 个仓库")),
        };
        if left.is_empty() {
            return self.show_toast(done.unwrap_or_else(|| l("Already in the list", "已经在列表里了")));
        }
        let mut reasons = Vec::new();
        let n = gone.len();
        if n > 0 {
            reasons.push(lf!("no such folder ({n})", "找不到文件夹（{n} 个）"));
        }
        let n = empty.len();
        if n > 0 {
            reasons.push(lf!("no Git repository in it ({n})", "里面没有 Git 仓库（{n} 个）"));
        }
        let n = refused.len();
        if n > 0 {
            reasons.push(lf!("Git won't open it ({n})", "Git 拒绝打开（{n} 个）"));
        }
        let reasons = reasons.join(&l(", ", "、"));
        let rest = lf!("These were not added: {reasons}.", "下面这些没有添加：{reasons}。");
        let message = done.map(|d| d + &l(". ", "。")).unwrap_or_default() + &rest;
        let output = refusal.map(|r| [Some(r.message), r.trust_command].into_iter().flatten().collect::<Vec<_>>().join("\n"));
        let text = left.join("\n");
        let show = move |app: &mut App| app.ask_for_paths(&text, message, output, l("Close", "关闭"));
        // Another question may be on screen by now: it is not taken away.
        if self.dialog.is_some() {
            let n = left.len();
            self.show_toast_action(lf!("Paths not added: {n}", "有 {n} 个路径没有添加"), l("Show", "查看"), show);
        } else {
            // "Adding…" is over.
            self.dismiss_toast();
            show(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::app::settings::Settings;

    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(app) {
            assert!(start.elapsed() < crate::PATIENCE, "{what}");
            std::thread::sleep(Duration::from_millis(10));
            app.tick();
            app.drain_events();
        }
    }

    /// An app, and a folder with repositories at `names`.
    fn start(dir: &Path, names: &[&str]) -> (App, PathBuf) {
        let root = dir.canonicalize().unwrap();
        let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
        for name in names {
            std::fs::create_dir_all(root.join(name)).unwrap();
            git::run(&root.join(name), ["init", "-q"]).unwrap();
        }
        (App::new(Settings::load(&root.join("settings.ini"))), root)
    }

    fn names(app: &App) -> Vec<&str> {
        app.projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn answer(app: &mut App, text: &str) {
        let field = &mut app.dialog.as_mut().unwrap().input.as_mut().unwrap().field;
        field.set_text(text);
        app.answer_dialog(true);
    }

    #[test]
    fn a_list_is_added_and_the_rest_comes_back_with_the_reasons() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root) = start(dir.path(), &["shop", "tools", "work/billing", "work/docs"]);
        std::fs::create_dir(root.join("notes")).unwrap();
        std::fs::write(root.join("read me.txt"), "a").unwrap();
        // git will not open it: that is no pointer to a repository.
        std::fs::create_dir(root.join("broken")).unwrap();
        std::fs::write(root.join("broken/.git"), "nothing\n").unwrap();
        let at = |name: &str| root.join(name).to_string_lossy().into_owned();

        app.present_add_paths();
        answer(&mut app, " \n\n");
        assert!(app.dialog.is_some(), "nothing named yet");
        let list = [at("tools"), at("broken"), at("notes"), at("work"), "shop".into(), at("gone"), format!("\"{}\"", at("shop")), at("read me.txt"), at("tools")];
        answer(&mut app, &list.join("\r\n"));
        assert!(app.dialog.is_none());
        assert!(app.toast.is_some(), "it says that it is at work");
        wait(&mut app, "the rest", |a| a.dialog.is_some());
        assert!(app.toast.is_none());
        assert_eq!(names(&app), ["tools", "billing", "docs", "shop"], "in the list's order");
        assert_eq!(app.current_project().map(|p| p.name.as_str()), Some("tools"));
        let dialog = app.dialog.as_ref().unwrap();
        assert_eq!(dialog.input.as_ref().unwrap().field.text, [at("gone"), at("read me.txt"), "shop".into(), at("notes"), at("broken")].join("\n"));
        assert!(dialog.output.as_ref().is_some_and(|o| o.contains("gitfile")), "{:?}", dialog.output);
        for part in ["4", "(3)", "(1)"] {
            assert!(dialog.message.contains(part), "{}", dialog.message);
        }

        // Put right, it is added; one that is there already is not counted.
        git::run(&root.join("notes"), ["init", "-q"]).unwrap();
        app.toast = None;
        answer(&mut app, &[at("notes"), at("shop")].join("\n"));
        wait(&mut app, "the last one", |a| a.projects.len() == 5 && a.toast.as_ref().is_some_and(|t| t.text == l("Added 1 repository", "已添加 1 个仓库")));
        assert!(app.dialog.is_none());
        app.add_listed(&at("shop"));
        wait(&mut app, "no news", |a| a.toast.as_ref().is_some_and(|t| t.text == l("Already in the list", "已经在列表里了")));
        assert_eq!(app.projects.len(), 5);
    }

    #[test]
    fn a_question_on_screen_is_not_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, root) = start(dir.path(), &[]);
        let gone = root.join("gone").to_string_lossy().into_owned();
        app.add_listed(&gone);
        app.present_clone("", None);
        wait(&mut app, "the news", |a| a.toast.as_ref().is_some_and(|t| t.action.is_some()));
        assert!(app.dialog.as_ref().unwrap().second_input.is_some(), "the one being answered");
        app.answer_dialog(false);
        let show = app.toast.take().unwrap().action.unwrap().handler;
        show(&mut app);
        assert_eq!(app.dialog.as_ref().unwrap().input.as_ref().unwrap().field.text, gone);
    }

    #[test]
    fn many_folders_keep_their_order() {
        let dir = tempfile::tempdir().unwrap();
        let wanted: Vec<String> = (0..20).map(|n| format!("r{n:02}")).collect();
        let (_, root) = start(dir.path(), &wanted.iter().map(String::as_str).collect::<Vec<_>>());
        let looked = look_at(wanted.iter().map(|n| root.join(n)).collect(), 3);
        assert_eq!(looked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), wanted.iter().map(|n| root.join(n)).collect::<Vec<_>>());
        assert!(looked.iter().all(|(p, l)| l.chosen && l.found == [p.clone()] && l.refusal.is_none()));
        assert!(look_at(Vec::new(), 3).is_empty());
    }
}
