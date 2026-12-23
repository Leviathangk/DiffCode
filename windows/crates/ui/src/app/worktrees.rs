//! New Worktree… and Remove Worktree in a repository's menu (#104). The worktrees git lists already show under their
//! repository; these make and delete them, and that list follows.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::dialog::{DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::App;
use crate::core::git;
use crate::core::history::{self, RefKind};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote;
use crate::icons::Icon;

/// The folder a new worktree of `branch` goes in by default: beside the repository, named after the branch, its
/// slashes made dashes ("feature/cart" → "feature-cart"), as git's own examples put them.
pub fn worktree_folder(branch: &str, beside: &Path) -> String {
    let name = branch.trim().replace('/', "-");
    if name.is_empty() {
        String::new()
    } else {
        beside.join(name).to_string_lossy().into_owned()
    }
}

/// Why a new worktree cannot go in `path`: git makes the folder, or takes an empty one.
pub fn worktree_folder_problem(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some(l("Type a folder", "请填写位置"));
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Some(l("Type the whole path", "请填写完整路径"));
    }
    if p.is_file() {
        return Some(l("A file of that name is there", "那里已有同名文件"));
    }
    let filled = std::fs::read_dir(p).is_ok_and(|mut entries| entries.next().is_some());
    filled.then(|| l("That folder is there and not empty", "这个文件夹已存在，而且不是空的"))
}

impl App {
    /// Asks for a branch and a folder, then checks the branch out there as a new worktree: a local branch already
    /// there as it is, a new name made first from the current branch.
    pub fn new_worktree(&mut self, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let url = p.url.clone();
        let current = p.status.branch.clone().unwrap_or_else(|| "HEAD".into());
        let main = p.worktree_of.unwrap_or(id);
        let parent = self.project(main).map_or(url.clone(), |m| m.url.clone()).parent().map(Path::to_path_buf).unwrap_or_default();
        self.jobs.spawn(
            move || {
                let locals: HashSet<String> =
                    history::refs(&url).unwrap_or_default().into_iter().filter(|r| r.kind == RefKind::Local).map(|r| r.short_name).collect();
                // Each branch checked out somewhere already, and where: git checks a branch out in one worktree only.
                let checked_out: HashMap<String, PathBuf> = git::worktrees(&url)
                    .into_iter()
                    .filter_map(|w| Some((w.branch?.strip_prefix("refs/heads/")?.to_string(), w.path)))
                    .collect();
                (locals, checked_out)
            },
            move |app: &mut App, (locals, checked_out): (HashSet<String>, HashMap<String, PathBuf>)| {
                let existing = locals.clone();
                let request = DialogRequest::new(DialogStyle::Info, Icon::Branch, l("New Worktree", "新建 worktree"), l("Create", "创建"))
                    .message(lf!(
                        "A new name makes the branch from {current}; a local branch already there is checked out as it is.",
                        "输入新的分支名会从 {current} 新建分支；输入已有的本地分支会直接检出它。"
                    ))
                    .with_two_inputs(
                        (&l("Branch", "分支"), &l("Branch name", "分支名"), ""),
                        (&l("Folder", "位置"), &l("Folder", "文件夹"), ""),
                        move |name| {
                            if let Some(path) = checked_out.get(name) {
                                let path = path.display();
                                return Some(lf!("“{name}” is checked out in {path}", "“{name}” 已在 {path} 检出"));
                            }
                            if existing.contains(name) {
                                None
                            } else {
                                remote::branch_name_problem(name, &HashSet::new())
                            }
                        },
                        worktree_folder_problem,
                    )
                    .second_follows(move |branch| worktree_folder(branch, &parent), l("Choose the folder the worktree goes in", "选择 worktree 放在哪个文件夹里"))
                    .answer(move |app, answer| {
                        let branch = answer.text;
                        let path = PathBuf::from(answer.second_text);
                        let create = !locals.contains(&branch);
                        let (b, at) = (branch.clone(), path.clone());
                        app.run_activity(
                            lf!("Creating worktree {branch}…", "正在新建 worktree {branch}…"),
                            false,
                            id,
                            move |dir, _| git::add_worktree(dir, &at, &b, create).map_err(|e| e.message()),
                            move |app, result: Result<(), String>| match result {
                                Ok(()) => {
                                    app.awaited_selection = Some(path.clone());
                                    app.sync_worktrees(main, true);
                                    app.after_branches_changed(id);
                                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                    app.show_toast(lf!("Created worktree {name}", "已新建 worktree {name}"));
                                }
                                Err(message) => app.show_failure(l("Could not create the worktree", "无法新建 worktree"), &message, None),
                            },
                        );
                    });
                let mut request = request;
                request.width = Some(520.0);
                app.ask(request);
            },
        );
    }

