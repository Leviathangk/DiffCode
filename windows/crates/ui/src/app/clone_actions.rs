//! Clone Repository… (#196): an address and a folder, then git's own clone, with the user's keys, credential helper and
//! proxy as for a fetch. It goes on while other projects are worked in, and the repository joins the list at the end.

use super::dialog::{DialogItem, DialogRequest, DialogStyle};
use super::worktrees::worktree_folder_problem;
use super::{same_path, App};
use crate::core::cloning::{self, Phase, Progress};
use crate::core::git::{CancelToken, Error};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::util::home_dir;
use crate::icons::Icon;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

/// A repository being cloned: a line at the foot of the sidebar, until it is a project.
pub struct CloneJob {
    pub id: u64,
    pub address: String,
    pub folder: PathBuf,
    pub name: String,
    pub progress: Option<Progress>,
    token: CancelToken,
    /// Closed once git is gone, and what a stopped clone left with it.
    ended: Receiver<()>,
}

impl CloneJob {
    /// How far it is, in words.
    pub fn detail(&self) -> String {
        if self.is_stopping() {
            return l("Stopping…", "正在停止…");
        }
        let Some(Progress { phase, percent, amount }) = &self.progress else { return l("Connecting…", "正在连接…") };
        let percent = percent.map(|p| format!("{p}%")).unwrap_or_default();
        match phase {
            Phase::Preparing => l("The server is getting ready…", "服务器正在准备…"),
            Phase::Receiving => {
                lf!("Downloading {percent}", "下载 {percent}") + &if amount.is_empty() { String::new() } else { format!(" · {amount}") }
            }
            Phase::Resolving => lf!("Unpacking {percent}", "解包 {percent}"),
            Phase::Writing => lf!("Writing files {percent}", "写入文件 {percent}"),
            Phase::Large => lf!("Downloading large files {percent}", "下载大文件 {percent}"),
        }
    }

    /// The bar's filled part: git counts each of its steps from 0 to 100, the download being most of the way.
    pub fn fraction(&self) -> f32 {
        let Some(progress) = &self.progress else { return 0.0 };
        let part = progress.percent.unwrap_or(0) as f32 / 100.0;
        match progress.phase {
            Phase::Preparing => 0.0,
            Phase::Receiving => 0.8 * part,
            Phase::Resolving => 0.8 + 0.1 * part,
            Phase::Writing | Phase::Large => 0.9 + 0.1 * part,
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.token.is_cancelled()
    }

    pub fn stop(&self) {
        self.token.cancel();
    }
}

impl App {
    /// `address` is typed already where a repository was to be opened over SSH, or with `folder` in a clone that failed.
    pub fn present_clone(&mut self, address: &str, folder: Option<&Path>) {
        let parent = self.clone_parent();
        let place = move |address: &str| {
            let name = cloning::folder_name(&cloning::address(address));
            if name.is_empty() { String::new() } else { parent.join(name).to_string_lossy().into_owned() }
        };
        let at = folder.map_or_else(|| place(address), |f| f.to_string_lossy().into_owned());
        let taken: Vec<PathBuf> = self.clones.iter().map(|c| c.folder.clone()).collect();
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowDownload, l("Clone Repository", "克隆仓库"), l("Clone", "克隆"))
            .message(l(
                "Git signs in as it does in a terminal: with your SSH keys, or the passwords its credential helper keeps.",
                "和在终端里一样登录：用你的 SSH 密钥，或凭据管理器里存的密码。",
            ))
            .with_two_inputs(
                (&l("Address", "地址"), "https://github.com/owner/repo.git", address),
                (&l("Folder", "位置"), &l("Folder", "文件夹"), &at),
                cloning::problem,
                move |path| {
                    if taken.iter().any(|t| same_path(t, Path::new(path))) {
                        return Some(l("Another repository is being cloned there", "正在往这里克隆另一个仓库"));
                    }
                    worktree_folder_problem(path)
                },
            )
            .second_follows(place, l("Choose the folder the repository goes in", "选择仓库放在哪个文件夹里"))
            .answer(|app, answer| app.clone_repository(&cloning::address(&answer.text), PathBuf::from(answer.second_text)));
        if let Some(second) = request.second_input.as_mut().filter(|_| folder.is_some()) {
            second.follows = None;
        }
        request.width = Some(520.0);
        self.ask(request);
    }

    /// Where the last clone went, or else where the project on screen is.
    fn clone_parent(&self) -> PathBuf {
        if let Some(last) = self.settings.clone_folder.as_ref().filter(|f| f.is_dir()) {
            return last.clone();
        }
        let main = self.current_project().map(|p| p.worktree_of.and_then(|id| self.project(id)).unwrap_or(p));
        main.filter(|p| !crate::core::ssh::is_remote(&p.url)).and_then(|p| p.url.parent()).map_or_else(home_dir, Path::to_path_buf)
    }

