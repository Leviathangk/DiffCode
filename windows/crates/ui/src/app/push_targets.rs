//! Pushing to and pulling from any branch on a remote, not only the one the branch follows (#143): the dialogs' line that
//! names the branch, the picker it opens, and what is asked once another one is picked.

use std::collections::HashSet;

use super::branch_actions::{commit_items, is_cancelled};
use super::dialog::{DialogOption, DialogRequest, DialogStyle, DialogTarget};
use super::project::ProjectId;
use super::push_review::{pushed_files, PushedCommits};
use super::pull_ways::AfterPull;
use super::search::QuickOpenMode;
use super::App;
use crate::core::git::{Commit, FileChange};
use crate::core::history;
use crate::core::history_edits;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::ref_edits;
use crate::core::remote::{self, PullMode, RemoteBranch};
use crate::icons::Icon;

/// What a branch on a remote is picked for: to push a local branch to, or to pull into the one checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteBranchUse {
    Push { local: String },
    Pull,
}

/// The branches a push can make: the local branch's own name on each remote that lacks it; and, once something is typed
/// that names no branch there is, that as a new one.
pub fn new_remote_branches(purpose: &RemoteBranchUse, typed: &str, existing: &HashSet<String>, remotes: &[String]) -> Vec<RemoteBranch> {
    let RemoteBranchUse::Push { local } = purpose else { return Vec::new() };
    let first = ref_edits::default_remote(remotes);
    let ordered = remotes.iter().filter(|r| Some(*r) == first.as_ref()).chain(remotes.iter().filter(|r| Some(*r) != first.as_ref()));
    let targets: Vec<RemoteBranch> = if typed.is_empty() {
        ordered.map(|r| RemoteBranch::new(r, local)).collect()
    } else if let Some((remote, branch)) = history_edits::split_remote_branch(typed, remotes) {
        vec![RemoteBranch { remote, branch }]
    } else {
        ordered.map(|r| RemoteBranch::new(r, typed)).collect()
    };
    let valid = |t: &RemoteBranch| !existing.contains(&t.name()) && remote::branch_name_problem(&t.branch, &HashSet::new()).is_none();
    targets.into_iter().filter(valid).collect()
}

/// The branch on a remote that `branch` follows; None for none, or for one in the repository itself.
fn followed_branch(branch: &str, dir: &std::path::Path) -> Option<RemoteBranch> {
    history_edits::upstream_target(branch, dir).map(|(remote, branch)| RemoteBranch { remote, branch })
}

impl App {
    /// The line of the push dialog that says where to, and changes it.
    pub fn push_target(name: &str, local: &str, id: ProjectId) -> DialogTarget {
        let local = local.to_string();
        DialogTarget {
            label: l("To", "推送到"),
            title: name.to_string(),
            on_change: Box::new(move |app: &mut App| app.pick_remote_branch(RemoteBranchUse::Push { local }, id)),
        }
    }

    /// Says there is nothing to push where the branch goes, with the way to another branch.
    pub(super) fn show_nothing_to_push(&mut self, text: String, local: String, id: ProjectId) {
        self.show_toast_action(text, l("Push to Another Branch…", "推送到其他分支…"), move |app| {
            app.pick_remote_branch(RemoteBranchUse::Push { local }, id)
        });
    }

    pub fn pick_remote_branch(&mut self, purpose: RemoteBranchUse, id: ProjectId) {
        self.quick_open.remote_use = purpose;
        self.quick_open.remote_project = Some(id);
        self.show_quick_open(QuickOpenMode::RemoteBranches);
    }

    /// The picker's answer.
    pub(super) fn remote_branch_picked(&mut self, target: RemoteBranch) {
        let Some(id) = self.quick_open.remote_project else { return };
        match self.quick_open.remote_use.clone() {
            RemoteBranchUse::Push { local } => self.push_to(local, target, id),
            RemoteBranchUse::Pull => self.ask_to_pull(Some(target), id),
        }
    }

    // MARK: Pushing