    /// Deletes a linked worktree's folder; its branch stays. Changes not committed there go too, so then it asks.
    pub fn remove_worktree(&mut self, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(main) = p.worktree_of.filter(|m| self.project(*m).is_some()) else { return };
        let path = p.url.clone();
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let branch = p.status.branch.clone();
        let changes = p.status.changes.clone();
        if !self.viewer.save_edits() {
            return;
        }
        let shown = name.clone();
        let remove = move |app: &mut App, force: bool| {
            let (at, title) = (path.clone(), name.clone());
            let branch = branch.clone();
            app.run_activity(
                lf!("Removing worktree {title}…", "正在删除 worktree {title}…"),
                false,
                main,
                move |dir, _| git::remove_worktree(dir, &at, force).map_err(|e| e.message()),
                move |app, result: Result<(), String>| match result {
                    Ok(()) => {
                        // One the user added to the list goes from it too: its folder is gone.
                        if app.project(id).is_some() {
                            app.remove_project(id);
                        }
                        app.sync_worktrees(main, true);
                        app.after_branches_changed(main);
                        app.show_toast(match branch {
                            Some(b) => lf!("Removed worktree {title}; branch {b} stays", "已删除 worktree {title}，分支 {b} 仍保留"),
                            None => lf!("Removed worktree {title}", "已删除 worktree {title}"),
                        });
                    }
                    Err(message) => app.show_failure(lf!("Could not remove worktree {title}", "无法删除 worktree {title}"), &message, None),
                },
            );
        };
        if changes.is_empty() {
            remove(self, false);
            return;
        }
        let request = DialogRequest::new(
            DialogStyle::Destructive,
            Icon::Delete,
            lf!("Remove worktree {shown} and its changes?", "删除 worktree {shown} 和其中的改动？"),
            l("Remove", "删除"),
        )
        .message(l(
            "Its folder is deleted with the changes not committed there. The branch stays.",
            "会删除它的文件夹，里面没有提交的改动也会一起丢掉。分支仍会保留。",
        ))
        .with_files(&changes, 6)
        .confirm(move |app| remove(app, true));
        self.ask(request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The folder suggested: beside the repository, after the branch; and the folders git cannot take.
    #[test]
    fn the_folder_for_a_new_worktree() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(worktree_folder("feature/cart", base.path()), base.path().join("feature-cart").to_string_lossy());
        assert_eq!(worktree_folder(" ", base.path()), "");
        assert_eq!(worktree_folder_problem(&base.path().join("not-there/yet").to_string_lossy()), None);
        let empty = base.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert_eq!(worktree_folder_problem(&empty.to_string_lossy()), None);
        std::fs::write(empty.join("a.txt"), "x").unwrap();
        assert!(worktree_folder_problem(&empty.to_string_lossy()).is_some(), "a folder with files");
        assert!(worktree_folder_problem(&empty.join("a.txt").to_string_lossy()).is_some(), "a file");
        assert!(worktree_folder_problem("relative/path").is_some());
        assert!(worktree_folder_problem("").is_some());
    }

    /// Repositories "on another computer" (folders here, reached through a local shell in the place of ssh) and an app
    /// that lists them (#166).
    #[cfg(unix)]
    mod there {
        use super::super::super::settings::Settings;
        use super::super::super::{App, ProjectId};
        use crate::core::{git, ssh};
        use std::path::{Path, PathBuf};
        use std::sync::Arc;
        use std::time::Duration;

        fn git(dir: &Path, args: &[&str]) {
            let config = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"];
            git::cmd(dir, config.iter().copied().chain(args.iter().copied())).run().unwrap();
        }

        fn there(path: &Path) -> PathBuf {
            ssh::Location { target: ssh::Target::parse("test@stand-in").unwrap(), path: path.to_string_lossy().into_owned() }.to_path()
        }

        /// A repository `shop` in `dir`, whose commit has a file, and an app without projects.
        fn start(dir: &Path) -> (PathBuf, App) {
            ssh::set_launcher(Some(Arc::new(|target: &ssh::Target| {
                target.host.contains("stand-in").then(|| ssh::stand_in_shell(""))
            })));
            let shop = dir.join("shop");
            std::fs::create_dir(&shop).unwrap();
            git(&shop, &["init", "-q", "-b", "main"]);
            std::fs::write(shop.join("a.txt"), "one\n").unwrap();
            git(&shop, &["add", "-A"]);
            git(&shop, &["commit", "-q", "-m", "Start"]);
            (shop, App::new(Settings::load(&dir.join("settings.ini"))))
        }

        fn add(app: &mut App, path: &Path) -> ProjectId {
            let id = app.install(there(path));
            app.select(id);
            id
        }

        fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
            for _ in 0..2000 {
                app.tick();
                app.drain_events();
                if done(app) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let listed: Vec<String> = app.projects.iter().map(|p| format!("{} of {:?} {:?}", p.url.display(), p.worktree_of, p.error_message)).collect();
            panic!("timed out: {what}; {listed:?}");
        }

        /// The listed projects: their folder's path below `dir`, and whether git listed them.
        fn listed(app: &App, dir: &Path) -> Vec<(String, bool)> {
            let path = |p: &Path| ssh::location(p).unwrap().path.strip_prefix(&format!("{}/", dir.display())).unwrap().to_string();
            app.projects.iter().map(|p| (path(&p.url), p.is_derived)).collect()
        }

        #[test]
        fn work_trees_there_are_listed_as_those_here() {
            let folder = tempfile::tempdir().unwrap();
            let dir = folder.path().canonicalize().unwrap();
            let (shop, mut app) = start(&dir);
            git(&shop, &["worktree", "add", "-q", "-b", "fix", "../.worktrees/fix/shop"]);
            let main = add(&mut app, &shop);
            wait(&mut app, "the one there is", |a| a.projects.len() == 2 && a.projects[1].has_loaded);
            let fix = app.projects[1].id;
            assert_eq!(listed(&app, &dir), [("shop".into(), false), (".worktrees/fix/shop".into(), true)]);
            assert_eq!((app.projects[1].worktree_of, app.projects[1].status.branch.as_deref()), (Some(main), Some("fix")));
            assert_eq!(app.settings.projects, [there(&shop)], "not one the user added");

            // Its changes count, and it can be selected, as one here.
            std::fs::write(dir.join(".worktrees/fix/shop/a.txt"), "two\n").unwrap();
            app.select(fix);
            wait(&mut app, "its change", |a| a.projects[1].status.changes.len() == 1);
            assert_eq!(app.projects[0].status.changes.len(), 0);

            // One made there meanwhile comes at the next look, with no Refresh asked for; a folder deleted goes.
            wait(&mut app, "the last look", |a| a.projects.iter().all(|p| !p.is_being_read()));
            git(&shop, &["worktree", "add", "-q", "-b", "cart", "../cart"]);
            app.project_mut(main).unwrap().poll_soon();
            wait(&mut app, "the new one", |a| a.projects.len() == 3);
            assert_eq!(listed(&app, &dir)[2], ("cart".into(), true));
            std::fs::remove_dir_all(dir.join(".worktrees")).unwrap();
            app.project_mut(main).unwrap().refresh();
            wait(&mut app, "the deleted one gone", |a| a.projects.len() == 2);
            assert_eq!(listed(&app, &dir), [("shop".into(), false), ("cart".into(), true)]);
            assert_eq!(app.selected, Some(main), "back to its repository");

            // Removed the way git does it, the last one goes too.
            git(&shop, &["worktree", "remove", "../cart"]);
            app.project_mut(main).unwrap().refresh();
            wait(&mut app, "the last one gone", |a| a.projects.len() == 1);
        }

        /// One the user added stays theirs and goes under its repository, whichever of the two came first.
        #[test]
        fn a_work_tree_there_added_by_hand_goes_under_its_repository() {
            let folder = tempfile::tempdir().unwrap();
            let dir = folder.path().canonicalize().unwrap();
            let (shop, mut app) = start(&dir);
            git(&shop, &["worktree", "add", "-q", "-b", "fix", "../fix"]);
            let fix = add(&mut app, &dir.join("fix"));
            wait(&mut app, "the work tree on its own", |a| a.projects[0].worktrees_stamp.is_some() && !a.jobs.busy());
            assert_eq!((app.projects.len(), app.projects[0].worktree_of), (1, None), "its repository is not listed");
            let main = add(&mut app, &shop);
            wait(&mut app, "its repository", |a| a.project(fix).unwrap().worktree_of == Some(main));
            assert_eq!(listed(&app, &dir), [("fix".into(), false), ("shop".into(), false)]);

            // Made and added between two looks at the repository: asked for itself, it finds its place.
            git(&shop, &["worktree", "add", "-q", "-b", "cart", "../cart"]);
            app.project_mut(main).unwrap().stop_watching();
            let cart = add(&mut app, &dir.join("cart"));
            wait(&mut app, "the new one", |a| a.project(cart).unwrap().worktree_of == Some(main));
            assert!(!app.project(cart).unwrap().is_derived);

            // One git listed, then typed as an address: kept in the user's list from then on.
            git(&shop, &["worktree", "add", "-q", "-b", "search", "../search"]);
            app.project_mut(main).unwrap().refresh();
            wait(&mut app, "the one git lists", |a| a.projects.len() == 4);
            assert!(app.projects[3].is_derived && !app.settings.projects.contains(&there(&dir.join("search"))));
            app.add_ssh_project(&format!("test@stand-in:{}", dir.join("search").display()));
            wait(&mut app, "the user's own", |a| !a.projects[3].is_derived);
            assert_eq!((app.projects.len(), app.selected), (4, Some(app.projects[3].id)));
            assert!(app.settings.projects.contains(&there(&dir.join("search"))));
        }

        /// A branch checked out in a work tree there that is not listed (yet): added and shown, as the toast says.
        #[test]
        fn a_branch_checked_out_there_opens_its_work_tree() {
            let folder = tempfile::tempdir().unwrap();
            let dir = folder.path().canonicalize().unwrap();
            let (shop, mut app) = start(&dir);
            let main = add(&mut app, &shop);
            wait(&mut app, "the repository", |a| a.projects[0].worktrees_stamp.is_some());
            git(&shop, &["worktree", "add", "-q", "-b", "fix", "../fix"]);
            app.project_mut(main).unwrap().stop_watching();
            let branch = crate::core::history::refs(&shop).unwrap().into_iter().find(|r| r.short_name == "fix").unwrap();
            app.checkout(branch.clone(), main);
            wait(&mut app, "its work tree", |a| a.projects.len() == 2 && a.projects[1].worktree_of == Some(main));
            assert_eq!(app.selected, Some(app.projects[1].id));
            assert_eq!(app.projects[1].url, there(&dir.join("fix")));
            // Listed: the same one again.
            app.select(main);
            app.checkout(branch, main);
            wait(&mut app, "the same one", |a| a.selected == Some(a.projects[1].id));
            assert_eq!(app.projects.len(), 2);
        }

        /// The work tree selected at the last launch is selected again once it is listed, unless something was picked
        /// in the meantime: another computer takes its time.
        #[test]
        fn the_one_selected_last_time_comes_back_unless_another_was_picked() {
            for picked in [false, true] {
                let folder = tempfile::tempdir().unwrap();
                let dir = folder.path().canonicalize().unwrap();
                let (shop, mut app) = start(&dir);
                git(&shop, &["worktree", "add", "-q", "-b", "fix", "../fix"]);
                let main = app.install(there(&shop));
                app.selected = Some(main);
                app.awaited_selection = Some(there(&dir.join("fix")));
                if picked {
                    app.select(main);
                } else {
                    app.project_mut(main).unwrap().refresh();
                }
                wait(&mut app, "the work tree", |a| a.projects.len() == 2);
                let expected = if picked { main } else { app.projects[1].id };
                assert_eq!(app.selected, Some(expected), "picked: {picked}");
            }
        }
    }
}