    pub fn clone_repository(&mut self, address: &str, folder: PathBuf) {
        self.settings.clone_folder = folder.parent().map(Path::to_path_buf);
        self.settings.save();
        let (ends, ended) = std::sync::mpsc::channel::<()>();
        let token = CancelToken::new();
        let poster = self.jobs.poster();
        let (from, to, stop) = (address.to_string(), folder.clone(), token.clone());
        // The job's own number, which it is known by here; no progress is seen before the line is there.
        let number = std::sync::Arc::new(std::sync::OnceLock::new());
        let own = number.clone();
        let id = self.jobs.spawn(
            move || {
                let result = cloning::clone(&from, &to, &stop, move |progress| {
                    let own = own.clone();
                    poster.post(move |app: &mut App| {
                        if let Some(job) = app.clones.iter_mut().find(|c| own.get() == Some(&c.id)) {
                            job.progress = Some(progress);
                        }
                    });
                });
                drop(ends);
                (to, result)
            },
            |app: &mut App, (folder, result): (PathBuf, Result<(), Error>)| app.clone_ended(&folder, result),
        );
        let _ = number.set(id);
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !self.sidebar_visible {
            self.show_toast(lf!("Cloning {name}…", "正在克隆 {name}…"));
        }
        self.clones.push(CloneJob { id, address: address.to_string(), folder, name, progress: None, token, ended });
    }

    fn clone_ended(&mut self, folder: &Path, result: Result<(), Error>) {
        let Some(at) = self.clones.iter().position(|c| c.folder == folder) else { return };
        let CloneJob { address, folder, name, .. } = self.clones.remove(at);
        let said = match result {
            Ok(()) => None,
            Err(Error::Cancelled) => return,
            Err(error) => Some(error.message()),
        };
        if let Some(said) = said.as_ref().filter(|said| !cloning::left_repository(said)) {
            let mut request = DialogRequest::new(
                DialogStyle::Caution,
                Icon::Warning,
                lf!("Could not clone {name}", "无法克隆 {name}"),
                l("Try Again…", "重试…"),
            )
            .message(Self::remote_note(said).unwrap_or_default())
            .confirm(move |app| app.present_clone(&address, Some(&folder)));
            request.output = Some(said.clone());
            return self.ask(request);
        }
        // Someone at work elsewhere is not taken away from it.
        let stays = self.current_project().is_some();
        self.add_and_select(vec![folder.clone()], !stays);
        let done = lf!("Cloned {name}", "已克隆 {name}");
        if let Some(said) = said {
            let title = lf!("Cloned {name}, but not all of its files could be written", "{name} 已克隆，但有文件没能写入");
            self.show_failure(title, &said, None);
        } else if stays {
            self.show_toast_action(done, l("Open", "打开"), move |app| match app.projects.iter().find(|p| same_path(&p.url, &folder)).map(|p| p.id) {
                Some(id) => app.select(id),
                None => app.add_projects(vec![folder]),
            });
        } else {
            self.show_toast(done);
        }
    }

    /// The window goes: nothing half cloned stays behind. Git takes a moment to end.
    pub fn stop_clones(&mut self) {
        self.clones.iter().for_each(CloneJob::stop);
        let end = Instant::now() + Duration::from_secs(3);
        for job in &self.clones {
            let _ = job.ended.recv_timeout(end.saturating_duration_since(Instant::now()));
        }
    }

    /// Named in the question before that, among the programs still running in terminals.
    pub fn clone_items(&self) -> Vec<DialogItem> {
        let item =
            |c: &CloneJob| DialogItem { title: c.name.clone(), detail: l("Cloning", "正在克隆"), icon: Some(Icon::ArrowDownload), ..Default::default() };
        self.clones.iter().map(item).collect()
    }