    /// Pushes `local` (checked out or not) to `target` once the commits it sends are confirmed. The branch goes on
    /// following the one it did, unless the box is ticked; one that follows none yet has it ticked.
    pub fn push_to(&mut self, local: String, target: RemoteBranch, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let (url, has_upstream, is_head) = (p.url.clone(), p.status.upstream.is_some(), p.status.branch.as_deref() == Some(&local));
        struct Plan {
            followed: Option<RemoteBranch>,
            exists: bool,
            incoming: Vec<Commit>,
            commits: Vec<Commit>,
            files: Vec<FileChange>,
        }
        let (from, to) = (format!("refs/heads/{local}"), target.clone());
        let branch = local.clone();
        self.jobs.spawn(
            move || {
                let followed = followed_branch(&branch, &url);
                let there = to.full_ref();
                let exists = history::resolve_commit(&there, &url).is_some();
                let incoming = if exists { history_edits::commits(&[&format!("{from}..{there}")], &url, 50) } else { Vec::new() };
                let commits = if exists {
                    history_edits::commits(&[&format!("{there}..{from}")], &url, 50)
                } else {
                    history_edits::commits(&[&from, "--not", &format!("--remotes={}", to.remote)], &url, 50)
                };
                let files = if incoming.is_empty() { pushed_files(&commits, exists.then_some(there.as_str()), &from, &url) } else { Vec::new() };
                Plan { followed, exists, incoming, commits, files }
            },
            move |app: &mut App, plan: Plan| {
                // Back to the one it follows: the plain push, which can also force.
                if is_head && has_upstream && plan.followed.as_ref() == Some(&target) {
                    app.push_project(id);
                    return;
                }
                if !plan.incoming.is_empty() {
                    app.offer_to_pull_first(&plan.incoming, !plan.commits.is_empty(), &local, is_head, target, id);
                    return;
                }
                let name = target.name();
                let n = plan.commits.len();
                if plan.exists && n == 0 {
                    let text = lf!("Nothing to push · {local} is level with {name}", "没有要推送的提交 · {local} 与 {name} 一致");
                    app.show_nothing_to_push(text, local, id);
                    return;
                }
                let title = if !plan.exists {
                    lf!("Push {local} to the new branch {name}?", "把 {local} 推送到新分支 {name}？")
                } else if n == 1 {
                    lf!("Push 1 commit of {local} to {name}?", "把 {local} 的 1 个提交推送到 {name}？")
                } else {
                    lf!("Push {n} commits of {local} to {name}?", "把 {local} 的 {n} 个提交推送到 {name}？")
                };
                let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowUpload, title, l("Push", "推送"));
                if !plan.exists {
                    request.message = lf!("{name} does not exist yet: it is created.", "{name} 还不存在，会创建它。");
                }
                request.target = Some(App::push_target(&name, &local, id));
                if plan.followed.as_ref() != Some(&target) {
                    let now = plan.followed.as_ref().map(|f| f.name()).map_or(String::new(), |f| lf!(" (now {f})", "（现在跟踪 {f}）"));
                    let title = lf!("{local} follows this branch from now on{now}", "{local} 以后跟踪这个分支{now}");
                    request.option = Some(DialogOption { title, is_on: plan.followed.is_none() });
                }
                let there = target.full_ref();
                let pushed = PushedCommits::new(&plan.commits, &format!("refs/heads/{local}"), plan.exists.then_some(there.as_str()), &local, &name)
                    .pushing(&local, target.clone());
                app.offer_push_review(&mut request, &plan.commits, &plan.files, pushed, id);
                app.ask(request.answer(move |app, answer| app.perform_push_to(local, target, answer.option, is_head, id)));
            },
        );
    }

    /// The remote's branch has commits the local one lacks, so git would turn the push away. There is no force here: that
    /// is offered only for the branch it follows.
    fn offer_to_pull_first(&mut self, incoming: &[Commit], has_own: bool, local: &str, is_head: bool, target: RemoteBranch, id: ProjectId) {
        let name = target.name();
        let message = if is_head {
            lf!(
                "The remote would turn the push away. Pull the commits below into {local} first, then push.",
                "直接推送会被远程拒绝。请先把下面这些提交拉取到 {local}，再推送。"
            )
        } else {
            lf!(
                "The remote would turn the push away. Check out {local}, pull the commits below into it, then push.",
                "直接推送会被远程拒绝。请先检出 {local}，把下面这些提交拉取进来，再推送。"
            )
        };
        let title = lf!("{name} has commits {local} does not", "{name} 有 {local} 没有的提交");
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Branch, title, if is_head { l("Pull", "拉取") } else { l("OK", "好") }).message(message);
        request.target = Some(App::push_target(&name, local, id));
        (request.items, request.hidden_count) = commit_items(incoming, 5, Icon::Circle);
        // Commits to push too: they follow by themselves (#223). Without, the branch only moves forward.
        if is_head && has_own {
            return self.ask_how_to_pull(request, local.to_string(), Some(target), name, false, AfterPull::Push, id);
        }
        self.ask(if is_head {
            request.confirm(move |app| app.pull_project_from(id, PullMode::Configured, false, Some(target)))
        } else {
            request.notice()
        });
    }

    fn perform_push_to(&mut self, local: String, target: RemoteBranch, set_upstream: bool, is_head: bool, id: ProjectId) {
        self.send_push_to(local, target, set_upstream, is_head, false, id);
    }

    /// `pulled`: it follows a pull, which the message says too.
    pub(super) fn send_push_to(&mut self, local: String, target: RemoteBranch, set_upstream: bool, is_head: bool, pulled: bool, id: ProjectId) {
        let (branch, to) = (local.clone(), target.clone());
        self.run_activity(
            lf!("Pushing {local}…", "正在推送 {local}…"),
            true,
            id,
            move |dir, cancel| ref_edits::push_branch(&branch, &to.remote, &to.branch, set_upstream, dir, Some(cancel)),
            move |app, result| {
                if result.is_ok() {
                    app.end_pushed_commits(id);
                }
                app.after_branches_changed(id);
                let name = target.name();
                let e = match result {
                    Ok(()) => {
                        let done = if set_upstream {
                            lf!("Pushed {local} to {name}, which it follows now", "已把 {local} 推送到 {name}，以后跟踪它")
                        } else {
                            lf!("Pushed {local} to {name}", "已把 {local} 推送到 {name}")
                        };
                        app.show_toast(if pulled { l("Pulled · ", "已拉取 · ") + &done } else { done });
                        return;
                    }
                    Err(e) if is_cancelled(&e) => return,
                    Err(e) => e,
                };
                let failed = l("Push failed", "推送失败");
                if !remote::is_rejected_as_behind(&e.message()) {
                    app.show_failure(failed, &e, App::remote_note(&e.message()));
                } else if !is_head {
                    let note = lf!(
                        "{name} has commits {local} doesn't. Check out {local} and pull them first, then push again.",
                        "{name} 有 {local} 没有的提交。请先检出 {local} 并拉取它们，再推送。"
                    );
                    app.show_failure(failed, &e, Some(note));
                } else {
                    let then = if set_upstream { AfterPull::PushAndFollow } else { AfterPull::Push };
                    app.ask_how_to_pull(App::rejected_push(&name, e.message()), local, Some(target), name, false, then, id);
                }
            },
        );
    }

    // MARK: Pulling

    /// Update Project from a menu or its shortcut: says where from, which can be changed, and pulls on Enter. The buttons
    /// that name the commits waiting (↓3) pull at once. A branch that follows none goes straight to picking one.
    /// `source`: None for the branch it follows.
    pub fn ask_to_pull(&mut self, source: Option<RemoteBranch>, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(branch) = p.status.branch.clone() else {
            self.show_toast(l("No branch is checked out (detached HEAD) · nothing to pull into", "当前不在任何分支上（游离 HEAD）· 无法拉取"));
            return;
        };
        if let Some(operation) = p.status.operation {
            let command = operation.command();
            self.show_toast(lf!("Finish or abort the {command} first", "请先完成或中止当前的 {command}"));
            return;
        }
        let (url, upstream) = (p.url.clone(), p.status.upstream.clone());
        let (current, follows) = (branch.clone(), upstream.is_some());
        self.jobs.spawn(
            move || {
                let source = source.filter(|s| !follows || followed_branch(&current, &url).as_ref() != Some(s));
                let incoming = match &source {
                    Some(s) => history_edits::commits(&[&format!("HEAD..{}", s.full_ref())], &url, 50),
                    None if follows => history_edits::incoming_commits(&url, 50),
                    None => Vec::new(),
                };
                let has_remotes = source.is_some() || follows || !remote::remotes(&url).is_empty();
                (source, incoming, has_remotes)
            },
            move |app: &mut App, (source, incoming, has_remotes): (Option<RemoteBranch>, Vec<Commit>, bool)| {
                let Some(name) = source.as_ref().map(|s| s.name()).or_else(|| upstream.clone()) else {
                    if has_remotes {
                        app.pick_remote_branch(RemoteBranchUse::Pull, id);
                    } else {
                        app.show_toast(l("This repository has no remote to pull from", "这个仓库没有可拉取的远程"));
                    }
                    return;
                };
                let title = lf!("Pull {name} into {branch}?", "把 {name} 拉取到 {branch}？");
                let mut message = if incoming.is_empty() {
                    l("Nothing new as of the last fetch. The pull fetches first.", "上次获取时没有新提交，拉取时会先重新获取。")
                } else {
                    l(
                        "New as of the last fetch. The pull fetches first, so there may be more.",
                        "下面是上次获取时的新提交；拉取时会先重新获取，可能还有更多。",
                    )
                };
                if let (Some(_), Some(upstream)) = (&source, &upstream) {
                    message += &lf!(" {branch} goes on following {upstream}.", "{branch} 仍然跟踪 {upstream}。");
                }
                let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowDownload, title, l("Pull", "拉取")).message(message);
                (request.items, request.hidden_count) = commit_items(&incoming, 5, Icon::Circle);
                request.target = Some(DialogTarget {
                    label: l("From", "来自"),
                    title: name,
                    on_change: Box::new(move |app: &mut App| app.pick_remote_branch(RemoteBranchUse::Pull, id)),
                });
                app.ask(request.confirm(move |app| app.pull_project_from(id, PullMode::Configured, false, source)));
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::search::QuickItem;
    use crate::app::settings::Settings;
    use crate::app::{MenuItem, Popup};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn commit(dir: &Path, file: &str, subject: &str) {
        std::fs::write(dir.join(file), format!("{subject}\n")).unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", subject]);
    }

    fn identify(dir: &Path) {
        for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            git(dir, &["config", key, value]);
        }
    }

    struct Shop {
        _dir: tempfile::TempDir,
        root: PathBuf,
        shop: PathBuf,
        app: App,
    }

    /// A clone of a bare origin with main and release, main followed; and an empty remote beside it, not added yet.
    fn shop() -> Shop {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for bare in ["origin.git", "mirror.git"] {
            git(&root, &["init", "-q", "--bare", "-b", "main", bare]);
        }
        git(&root, &["clone", "-q", "origin.git", "shop"]);
        let shop = root.join("shop");
        identify(&shop);
        git(&shop, &["switch", "-q", "-C", "main"]);
        commit(&shop, "a.txt", "Start");
        git(&shop, &["push", "-q", "-u", "origin", "main"]);
        git(&shop, &["push", "-q", "origin", "main:release"]);
        let mut app = App::new(Settings::load(&root.join("settings.ini")));
        app.projects = vec![Project::new(1, shop.clone())];
        app.next_project_id = 2;
        app.selected = Some(1);
        let mut s = Shop { _dir: dir, root, shop, app };
        s.read();
        s
    }

    impl Shop {
        fn wait(&mut self, what: &str, done: impl Fn(&App) -> bool) {
            for _ in crate::patience() {
                self.app.tick();
                self.app.drain_events();
                if done(&self.app) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // What the window says instead: a failure met once on a slow computer is not met again soon.
            let (app, p) = (&self.app, &self.app.projects[0]);
            let toast = app.toast.as_ref().map(|t| t.text.clone());
            let dialog = app.dialog.as_ref().map(|d| (d.title.clone(), d.message.clone(), d.output.clone()));
            panic!("timed out: {what}; doing {:?}, committing {}, follows {:?}, toast {toast:?}, dialog {dialog:?}", p.activity, p.is_committing, p.status.upstream);
        }

        fn read(&mut self) {
            self.app.projects[0].refresh();
            self.wait("read", |a| !a.projects[0].is_being_read() && a.projects[0].status.branch.is_some());
        }

        /// The picker's rows, once read: "name", or "+name" for a new one.
        fn rows(&mut self) -> Vec<String> {
            self.wait("the picker", |a| {
                a.popup == Some(Popup::QuickOpen) && a.quick_open.scope == QuickOpenMode::RemoteBranches && !a.quick_open.is_indexing
            });
            self.listed()
        }

        fn listed(&self) -> Vec<String> {
            let name = |item: &QuickItem| match item {
                QuickItem::Ref { r, .. } => r.short_name.clone(),
                QuickItem::NewRemoteBranch(t) => format!("+{}", t.name()),
                _ => "?".into(),
            };
            self.app.quick_open.items.iter().map(name).collect()
        }

        fn typed(&mut self, text: &str) -> Vec<String> {
            self.app.quick_open.field.set_text(text);
            self.app.update_quick_open();
            self.listed()
        }

        fn pick(&mut self, row: &str) {
            let at = self.listed().iter().position(|r| r == row).unwrap_or_else(|| panic!("{row} in {:?}", self.listed()));
            self.app.activate_quick_item(Some(at));
        }

        fn asked(&mut self, target: &str) {
            self.wait(target, |a| a.dialog.as_ref().and_then(|d| d.target.as_ref()).is_some_and(|t| t.title == target));
        }

        fn told(&mut self, text: &str) {
            self.wait(text, |a| a.toast.as_ref().is_some_and(|t| t.text.contains(text)) && a.projects[0].activity.is_none());
        }

        /// Someone else's commit on `branch` of origin.
        fn commit_elsewhere(&self, file: &str, subject: &str, branch: &str) {
            let other = self.root.join("other");
            if !other.exists() {
                git(&self.root, &["clone", "-q", "origin.git", "other"]);
                identify(&other);
            }
            git(&other, &["fetch", "-q"]);
            git(&other, &["switch", "-q", branch]);
            git(&other, &["merge", "-q", "--ff-only", &format!("origin/{branch}")]);
            commit(&other, file, subject);
            git(&other, &["push", "-q", "origin", branch]);
        }

        /// `theirs` is on the remote's main and `mine` here; both are known here unless `fetched` is false (#223).
        fn part(&mut self, theirs: &str, mine: &str, file: &str, fetched: bool) {
            self.commit_elsewhere("theirs.txt", theirs, "main");
            if fetched {
                git(&self.shop, &["fetch", "-q"]);
            }
            commit(&self.shop, file, mine);
            self.read();
            (self.app.toast, self.app.dialog) = (None, None);
        }

        /// Merge or rebase, for a pull.
        fn asked_how(&mut self) {
            self.wait("how to pull", |a| a.dialog.as_ref().is_some_and(|d| !d.choices.is_empty()) && a.projects[0].activity.is_none());
        }

        fn answer(&mut self, way: PullMode) {
            self.app.dialog.as_mut().unwrap().choice = usize::from(way == PullMode::Rebase);
            self.app.answer_dialog(true);
        }

        fn toast(&self) -> String {
            self.app.toast.as_ref().unwrap().text.clone()
        }

        fn there(&self, branch: &str) -> String {
            git(&self.root.join("origin.git"), &["rev-parse", branch])
        }

        fn pushed(&self) -> Vec<String> {
            git(&self.root.join("origin.git"), &["log", "--topo-order", "--format=%s", "main"]).lines().map(str::to_string).collect()
        }

        /// The other remote, by a path from the clone: Windows' `\\?\C:\…` for the whole path is no address to git.
        fn add_mirror(&self) {
            git(&self.shop, &["remote", "add", "mirror", "../mirror.git"]);
        }

        fn upstream(&self) -> String {
            git(&self.shop, &["rev-parse", "--abbrev-ref", "@{upstream}"])
        }

        fn items(&self) -> Vec<String> {
            self.app.dialog.as_ref().unwrap().items.iter().filter(|i| !i.is_header).map(|i| i.title.clone()).collect()
        }

        fn ticked(&self) -> Option<bool> {
            self.app.dialog.as_ref().unwrap().option.as_ref().map(|o| o.is_on)
        }
    }

    /// A branch moved back (reset) has nothing to push, but the remote can be made to follow it, or the commits brought back
    /// (#228). One that is only behind says so, as ever.
    #[test]
    fn a_branch_moved_back_is_force_pushed_or_pulled() {
        let mut s = shop();
        git(&s.shop, &["switch", "-q", "-c", "feature"]);
        commit(&s.shop, "b.txt", "One");
        commit(&s.shop, "c.txt", "Two");
        git(&s.shop, &["push", "-q", "-u", "origin", "feature"]);
        git(&s.shop, &["reset", "-q", "--hard", "HEAD~1"]);
        let ask = |s: &mut Shop| {
            s.read();
            (s.app.toast, s.app.dialog) = (None, None);
            s.app.push_project_asking(1, true);
        };
        ask(&mut s);
        s.wait("asked", |a| a.dialog.is_some());
        assert_eq!(s.app.dialog.as_ref().unwrap().confirm_title, l("Pull", "拉取"));
        assert_eq!(s.app.dialog.as_ref().unwrap().alternate_title, Some(l("Force Push…", "强制推送…")));
        assert_eq!(s.items(), ["Two"]);
        let two = s.there("feature");
        s.app.answer_dialog_alternate();
        s.wait("asked again", |a| a.dialog.as_ref().is_some_and(|d| d.confirm_title == l("Force Push", "强制推送")));
        assert_eq!(s.items(), ["Two"]);
        assert_eq!(s.there("feature"), two, "nothing before that is answered");
        s.app.answer_dialog(true);
        s.told("origin/feature");
        assert_eq!(s.there("feature"), git(&s.shop, &["rev-parse", "HEAD"]));

        // Moved back by mistake: a pull brings them here again.
        commit(&s.shop, "d.txt", "Three");
        git(&s.shop, &["push", "-q"]);
        git(&s.shop, &["reset", "-q", "--hard", "HEAD~1"]);
        ask(&mut s);
        s.wait("asked", |a| a.dialog.as_ref().is_some_and(|d| d.alternate_title.is_some()));
        s.app.answer_dialog(true);
        let here = s.shop.clone();
        s.wait("pulled", |a| git(&here, &["log", "-1", "--format=%s"]) == "Three" && a.projects[0].activity.is_none());

        // Someone else's commit, which was never here.
        s.commit_elsewhere("e.txt", "Theirs", "feature");
        git(&s.shop, &["fetch", "-q"]);
        ask(&mut s);
        s.told("origin/feature");
        assert!(s.app.dialog.is_none());
    }

    /// main is force-pushed only once Settings allows it; where it was rewritten, the dialog says where that is (#228).
    #[test]
    fn settings_say_whether_main_can_be_force_pushed() {
        let mut s = shop();
        let ask = |s: &mut Shop| {
            s.read();
            (s.app.toast, s.app.dialog) = (None, None);
            s.app.push_project_asking(1, true);
            s.wait("asked", |a| a.dialog.is_some());
        };
        // Both moved on, and nothing was rewritten: no word of it.
        s.part("Theirs", "Mine", "mine.txt", true);
        ask(&mut s);
        let asked = s.app.dialog.as_ref().unwrap();
        assert!(asked.alternate_title.is_none() && !asked.message.contains("Git"), "{}", asked.message);

        git(&s.shop, &["pull", "-q", "--rebase"]);
        git(&s.shop, &["push", "-q"]);
        git(&s.shop, &["commit", "-q", "--amend", "-m", "Mine, reworded"]);
        ask(&mut s);
        let asked = s.app.dialog.as_ref().unwrap();
        assert_eq!((asked.alternate_title.clone(), asked.choices.len()), (Some(l("Git Settings…", "Git 设置…")), 2));
        git(&s.shop, &["reset", "-q", "--hard", "HEAD~1"]);
        ask(&mut s);
        assert_eq!(s.items(), ["Mine"]);
        assert!(s.app.dialog.as_ref().unwrap().message.contains(&l("unless Settings › Git allows it", "除非在 设置 → Git 里允许")));
        s.app.answer_dialog_alternate();
        assert_eq!((s.app.popup, s.app.settings_section), (Some(Popup::Settings), crate::app::settings::SettingsSection::Git));
        s.app.dismiss_popup(true);

        s.app.settings.force_push_protected = true;
        ask(&mut s);
        assert_eq!(s.app.dialog.as_ref().unwrap().alternate_title, Some(l("Force Push…", "强制推送…")));
        s.app.answer_dialog_alternate();
        s.app.answer_dialog(true);
        s.told("origin/main");
        assert_eq!(s.there("main"), git(&s.shop, &["rev-parse", "HEAD"]));
        // Kept for the next start.
        s.app.settings.save();
        assert!(Settings::load(&s.root.join("settings.ini")).force_push_protected);
    }

    /// The tags on a commit are in its menu, each with a menu of its own (#228).
    #[test]
    fn a_commits_menu_has_its_tags() {
        let mut s = shop();
        git(&s.shop, &["tag", "v1"]);
        git(&s.shop, &["tag", "-a", "-m", "Second", "v2"]);
        s.add_mirror();
        s.app.projects[0].load_log(true, 0, None);
        s.wait("the log", |a| a.projects[0].commits.len() == 1 && a.projects[0].remote_names.len() == 2);
        let commit = s.app.projects[0].commits[0].clone();
        fn tags(items: Vec<MenuItem>) -> Vec<MenuItem> {
            items.into_iter().filter(|i| i.submenu.is_some() && i.title.contains('v')).collect()
        }
        let titles = |items: &[MenuItem]| items.iter().filter(|i| !i.separator).map(|i| i.title.clone()).collect::<Vec<_>>();
        let mut found = tags(s.app.log_commit_menu(&commit, 1));
        found.sort_by(|a, b| a.title.cmp(&b.title));
        assert_eq!(titles(&found), [l("Tag v1", "标签 v1"), l("Tag v2", "标签 v2")]);
        let beside = found[1].submenu.clone().unwrap();
        let expected = [
            l("Push to mirror", "推送到 mirror"),
            l("Push to origin", "推送到 origin"),
            l("Delete", "删除"),
            l("Delete from mirror…", "从 mirror 删除…"),
            l("Delete from origin…", "从 origin 删除…"),
        ];
        assert_eq!(titles(&beside(&mut s.app)), expected);
        let choose = |s: &mut Shop, title: &str| {
            let item = beside(&mut s.app).into_iter().find(|i| i.title == title).unwrap();
            (item.action.unwrap())(&mut s.app);
        };
        let origin = s.root.join("origin.git");
        choose(&mut s, &expected[1]);
        s.told("v2");
        assert_eq!(git(&origin, &["tag"]), "v2");
        choose(&mut s, &expected[4]);
        s.app.answer_dialog(true);
        s.wait("deleted there", |a| git(&origin, &["tag"]).is_empty() && a.projects[0].activity.is_none());
        assert_eq!(git(&s.shop, &["tag"]), "v1\nv2", "the one here stays");
        choose(&mut s, &expected[2]);
        let here = s.shop.clone();
        s.wait("deleted here", |a| git(&here, &["tag"]) == "v1" && a.projects[0].activity.is_none());

        // A commit with very many says how many are not in the menu.
        let mut many = commit;
        many.refs = (1..=12).map(|n| format!("tag: refs/tags/r{n}")).collect();
        let long = App::tag_items(&many, Vec::new(), 1);
        assert_eq!(long.len(), 11);
        assert!(long[10].submenu.is_none() && long[10].title.contains('2') && !long[10].enabled);
        let first = long[0].submenu.clone().unwrap();
        assert_eq!(titles(&first(&mut s.app)), [l("Delete", "删除")], "with no remote there is only Delete");
    }

    /// The commit button does what was last picked in its menu (#121), also after a restart.
    #[test]
    fn the_commit_button_goes_on_with_the_way_last_picked() {
        fn commit_as(s: &mut Shop, subject: &str, pushed: bool, start: fn(&mut App)) {
            std::fs::write(s.shop.join("a.txt"), format!("{subject}\n")).unwrap();
            s.read();
            s.app.projects[0].commit_message.set_text(subject);
            start(&mut s.app);
            s.wait(subject, |a| !a.projects[0].is_committing && a.projects[0].commit_message.text.is_empty());
            assert_eq!(git(&s.shop, &["log", "-1", "--format=%s"]), subject);
            if pushed {
                let origin = s.root.join("origin.git");
                s.wait("the push", |a| a.projects[0].activity.is_none() && git(&origin, &["log", "-1", "--format=%s", "main"]) == subject);
            }
        }
        let mut s = shop();
        s.app.settings.confirm_commit_push = false;
        commit_as(&mut s, "Kept here", false, |a| a.commit_as_usual());
        commit_as(&mut s, "Sent", true, |a| a.commit_from_menu(true));
        assert!(Settings::load(&s.root.join("settings.ini")).commit_then_push);
        commit_as(&mut s, "Sent as well", true, |a| a.commit_as_usual());
        commit_as(&mut s, "Kept again", false, |a| a.commit_from_menu(false));
        assert!(!Settings::load(&s.root.join("settings.ini")).commit_then_push);
        // The shortcut for the other way changes nothing for the button.
        commit_as(&mut s, "Sent once", true, |a| a.commit_current(true));
        commit_as(&mut s, "Kept as before", false, |a| a.commit_as_usual());
        std::thread::sleep(Duration::from_millis(300));
        s.app.drain_events();
        assert_eq!(git(&s.root.join("origin.git"), &["log", "-1", "--format=%s", "main"]), "Sent once");
    }

    /// The Push button over the changes (#163) asks, or pushes at once to the branch it follows, as the setting for Commit
    /// and Push says. A new branch is asked about either way, and so is every push from a menu.
    #[test]
    fn the_panels_push_button_goes_by_the_setting_for_commit_and_push() {
        let mut s = shop();
        let origin = s.root.join("origin.git");
        commit(&s.shop, "b.txt", "Second");
        s.read();
        s.app.push_from_panel(1);
        s.asked("origin/main");
        s.app.answer_dialog(false);
        s.app.settings.confirm_commit_push = false;
        // Pressed twice: pushed once, and no word about the other.
        s.app.push_from_panel(1);
        s.app.push_from_panel(1);
        s.told(&l("Pushed 1 commit to origin/main", "已推送 1 个提交到 origin/main"));
        std::thread::sleep(Duration::from_millis(400));
        s.app.drain_events();
        assert!(s.app.toast.as_ref().unwrap().text.contains(&l("Pushed 1 commit", "已推送 1 个提交")));
        assert!(s.app.dialog.is_none());
        assert_eq!(git(&origin, &["log", "-1", "--format=%s", "main"]), "Second");

        commit(&s.shop, "c.txt", "Third");
        s.read();
        s.app.push_project(1);
        s.asked("origin/main");
        s.app.answer_dialog(false);
        s.app.push_from_panel(1);
        s.wait("the next one", |a| a.projects[0].activity.is_none() && git(&origin, &["log", "-1", "--format=%s", "main"]) == "Third");

        // Someone else's commits come first, and a new branch has nowhere to go yet.
        s.commit_elsewhere("theirs.txt", "Theirs", "main");
        git(&s.shop, &["fetch", "-q"]);
        commit(&s.shop, "d.txt", "Fourth");
        s.read();
        s.app.push_from_panel(1);
        s.wait("asked to pull", |a| a.dialog.is_some());
        s.app.answer_dialog(false);
        assert_eq!(git(&origin, &["log", "-1", "--format=%s", "main"]), "Theirs");
        git(&s.shop, &["switch", "-q", "-c", "topic"]);
        s.read();
        s.app.push_from_panel(1);
        s.asked("origin/topic");
    }

    #[test]
    fn pushing_to_another_branch_leaves_the_one_it_follows() {
        let mut s = shop();
        commit(&s.shop, "b.txt", "Second");
        s.read();
        s.app.push_project(1);
        s.asked("origin/main");
        assert_eq!(s.ticked(), None);
        s.app.change_dialog_target();
        assert_eq!(s.rows(), ["origin/main", "origin/release"]);
        s.pick("origin/release");
        s.asked("origin/release");
        assert_eq!(s.items(), ["Second", "b.txt"]);
        assert_eq!(s.ticked(), Some(false));
        s.app.answer_dialog(true);
        s.told("origin/release");
        let head = git(&s.shop, &["rev-parse", "HEAD"]);
        assert_eq!(git(&s.root.join("origin.git"), &["rev-parse", "release"]), head);
        assert_ne!(git(&s.root.join("origin.git"), &["rev-parse", "main"]), head, "only the one picked");
        assert_eq!(s.upstream(), "origin/main");

        // Level with it now: nothing to push there, and the way to another branch.
        s.app.toast = None;
        s.app.push_to("main".into(), RemoteBranch::new("origin", "release"), 1);
        s.told("origin/release");
        assert!(s.app.toast.as_ref().unwrap().action.is_some());
        assert!(s.app.dialog.is_none());
    }

    /// "New Tag…" in Find Action (#158): the last commit gets it, and so does the remote when ticked.
    #[test]
    fn the_tag_command_tags_the_last_commit_and_pushes_it_when_ticked() {
        let mut s = shop();
        let command = crate::app::commands::default_commands(&s.app).into_iter().find(|c| c.id == "git.newTag").unwrap();
        assert!(command.shortcut.is_none(), "no key until the user gives it one");
        assert!(command.title.to_lowercase().contains("tag"), "what is typed in Find Action, whichever the language");
        commit(&s.shop, "b.txt", "Second");
        let head = git(&s.shop, &["rev-parse", "HEAD"]);
        (command.action)(&mut s.app);
        s.wait("asked", |a| a.dialog.is_some());
        let dialog = s.app.dialog.as_mut().unwrap();
        assert!(dialog.title.contains(&head[..7]) && dialog.message == "Second");
        dialog.input.as_mut().unwrap().field.set_text("v1.0");
        assert!(!std::mem::replace(&mut dialog.option.as_mut().unwrap().is_on, true));
        s.app.answer_dialog(true);
        s.told("v1.0");
        assert_eq!(git(&s.shop, &["rev-parse", "v1.0"]), head);
        assert_eq!(git(&s.root.join("origin.git"), &["rev-parse", "v1.0"]), head);

        // Nothing to tag in a repository without a commit.
        git(&s.root, &["init", "-q", "-b", "main", "empty"]);
        s.app.projects = vec![Project::new(1, s.root.join("empty"))];
        s.read();
        s.app.toast = None;
        (command.action)(&mut s.app);
        s.wait("told", |a| a.toast.is_some());
        assert_eq!(s.app.toast.as_ref().unwrap().text, l("There are no commits yet", "还没有提交"));
        assert!(s.app.dialog.is_none());
    }

    #[test]
    fn a_new_branch_is_typed_and_followed_when_ticked() {
        let mut s = shop();
        s.add_mirror();
        let mirror = s.root.join("mirror.git");
        // Nothing to push to the one it follows; the message leads on.
        s.app.push_project(1);
        s.told("origin/main");
        let on = s.app.toast.take().and_then(|t| t.action).unwrap();
        (on.handler)(&mut s.app);
        assert_eq!(s.rows(), ["+mirror/main", "origin/main", "origin/release"], "its own name, where that does not exist");
        assert_eq!(s.typed("topic/x"), ["+origin/topic/x", "+mirror/topic/x"]);
        assert!(s.typed("bad..name").is_empty());
        assert_eq!(s.typed("mirror/topic/x"), ["+mirror/topic/x"]);
        s.pick("+mirror/topic/x");
        s.asked("mirror/topic/x");
        assert_eq!(s.ticked(), Some(false));
        s.app.dialog.as_mut().unwrap().option.as_mut().unwrap().is_on = true;
        s.app.answer_dialog(true);
        s.told("mirror/topic/x");
        assert_eq!(git(&mirror, &["rev-parse", "topic/x"]), git(&s.shop, &["rev-parse", "HEAD"]));
        assert_eq!(s.upstream(), "mirror/topic/x");
    }

    #[test]
    fn several_remotes_and_no_upstream_asks_which_rather_than_giving_up() {
        let mut s = shop();
        git(&s.shop, &["remote", "rename", "origin", "home"]);
        s.add_mirror();
        git(&s.shop, &["switch", "-q", "-c", "topic"]);
        s.read();
        s.app.push_project(1);
        assert_eq!(s.rows(), ["+home/topic", "+mirror/topic", "home/main", "home/release"]);
        s.pick("+mirror/topic");
        s.asked("mirror/topic");
        assert_eq!(s.ticked(), Some(true), "it follows none yet");
        s.app.answer_dialog(true);
        s.told("mirror/topic");
        assert_eq!(s.upstream(), "mirror/topic");
    }

    #[test]
    fn a_target_with_commits_of_its_own_is_pulled_first() {
        let mut s = shop();
        s.commit_elsewhere("theirs.txt", "Theirs", "release");
        git(&s.shop, &["fetch", "-q"]);
        git(&s.shop, &["config", "pull.rebase", "false"]);
        commit(&s.shop, "b.txt", "Mine");
        s.read();
        s.app.push_to("main".into(), RemoteBranch::new("origin", "release"), 1);
        s.asked("origin/release");
        assert_eq!(s.items(), ["Theirs"]);
        assert!(s.app.dialog.as_ref().unwrap().alternate_title.is_none(), "no force push here");
        assert_eq!(s.app.dialog.as_ref().unwrap().confirm_title, l("Pull and Push", "拉取并推送"));
        s.app.answer_dialog(true);
        s.told("origin/release");
        assert!(s.shop.join("theirs.txt").exists());
        assert_eq!(s.toast(), l("Pulled · Pushed main to origin/release", "已拉取 · 已把 main 推送到 origin/release"));
        assert_eq!(s.there("release"), git(&s.shop, &["rev-parse", "HEAD"]));
        assert_eq!(s.upstream(), "origin/main");

        // Nothing of its own to push there: a plain pull, which only moves the branch forward.
        s.commit_elsewhere("more.txt", "More", "release");
        git(&s.shop, &["fetch", "-q"]);
        (s.app.toast, s.app.dialog) = (None, None);
        s.app.push_to("main".into(), RemoteBranch::new("origin", "release"), 1);
        s.asked("origin/release");
        let dialog = s.app.dialog.as_ref().unwrap();
        assert!(dialog.choices.is_empty() && dialog.confirm_title == l("Pull", "拉取"));
        s.app.answer_dialog(true);
        s.told("origin/release");
        assert_eq!(s.toast(), l("Pulled 1 commit from origin/release", "已从 origin/release 拉取 1 个提交"));
    }

    // MARK: Both sides have commits (#223)

    #[test]
    fn a_push_onto_new_commits_pulls_the_way_picked_and_goes_on() {
        let mut s = shop();
        s.part("Theirs", "Mine", "mine.txt", true);
        s.app.push_project(1);
        s.asked_how();
        assert_eq!(s.items(), ["Theirs"]);
        let dialog = s.app.dialog.as_ref().unwrap();
        assert_eq!(dialog.confirm_title, l("Pull and Push", "拉取并推送"));
        assert_eq!(dialog.choices.iter().map(|c| c.title.clone()).collect::<Vec<_>>(), [l("Merge", "合并"), l("Rebase", "变基")]);
        assert_eq!(dialog.choice, 0, "git's own way");
        s.answer(PullMode::Rebase);
        s.told("origin/main");
        assert_eq!(s.toast(), l("Pulled · Pushed 1 commit to origin/main", "已拉取 · 已推送 1 个提交到 origin/main"));
        assert_eq!(s.pushed(), ["Mine", "Theirs", "Start"]);
        assert_eq!(s.there("main"), git(&s.shop, &["rev-parse", "HEAD"]));
        // Git for Windows says pull.rebase=false for the whole computer.
        let kept = if remote::configured_pull("main", &s.shop).is_none() { "none" } else { "merge" };
        assert_eq!(Settings::load(&s.root.join("settings.ini")).pulls_otherwise, [kept], "kept");

        s.part("Theirs 2", "Mine 2", "mine.txt", true);
        s.app.push_project(1);
        s.asked_how();
        assert_eq!(s.app.dialog.as_ref().unwrap().choice, 1, "as the last time");
        s.answer(PullMode::Merge);
        s.told("origin/main");
        assert_eq!(s.toast(), l("Pulled · Pushed 2 commits to origin/main", "已拉取 · 已推送 2 个提交到 origin/main"));
        assert_eq!(git(&s.root.join("origin.git"), &["rev-list", "--merges", "--count", "main"]), "1");
        assert!(s.app.settings.pulls_otherwise.is_empty());
    }

    /// Someone switched branches in a terminal while the question stood there.
    #[test]
    fn nothing_is_pulled_into_another_branch_than_the_one_asked_about() {
        let mut s = shop();
        s.part("Theirs", "Mine", "mine.txt", true);
        for elsewhere in [false, true] {
            if elsewhere {
                s.app.push_to("main".into(), RemoteBranch::new("origin", "main"), 1);
            } else {
                s.app.push_project(1);
            }
            s.asked_how();
            git(&s.shop, &["switch", "-q", "-C", "topic", "--track", "origin/release"]);
            s.read();
            let head = git(&s.shop, &["rev-parse", "HEAD"]);
            s.app.toast = None;
            s.answer(PullMode::Rebase);
            assert_eq!(s.toast(), l("main is no longer checked out · nothing was pulled", "已经不在 main 分支上 · 没有拉取"));
            assert!(s.app.projects[0].activity.is_none());
            assert_eq!(git(&s.shop, &["rev-parse", "HEAD"]), head);
            git(&s.shop, &["switch", "-q", "main"]);
            s.read();
        }
    }

    #[test]
    fn a_pull_that_stops_at_conflicts_pushes_nothing() {
        let mut s = shop();
        s.part("Theirs", "Mine", "theirs.txt", true);
        let there = s.there("main");
        for (way, command) in [(PullMode::Merge, "merge"), (PullMode::Rebase, "rebase")] {
            s.app.dialog = None;
            s.app.push_project(1);
            s.asked_how();
            s.answer(way);
            s.wait("stopped", |a| a.dialog.is_some() && a.projects[0].activity.is_none());
            let dialog = s.app.dialog.as_ref().unwrap();
            assert_eq!(dialog.title, l("The pull stopped at conflicts", "拉取在冲突处停下了"));
            assert!(dialog.message.contains(&l("Nothing was pushed yet", "还没有推送")), "{}", dialog.message);
            assert_eq!(s.there("main"), there);
            git(&s.shop, &[command, "--abort"]);
            s.read();
        }
    }

    #[test]
    fn a_push_turned_away_goes_on_after_the_pull() {
        let mut s = shop();
        // Not fetched: the push finds out.
        s.part("Theirs", "Mine", "mine.txt", false);
        s.app.push_project(1);
        s.asked("origin/main");
        assert!(s.app.dialog.as_ref().unwrap().choices.is_empty());
        s.app.answer_dialog(true);
        s.asked_how();
        assert!(s.app.dialog.as_ref().unwrap().output.is_some());
        s.answer(PullMode::Rebase);
        s.told("origin/main");
        assert_eq!(s.pushed(), ["Mine", "Theirs", "Start"]);

        // To a new branch's name that someone took meanwhile, and which this one was to follow.
        commit(&s.shop, "mine.txt", "Mine 2");
        git(&s.root.join("other"), &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
        s.commit_elsewhere("else.txt", "Else", "topic");
        (s.app.toast, s.app.dialog) = (None, None);
        s.app.push_to("main".into(), RemoteBranch::new("origin", "topic"), 1);
        s.asked("origin/topic");
        s.app.dialog.as_mut().unwrap().option.as_mut().unwrap().is_on = true;
        s.app.answer_dialog(true);
        s.asked_how();
        assert_eq!(s.app.dialog.as_ref().unwrap().choice, 1);
        s.app.answer_dialog(true);
        s.told("origin/topic");
        assert_eq!(s.there("topic"), git(&s.shop, &["rev-parse", "HEAD"]));
        assert_eq!(s.upstream(), "origin/topic");
    }

    #[test]
    fn local_changes_in_the_way_are_asked_about_and_the_push_goes_on() {
        let mut s = shop();
        s.part("Theirs", "Mine", "mine.txt", true);
        std::fs::write(s.shop.join("a.txt"), "changed here\n").unwrap();
        s.read();
        s.app.push_project(1);
        s.asked_how();
        s.answer(PullMode::Rebase);
        s.wait("in the way", |a| a.dialog.as_ref().is_some_and(|d| d.output.is_some()) && a.projects[0].activity.is_none());
        s.app.answer_dialog(true);
        s.told("origin/main");
        assert_eq!(s.pushed(), ["Mine", "Theirs", "Start"]);
        assert_eq!(git(&s.shop, &["diff", "--name-only"]), "a.txt");
    }

    #[test]
    fn a_pull_asks_the_same_and_pushes_nothing() {
        let mut s = shop();
        s.part("Theirs", "Mine", "mine.txt", true);
        for forward_only in [false, true] {
            if forward_only {
                git(&s.shop, &["config", "pull.ff", "only"]);
            } else if remote::configured_pull("main", &s.shop).is_some() {
                continue; // The computer's own settings answer, as below.
            }
            s.app.dialog = None;
            s.app.pull_project(1, PullMode::Configured, false);
            s.asked_how();
            let dialog = s.app.dialog.as_ref().unwrap();
            assert_eq!((dialog.choices.len(), dialog.confirm_title.clone()), (2, l("Pull", "拉取")));
        }
        let there = s.there("main");
        s.answer(PullMode::Merge);
        s.told("origin/main");
        assert_eq!(s.toast(), l("Pulled 1 commit from origin/main", "已从 origin/main 拉取 1 个提交"));
        assert_eq!(s.there("main"), there);

        // Where git's settings say how, a pull does it without a question.
        git(&s.shop, &["config", "--unset", "pull.ff"]);
        git(&s.shop, &["config", "pull.rebase", "false"]);
        s.part("Theirs 2", "Mine 2", "mine.txt", true);
        s.app.pull_project(1, PullMode::Configured, false);
        s.told("origin/main");
        assert_eq!(s.toast(), l("Pulled 1 commit from origin/main", "已从 origin/main 拉取 1 个提交"));
        assert!(s.app.dialog.is_none());
    }

    #[test]
    fn gits_settings_say_which_way_until_one_is_picked() {
        let mut s = shop();
        let read = |s: &Shop| remote::configured_pull("main", &s.shop);
        git(&s.shop, &["config", "pull.rebase", "false"]);
        assert_eq!(read(&s), Some(PullMode::Merge));
        git(&s.shop, &["config", "branch.main.rebase", "merges"]);
        assert_eq!(read(&s), Some(PullMode::Rebase), "the branch's own first");

        let ways = |s: &Shop| [None, Some(PullMode::Merge), Some(PullMode::Rebase)].map(|c| s.app.settings.pull_way(c));
        let (merge, rebase) = (PullMode::Merge, PullMode::Rebase);
        assert_eq!(ways(&s), [merge, merge, rebase]);
        s.app.settings.keep_pull_way(rebase, Some(merge));
        assert_eq!(ways(&s), [merge, rebase, rebase], "only where git's settings say the same");
        s.app.settings.keep_pull_way(rebase, Some(rebase));
        s.app.settings.keep_pull_way(rebase, Some(merge));
        assert_eq!(s.app.settings.pulls_otherwise, ["merge"]);
        s.app.settings.keep_pull_way(merge, Some(merge));
        assert_eq!(ways(&s), [merge, merge, rebase]);

        // "merges" keeps a merge of one's own, which a plain rebase would flatten.
        git(&s.shop, &["switch", "-q", "-c", "side"]);
        commit(&s.shop, "side.txt", "Side");
        git(&s.shop, &["switch", "-q", "main"]);
        git(&s.shop, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
        s.part("Theirs", "Mine", "mine.txt", true);
        s.app.push_project(1);
        s.asked_how();
        assert_eq!(s.app.dialog.as_ref().unwrap().choice, 1);
        s.app.answer_dialog(true);
        s.told("origin/main");
        assert_eq!(git(&s.root.join("origin.git"), &["log", "--merges", "--format=%s", "main"]), "Merge side");
    }

    #[test]
    fn a_pull_asks_where_from_and_can_pull_another_branch() {
        let mut s = shop();
        // Not fetched here yet: the pull itself brings it.
        s.commit_elsewhere("theirs.txt", "Theirs", "release");
        s.app.ask_to_pull(None, 1);
        s.asked("origin/main");
        assert!(s.items().is_empty());
        s.app.change_dialog_target();
        assert_eq!(s.rows(), ["origin/main", "origin/release"], "nothing new to make for a pull");
        assert!(s.typed("nowhere").is_empty());
        s.typed("");
        s.pick("origin/release");
        s.asked("origin/release");
        assert!(s.app.dialog.as_ref().unwrap().message.contains("origin/main"), "it says what the branch goes on following");
        s.app.answer_dialog(true);
        s.told("origin/release");
        assert_eq!(s.app.toast.as_ref().unwrap().text, l("Pulled 1 commit from origin/release", "已从 origin/release 拉取 1 个提交"));
        assert_eq!(git(&s.shop, &["log", "-1", "--format=%s"]), "Theirs");

        // Local changes in the way: put aside, and the same branch pulled again.
        s.commit_elsewhere("theirs.txt", "Theirs again", "release");
        std::fs::write(s.shop.join("theirs.txt"), "mine\n").unwrap();
        s.read();
        s.app.pull_project_from(1, PullMode::Configured, false, Some(RemoteBranch::new("origin", "release")));
        s.wait("in the way", |a| a.dialog.is_some());
        s.app.answer_dialog(true);
        s.wait("pulled again", |a| a.projects[0].activity.is_none() && a.dialog.is_some());
        assert_eq!(git(&s.shop, &["log", "-1", "--format=%s"]), "Theirs again");
    }

    #[test]
    fn a_branch_that_follows_none_picks_where_to_pull_from() {
        let mut s = shop();
        git(&s.shop, &["switch", "-q", "-c", "topic"]);
        s.read();
        s.app.ask_to_pull(None, 1);
        assert_eq!(s.rows(), ["origin/main", "origin/release"]);
        s.pick("origin/main");
        s.asked("origin/main");
    }

    #[test]
    fn the_commits_looked_at_in_the_log_are_pushed_where_they_were_to_go() {
        let mut s = shop();
        commit(&s.shop, "b.txt", "Second");
        s.read();
        let release = RemoteBranch::new("origin", "release");
        s.app.push_to("main".into(), release.clone(), 1);
        s.asked("origin/release");
        s.app.answer_dialog_alternate();
        let range = s.app.projects[0].log_range.as_ref().unwrap();
        assert_eq!(range.push, Some(("main".into(), release)));
        assert_eq!(range.exclude, "refs/remotes/origin/release");
    }
}
