//! Fetches the remotes of every project now and then while DiffCode runs, so the ↓ in the project list and
//! the "to pull" bar over the Changes list show what is waiting without a Fetch from the user (#51).
//!
//! Quiet: no progress, no toast, no dialog. Git, ssh and credential helpers are told never to ask for anything
//! (`remote::QUIET_ENV`), so a remote that wants a password just fails, and is tried again the next round. A fetch that
//! brings nothing moves no ref, so the watcher stays quiet; one that brings commits moves `refs/remotes`, and the
//! usual refresh shows them (a repository that is polled shows them at its next look).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::app::project::Project;
use crate::app::App;
use crate::core::git::CancelToken;
use crate::core::remote;

/// Fetches running at once.
const PARALLEL: usize = 2;
/// From the window coming into sight to the first round: room for a launch to settle.
const FIRST_DELAY: Duration = Duration::from_secs(5);
/// How often the schedule is looked at while the window shows.
const TICK: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct AutoFetch {
    /// When each repository (by folder) was last fetched.
    last: HashMap<PathBuf, Instant>,
    /// The fetches running: what stops one, and what git work of the user's on the same repository waits on.
    running: HashMap<PathBuf, (CancelToken, Arc<Mutex<()>>)>,
    /// Since when the window has counted as visible, with the setting on.
    visible_since: Option<Instant>,
}

impl AutoFetch {
    /// Fetches running now.
    pub fn running(&self) -> usize {
        self.running.len()
    }
}

/// A repository of its own the user listed, that git answered for. A linked work tree shares its repository's remote
/// branches, so fetching that repository is enough.
fn fetches(p: &Project) -> bool {
    !p.is_derived && p.worktree_of.is_none() && p.has_loaded && p.error_message.is_none()
}

impl App {
    /// Starts the fetches that are due, the project on screen first, then the others in the list's order. Runs only
    /// while the window counts as visible (`App::window_visible`). Returns when to look again.
    pub(crate) fn tick_auto_fetch(&mut self, visible: bool, now: Instant) -> Option<Instant> {
        let minutes = self.settings.auto_fetch_minutes;
        if minutes == 0 || !visible {
            self.auto_fetch.visible_since = None;
            return None;
        }
        let since = *self.auto_fetch.visible_since.get_or_insert(now);
        if now < since + FIRST_DELAY {
            return Some(since + FIRST_DELAY);
        }
        let interval = Duration::from_secs(u64::from(minutes) * 60);
        let mut order: Vec<usize> = (0..self.projects.len()).filter(|&i| fetches(&self.projects[i])).collect();
        if let Some(pos) = order.iter().position(|&i| Some(self.projects[i].id) == self.selected) {
            let i = order.remove(pos);
            order.insert(0, i);
        }
        let mut next = now + TICK;
        for i in order {
            if self.auto_fetch.running.len() >= PARALLEL {
                break;
            }
            let p = &self.projects[i];
            // Git work of the user's on it comes first; it is looked at again next round.
            if self.auto_fetch.running.contains_key(&p.url) || p.activity.is_some() {
                continue;
            }
            if let Some(&last) = self.auto_fetch.last.get(&p.url) {
                if now < last + interval {
                    next = next.min(last + interval);
                    continue;
                }
            }
            let url = p.url.clone();
            let token = CancelToken::new();
            let gate = Arc::new(Mutex::new(()));
            self.auto_fetch.last.insert(url.clone(), now);
            self.auto_fetch.running.insert(url.clone(), (token.clone(), gate.clone()));
            let dir = url.clone();
            self.jobs.spawn(
                move || {
                    let _held = gate.lock();
                    let _ = remote::fetch_quietly(&dir, &token);
                },
                // A slot is free: the next tick starts what else is due.
                move |app: &mut App, ()| {
                    app.auto_fetch.running.remove(&url);
                },
            );
        }
        Some(next)
    }

    /// Git work of the user's is starting on the repository at `url`: an automatic fetch of it gives way, so the two
    /// never contend for the same refs. Returns what the work waits on until the cancelled fetch has ended; that fetch
    /// is tried again later.
    pub(crate) fn auto_fetch_give_way(&mut self, url: &Path) -> Option<Arc<Mutex<()>>> {
        let (token, gate) = self.auto_fetch.running.get(url)?;
        token.cancel();
        let gate = gate.clone();
        self.auto_fetch.last.remove(url);
        Some(gate)
    }

    /// The user fetched the repository at `url` themselves: the next automatic fetch of it counts from now.
    pub(crate) fn auto_fetch_done_by_hand(&mut self, url: &Path) {
        self.auto_fetch.last.insert(url.to_path_buf(), Instant::now());
    }

    /// Settings' automatic fetch: how often, in minutes; 0 off.
    pub fn set_auto_fetch(&mut self, minutes: u32) {
        self.settings.auto_fetch_minutes = minutes;
        self.settings.save();
    }