    pub fn clones_question(&self, restarting: bool) -> Option<DialogRequest> {
        if self.clones.is_empty() {
            return None;
        }
        let (title, confirm) = if restarting {
            (l("Restart DiffCode? A repository is still being cloned.", "重启 DiffCode？还有仓库正在克隆。"), l("Restart", "重启"))
        } else {
            (l("Quit DiffCode? A repository is still being cloned.", "退出 DiffCode？还有仓库正在克隆。"), l("Quit", "退出"))
        };
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, confirm)
            .message(l("What has arrived so far is deleted.", "已经下载的部分会被删掉。"));
        request.items = self.clone_items();
        Some(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::Settings;
    use crate::core::git;

    fn app(dir: &Path) -> App {
        App::new(Settings::load(&dir.join("settings.ini")))
    }

    fn wait(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(app) {
            assert!(start.elapsed() < Duration::from_secs(20), "{what}");
            std::thread::sleep(Duration::from_millis(10));
            app.tick();
            app.drain_events();
        }
    }

    /// A repository to clone.
    fn source(root: &Path) -> String {
        let folder = root.join("origin/shop");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "one\n").unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "commit", "-qm", "First"],
        ] {
            git::run(&folder, args.iter().copied()).unwrap();
        }
        folder.to_string_lossy().into_owned()
    }

    fn silent_server() -> (std::net::TcpListener, String) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}/shop.git", server.local_addr().unwrap().port());
        (server, address)
    }

    fn name(app: &App) -> Option<&str> {
        app.current_project().map(|p| p.name.as_str())
    }

    /// The first repository opens; with one on screen already, that stays, and a button opens the new one.
    #[test]
    fn the_repository_joins_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
        let (from, work, mut app) = (source(&root), root.join("work"), app(&root));
        std::fs::create_dir(&work).unwrap();
        app.settings.clone_folder = Some(work.clone());

        app.present_clone("", None);
        let mut request = app.dialog.take().unwrap();
        let second = request.second_input.as_ref().unwrap();
        assert_eq!(second.field.text, "");
        let place = second.follows.as_ref().unwrap()(&format!("git clone {from}"));
        assert_eq!(PathBuf::from(&place), work.join("shop"));
        assert_eq!((second.problem)(&place), None);
        let answer = crate::app::dialog::DialogAnswer { text: format!("git clone {from}"), second_text: place.clone(), ..Default::default() };
        request.on_answer.take().unwrap()(&mut app, answer);
        assert_eq!(app.clones.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["shop"]);
        app.present_clone("", None);
        assert!((app.dialog.take().unwrap().second_input.unwrap().problem)(&place).is_some(), "a second one cannot go there");
        wait(&mut app, "the clone", |a| name(a) == Some("shop"));
        assert!(app.clones.is_empty() && app.toast.is_some());

        let second = root.join("elsewhere").join("shop-2");
        app.toast = None;
        app.clone_repository(&from, second);
        wait(&mut app, "the second", |a| a.projects.len() == 2 && a.toast.is_some());
        assert_eq!(name(&app), Some("shop"), "nobody is taken away from their work");
        assert_eq!(app.settings.clone_folder, Some(root.join("elsewhere")), "where the next one goes");
        assert_eq!(Settings::load(&root.join("settings.ini")).clone_folder, app.settings.clone_folder);
        let open = app.toast.take().unwrap().action.unwrap().handler;
        open(&mut app);
        assert_eq!(name(&app), Some("shop-2"));
    }

    #[test]
    fn a_failure_offers_to_try_again_with_the_same_answers() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, target) = (app(dir.path()), dir.path().join("shop"));
        let nowhere = dir.path().join("nowhere").to_string_lossy().into_owned();
        app.clone_repository(&nowhere, target.clone());
        wait(&mut app, "the reason", |a| a.dialog.is_some());
        let mut request = app.dialog.take().unwrap();
        assert!(request.output.as_ref().is_some_and(|o| o.contains("fatal:")), "{:?}", request.output);
        assert!(app.clones.is_empty() && app.projects.is_empty());
        request.on_confirm.take().unwrap()(&mut app);
        let again = app.dialog.take().unwrap();
        assert_eq!(again.input.unwrap().field.text, nowhere);
        let second = again.second_input.unwrap();
        assert_eq!(PathBuf::from(second.field.text), target);
        assert!(second.follows.is_none(), "the folder chosen stays");
    }

    #[test]
    fn stopping_and_quitting_leave_nothing() {
        let (_server, address) = silent_server();
        let dir = tempfile::tempdir().unwrap();
        let (mut app, target) = (app(dir.path()), dir.path().join("shop"));
        assert!(app.clones_question(false).is_none());
        app.clone_repository(&address, target.clone());
        wait(&mut app, "git at work", |_| target.join(".git").exists());
        assert!(!app.quit_requested());
        assert_eq!(app.dialog.take().unwrap().items.iter().map(|i| i.title.as_str()).collect::<Vec<_>>(), ["shop"]);
        app.clones[0].stop();
        assert!(app.clones[0].is_stopping());
        wait(&mut app, "the end", |a| a.clones.is_empty());
        assert!(!target.exists());
        assert!(app.dialog.is_none(), "stopped is not failed");

        app.clone_repository(&address, target.clone());
        wait(&mut app, "git at work again", |_| target.join(".git").exists());
        app.stop_clones();
        assert!(!target.exists(), "gone before the window is");
    }

    #[test]
    fn a_storing_sites_address_typed_for_ssh_is_offered() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        app.present_add_ssh_project();
        let mut request = app.dialog.take().unwrap();
        let problem = &request.input.as_ref().unwrap().problem;
        assert_eq!(problem("git@github.com:owner/repo.git"), None);
        assert_eq!(problem("https://github.com/owner/repo"), None);
        assert!(problem("repo").is_some());
        let answer = crate::app::dialog::DialogAnswer { text: "git@github.com:owner/repo.git".into(), ..Default::default() };
        request.on_answer.take().unwrap()(&mut app, answer);
        let mut offer = app.dialog.take().unwrap();
        assert!(offer.message.contains("github.com"));
        offer.on_confirm.take().unwrap()(&mut app);
        let clone = app.dialog.take().unwrap();
        assert_eq!(clone.input.unwrap().field.text, "git@github.com:owner/repo.git");
        assert!(clone.second_input.unwrap().field.text.ends_with("repo"));
        assert_eq!(app.settings.last_ssh_location, None);
    }
}