    /// Settings' network proxy (#66): asks for the address; empty, none.
    pub fn edit_network_proxy(&mut self) {
        use crate::app::dialog::{DialogRequest, DialogStyle};
        use crate::core::lang::l;
        let text = self.settings.network_proxy.clone().unwrap_or_default();
        let request = DialogRequest::new(DialogStyle::Info, crate::icons::Icon::Globe, l("Network proxy", "网络代理"), l("Save", "保存"))
            .message(l(
                "Fetch, pull and push go through it, for HTTPS and SSH remotes alike, such as http://127.0.0.1:7890 or \
                 socks5://127.0.0.1:1080. Leave it empty to use git's own settings. Where git is already told how to run ssh \
                 (core.sshCommand, GIT_SSH_COMMAND), that is kept.",
                "HTTPS 和 SSH 远程的获取、拉取、推送都走这个代理，例如 http://127.0.0.1:7890 或 socks5://127.0.0.1:1080。\
                 留空则用 git 自己的设置。已经给 git 指定了 ssh 命令（core.sshCommand、GIT_SSH_COMMAND）的，保持不变。",
            ))
            .with_input("http://127.0.0.1:7890", &text, |t| {
                t.trim().contains(char::is_whitespace).then(|| l("A proxy address has no spaces", "代理地址里不能有空格"))
            })
            .answer(|app, answer| app.set_network_proxy(Some(answer.text)));
        self.ask(request);
    }

    pub fn set_network_proxy(&mut self, proxy: Option<String>) {
        let proxy = proxy.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
        crate::core::git::set_proxy(proxy.as_deref());
        self.settings.network_proxy = proxy;
        self.settings.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::jobs::Jobs;
    use crate::app::settings::Settings;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(author: &Path, text: &str) {
        std::fs::write(author.join("file.txt"), format!("{text}\n")).unwrap();
        git(author, &["add", "-A"]);
        git(author, &["commit", "-q", "-m", text]);
        git(author, &["push", "-q", "origin", "HEAD:main"]);
    }

    fn wait_for_fetches(app: &mut App) {
        for _ in crate::patience() {
            Jobs::run(app, |a| &mut a.jobs);
            if app.auto_fetch.running() == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the fetches did not end");
    }

    #[test]
    fn fetches_what_is_due_while_visible_and_skips_what_it_cannot_ask() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        git(base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        git(base, &["clone", "-q", "origin.git", "author"]);
        let author = base.join("author");
        commit(&author, "one");
        git(base, &["clone", "-q", "origin.git", "listed"]);
        git(base, &["clone", "-q", "origin.git", "broken"]);
        commit(&author, "two");
        let remote_head = |name: &str| git(&base.join(name), &["rev-parse", "origin/main"]);

        let mut app = App::new(Settings::load(&base.join("settings.ini")));
        assert_eq!(app.settings.auto_fetch_minutes, 10, "on by default");
        let mut broken = Project::new(1, base.join("broken"));
        broken.has_loaded = true;
        broken.error_message = Some("not a git repository".into());
        let mut listed = Project::new(2, base.join("listed"));
        listed.has_loaded = true;
        app.projects = vec![broken, listed];

        // Out of sight: nothing, and nothing to wake up for.
        let t0 = Instant::now();
        assert_eq!(app.tick_auto_fetch(false, t0), None);
        // In sight: the first round a few seconds on, for a launch to settle.
        assert_eq!(app.tick_auto_fetch(true, t0), Some(t0 + FIRST_DELAY));
        assert_eq!(app.auto_fetch.running(), 0);
        let t1 = t0 + FIRST_DELAY;
        app.tick_auto_fetch(true, t1);
        assert_eq!(app.auto_fetch.running(), 1, "only the project git could read");
        wait_for_fetches(&mut app);
        assert_eq!(remote_head("listed"), git(&author, &["rev-parse", "HEAD"]));
        assert_ne!(remote_head("broken"), git(&author, &["rev-parse", "HEAD"]));

        // Fetched a moment ago: not again until the interval has passed.
        commit(&author, "three");
        app.tick_auto_fetch(true, t1 + Duration::from_secs(60));
        assert_eq!(app.auto_fetch.running(), 0);
        app.tick_auto_fetch(true, t1 + Duration::from_secs(10 * 60));
        assert_eq!(app.auto_fetch.running(), 1);
        wait_for_fetches(&mut app);
        assert_eq!(remote_head("listed"), git(&author, &["rev-parse", "HEAD"]));

        // Off: nothing.
        app.set_auto_fetch(0);
        commit(&author, "four");
        assert_eq!(app.tick_auto_fetch(true, t1 + Duration::from_secs(60 * 60)), None);
        assert_eq!(app.auto_fetch.running(), 0);
        assert_eq!(Settings::load(&base.join("settings.ini")).auto_fetch_minutes, 0);
    }

    #[test]
    fn the_setting_keeps_only_offered_intervals() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "autoFetchMinutes=7\n").unwrap();
        assert_eq!(Settings::load(&file).auto_fetch_minutes, 10);
        std::fs::write(&file, "autoFetchMinutes=30\n").unwrap();
        assert_eq!(Settings::load(&file).auto_fetch_minutes, 30);
    }
}
