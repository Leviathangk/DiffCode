//! Switching and creating branches, talking to remotes (fetch, pull, push), and finishing or abandoning a merge or
//! rebase that stopped for conflicts. Each step is git's own command, run as the user would in a terminal; nothing is
//! forced, and a refusal shows git's words.

use std::collections::HashSet;
use std::path::PathBuf;

use super::dialog::{DialogItem, DialogRequest, DialogStyle};
use super::project::{ProjectId, ProjectTab};
use super::pull_ways::AfterPull;
use super::push_targets::RemoteBranchUse;
use super::{App, MenuItem, Popup};
use crate::core::diff::{Content, DiffRequest};
use crate::core::git::{self, CancelToken, ChangeKind, Commit, FileChange};
use crate::core::history::{self, GitRef, RefKind};
use crate::core::history_edits::{self, PROTECTED_BRANCHES};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote::{self, ConflictSide, ConflictSides, PullMode, RemoteBranch};
use crate::core::util::file_name;
use crate::icons::Icon;

/// A checkout to try: run on a worker thread, again after Smart Checkout has put the local changes aside.
type Attempt = std::sync::Arc<dyn Fn(&std::path::Path) -> Result<(), String> + Send + Sync>;

pub(super) fn is_cancelled(e: &git::Error) -> bool {
    matches!(e, git::Error::Cancelled)
}

pub(super) fn commit_items(commits: &[Commit], limit: usize, icon: Icon) -> (Vec<DialogItem>, usize) {
    let items = commits
        .iter()
        .take(limit)
        .map(|c| DialogItem { title: c.subject.clone(), detail: c.short_hash(), kind: None, icon: Some(icon), ..Default::default() })
        .collect();
    (items, commits.len().saturating_sub(limit))
}

/// "4\t2" from `rev-list --left-right --count` → the right number.
fn behind_count(out: &str) -> usize {
    out.split_whitespace().last().and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// The work tree other than `here` that has `branch` ("refs/heads/x") checked out, as `git worktree list` says; one
/// whose folder is gone is left to git to explain.
pub fn worktree_holding<'a>(worktrees: &'a [git::Worktree], branch: &str, here: &std::path::Path) -> Option<&'a git::Worktree> {
    worktrees.iter().find(|w| w.branch.as_deref() == Some(branch) && !w.is_prunable && !same_folder(&w.path, here))
}

/// Git prints a work tree's real path; the project may have been added by a link to it.
fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    if super::same_path(a, b) {
        return true;
    }
    let local = !crate::core::ssh::is_remote(a) && !crate::core::ssh::is_remote(b);
    local && matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

/// Whether a push may replace the upstream's commits.
#[derive(Clone, Debug, PartialEq)]
enum ForcePush {
    /// Only while the remote branch is still at this commit.
    Offered { expected: String },
    /// A rewritten main or master, which Settings keeps from it: worth saying where that is changed (#228).
    Kept,
    No,
}

impl ForcePush {
    /// What a force push of `branch` may do. `was_reset`: the branch had some of its upstream's commits before.
    fn of(branch: &str, was_reset: bool, allow_protected: bool, dir: &std::path::Path) -> ForcePush {
        let Some((_, target)) = history_edits::upstream_target(branch, dir) else { return ForcePush::No };
        let is_protected = PROTECTED_BRANCHES.contains(&target.as_str()) || PROTECTED_BRANCHES.contains(&branch);
        if is_protected && !allow_protected {
            return if was_reset { ForcePush::Kept } else { ForcePush::No };
        }
        history::resolve_commit("@{upstream}", dir).map_or(ForcePush::No, |expected| ForcePush::Offered { expected })
    }
}

/// Why a rewritten main or master is not force-pushed.
fn kept_note(branch: &str) -> String {
    lf!("DiffCode doesn't force-push {branch} unless Settings › Git allows it.", "DiffCode 不会强制推送 {branch}，除非在 设置 → Git 里允许。")
}

impl App {
    // MARK: Running

    /// Runs `work` as the project's one branch or remote operation, named by its branch (`title`) until it ends.
    /// `cancellable`: a network operation, which the Git graph offers to stop; `work` gets the token to honour.
    pub fn run_activity<T: Send + 'static>(
        &mut self,
        title: String,
        cancellable: bool,
        id: ProjectId,
        work: impl FnOnce(&std::path::Path, &CancelToken) -> T + Send + 'static,
        done: impl FnOnce(&mut App, T) + 'static,
    ) {
        let Some(p) = self.project_mut(id) else { return };
        if let Some(running) = &p.activity {
            let running = running.clone();
            self.show_toast(lf!("Wait for “{running}” to finish", "请等“{running}”完成"));
            return;
        }
        let token = CancelToken::new();
        p.activity = Some(title);
        p.activity_cancel = cancellable.then(|| token.clone());
        let url = p.url.clone();
        // An automatic fetch of the same repository gives way first, so the two never contend for its refs.
        let gate = self.auto_fetch_give_way(&url);
        self.jobs.spawn(
            move || {
                let _waited = gate.as_ref().map(|g| g.lock());
                work(&url, &token)
            },
            move |app: &mut App, result: T| {
                if let Some(p) = app.project_mut(id) {
                    p.activity = None;
                    p.activity_cancel = None;
                }
                done(app, result);
            },
        );
    }

    pub fn cancel_activity(&mut self, id: ProjectId) {
        if let Some(token) = self.project(id).and_then(|p| p.activity_cancel.clone()) {
            token.cancel();
        }
    }

    /// HEAD or the branches moved: the lists, the tree and an open Git graph follow.
    pub fn after_branches_changed(&mut self, id: ProjectId) {
        let Some(p) = self.project_mut(id) else { return };
        p.invalidate_files();
        p.log_stale = true;
        p.refresh();
        if p.tab == ProjectTab::Log {
            p.load_log(true, 0, None);
        }
        if (self.popup == Some(Popup::GitGraph) || self.graph_is_open()) && self.git_graph.project == Some(id) {
            self.reload_git_graph();
        }
    }

    /// What to try when git could not reach or sign in to a remote.
    pub fn remote_note(message: &str) -> Option<String> {
        if message.contains("terminal prompts disabled")
            || message.contains("could not read Username")
            || message.contains("could not read Password")
            || message.contains("Authentication failed")
        {
            return Some(l(
                "Git could not ask for a password here. Run the same command once in a terminal, so that Git Credential Manager remembers it.",
                "Git 在这里无法询问密码。请在终端里运行一次同样的命令，让 Git 凭据管理器记住它。",
            ));
        }
        if message.contains("Permission denied (publickey") || message.contains("Host key verification failed") || message.contains("passphrase") {
            return Some(l(
                "SSH could not sign in on its own. Start the OpenSSH Authentication Agent service and add your key (ssh-add), or connect once in a terminal to accept the server's key.",
                "SSH 无法自动登录。请启动 OpenSSH Authentication Agent 服务并加入密钥（ssh-add），或在终端里连接一次以接受服务器指纹。",
            ));
        }
        None
    }

    // MARK: Checkout

    /// Switches to a branch. A remote branch gets a local branch of the same name that follows it, as in the IDE; a
    /// tag is checked out without a branch.
    pub fn checkout(&mut self, r: GitRef, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        match r.kind {
            RefKind::Local => {
                if r.is_head {
                    let name = &r.short_name;
                    self.show_toast(lf!("{name} is already checked out", "已经在 {name} 上"));
                    return;
                }
                let here = url.clone();
                self.jobs.spawn(
                    move || git::worktrees(&url),
                    move |app: &mut App, worktrees: Vec<git::Worktree>| {
                        let name = r.short_name.clone();
                        // Git checks a branch out in one work tree at a time (#131): there, it is the other one.
                        if let Some(there) = worktree_holding(&worktrees, &r.name, &here) {
                            app.go_to_worktree(there.path.clone(), name);
                            return;
                        }
                        let branch = name.clone();
                        app.switch_to(name, id, std::sync::Arc::new(move |dir| remote::switch_branch(&branch, dir).map_err(|e| e.message())));
                    },
                );
            }
            RefKind::Remote => {
                // "origin/feature/x" becomes "feature/x".
                let local = r.short_name.split_once('/').map(|(_, rest)| rest.to_string()).unwrap_or(r.short_name.clone());
                let here = url.clone();
                self.jobs.spawn(
                    move || (history::refs(&url).unwrap_or_default(), git::worktrees(&url)),
                    move |app: &mut App, (refs, worktrees): (Vec<GitRef>, Vec<git::Worktree>)| {
                        let remote_name = r.short_name.clone();
                        if let Some(existing) = refs.iter().find(|e| e.kind == RefKind::Local && e.short_name == local) {
                            if existing.upstream.as_deref() == Some(remote_name.as_str()) {
                                if existing.is_head {
                                    app.show_toast(lf!("{local} is already checked out", "已经在 {local} 上"));
                                } else if let Some(there) = worktree_holding(&worktrees, &existing.name, &here) {
                                    app.go_to_worktree(there.path.clone(), local);
                                } else {
                                    let branch = local.clone();
                                    app.switch_to(local, id, std::sync::Arc::new(move |dir| remote::switch_branch(&branch, dir).map_err(|e| e.message())));
                                }
                            } else {
                                // The name is taken by a branch that follows something else: pick another.
                                app.new_branch_from(Some(r.name.clone()), Some(remote_name.clone()), Some(remote_name), id);
                            }
                        } else {
                            let branch = local.clone();
                            app.switch_to(
                                local,
                                id,
                                std::sync::Arc::new(move |dir| remote::track_branch(&remote_name, &branch, dir).map_err(|e| e.message())),
                            );
                        }
                    },
                );
            }
            RefKind::Tag => self.checkout_revision(r.target.clone(), r.short_name.clone(), id),
        }
    }

    /// A branch to check out is checked out in another work tree of the repository, which git refuses (#131): that
    /// work tree's project is shown instead, added to the list if it was not there.
    pub fn go_to_worktree(&mut self, path: PathBuf, branch: String) {
        self.close_git_graph();
        if let Some((found, name)) = self.projects.iter().find(|p| same_folder(&p.url, &path)).map(|p| (p.id, p.name.clone())) {
            self.select(found);
            self.show_toast(lf!("{branch} is checked out in the work tree {name}: here it is", "{branch} 已在 worktree「{name}」里检出，已切换过去"));
        } else {
            let name = file_name(&path.to_string_lossy()).to_string();
            if crate::core::ssh::is_remote(&path) {
                // `add_projects` looks for folders on this computer. It goes under its repository once it is read.
                let id = self.install(path);
                self.select(id);
                self.look_inside(vec![id]);
            } else {
                self.add_projects(vec![path]);
            }
            self.show_toast(lf!("{branch} is checked out in the work tree {name}: added and opened", "{branch} 已在 worktree「{name}」里检出，已添加并切换过去"));
        }
    }

    /// Checks out a commit without a branch, after saying what that means.
    pub fn checkout_revision(&mut self, hash: String, title: String, id: ProjectId) {
        let request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Circle,
            lf!("Check out {title} without a branch?", "不带分支检出 {title}？"),
            l("Check Out", "检出"),
        )
        .message(l(
            "HEAD will point at the commit itself (a detached HEAD), to look at or build that version. Commits made there belong to no branch: create a branch first to keep them.",
            "HEAD 将直接指向这个提交（游离 HEAD），适合查看或构建这个版本。在这里做的提交不属于任何分支：要保留它们，请先新建分支。",
        ))
        .confirm(move |app| app.switch_to(title, id, std::sync::Arc::new(move |dir| remote::detach(&hash, dir).map_err(|e| e.message()))));
        self.ask(request);
    }

    pub fn new_branch(&mut self) {
        if let Some(id) = self.selected {
            self.new_branch_from(None, None, None, id);
        }
    }

    /// Asks for a name, then creates a branch at `start` (HEAD when None) and switches to it, local changes and all.
    /// `tracking`: a remote branch the new one follows.
    pub fn new_branch_from(&mut self, start: Option<String>, start_title: Option<String>, tracking: Option<String>, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        self.jobs.spawn(
            move || history::refs(&url).unwrap_or_default().into_iter().filter(|r| r.kind == RefKind::Local).map(|r| r.short_name).collect::<HashSet<_>>(),
            move |app: &mut App, existing: HashSet<String>| {
                let title = match &start_title {
                    Some(t) => lf!("New branch from {t}", "从 {t} 新建分支"),
                    None => l("New branch", "新建分支"),
                };
                let request = DialogRequest::new(DialogStyle::Info, Icon::Branch, title, l("Create", "创建"))
                    .message(l("It is checked out right away; your local changes come along.", "创建后立即检出，本地改动会一起带过去。"))
                    .with_input(l("Branch name", "分支名"), "", move |name| remote::branch_name_problem(name, &existing))
                    .answer(move |app, answer| {
                        let name = answer.text;
                        let branch = name.clone();
                        let attempt: Attempt = match tracking {
                            Some(tracking) => std::sync::Arc::new(move |dir| remote::track_branch(&tracking, &branch, dir).map_err(|e| e.message())),
                            None => std::sync::Arc::new(move |dir| remote::create_branch(&branch, start.as_deref(), dir).map_err(|e| e.message())),
                        };
                        app.switch_to(name, id, attempt);
                    });
                app.ask(request);
            },
        );
    }

    /// Runs a checkout. When local changes are in the way, offers to carry them over (Smart Checkout).
    fn switch_to(&mut self, title: String, id: ProjectId, attempt: Attempt) {
        let Some(p) = self.project(id) else { return };
        if let Some(operation) = p.status.operation {
            let command = operation.command();
            self.show_toast(lf!("Finish or abort the {command} first", "请先完成或中止当前的 {command}"));
            return;
        }
        if !self.viewer.save_edits() {
            return;
        }
        let run = attempt.clone();
        self.run_activity(
            lf!("Checking out {title}…", "正在检出 {title}…"),
            false,
            id,
            move |dir, _| run(dir),
            move |app, result| match result {
                Ok(()) => {
                    app.after_branches_changed(id);
                    app.show_toast(lf!("Checked out {title}", "已检出 {title}"));
                }
                Err(message) => {
                    let files = remote::overwritten_files(&message);
                    if !files.is_empty() && !message.contains("untracked working tree files") {
                        app.offer_smart_checkout(title, files, id, attempt);
                    } else {
                        app.show_failure(lf!("Could not check out {title}", "无法检出 {title}"), &message, None);
                    }
                }
            },
        );
    }

    fn offer_smart_checkout(&mut self, title: String, files: Vec<String>, id: ProjectId, attempt: Attempt) {
        let changes: Vec<FileChange> = files.iter().map(|f| FileChange::new(f.clone(), None, ChangeKind::Modified)).collect();
        let request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Branch,
            lf!("Your changes would be overwritten by {title}", "检出 {title} 会覆盖你的本地改动"),
            l("Smart Checkout", "智能检出"),
        )
        .message(lf!(
            "Smart Checkout puts your changes aside, checks out {title}, then puts them back. Where they clash, the files show up as conflicts to resolve.",
            "智能检出会先把改动放到一边，检出 {title} 后再放回来。有冲突的文件会显示为冲突，待你解决。"
        ))
        .with_files(&changes, 8)
        .confirm(move |app| app.smart_checkout(title, id, attempt));
        self.ask(request);
    }

    fn smart_checkout(&mut self, title: String, id: ProjectId, attempt: Attempt) {
        enum Step {
            Aside(String),
            Switch(String),
            Back(String),
            Done,
        }
        let label = title.clone();
        self.run_activity(
            lf!("Checking out {title}…", "正在检出 {title}…"),
            false,
            id,
            move |dir, _| {
                if let Err(e) = remote::stash(&format!("DiffCode: before checking out {label}"), dir) {
                    return Step::Aside(e.message());
                }
                if let Err(e) = attempt(dir) {
                    // Could not switch after all: the changes go back where they were.
                    let _ = remote::unstash(dir);
                    return Step::Switch(e);
                }
                match remote::unstash(dir) {
                    Ok(()) => Step::Done,
                    Err(e) => Step::Back(e.message()),
                }
            },
            move |app, step| match step {
                Step::Aside(e) => app.show_failure(l("Could not put your changes aside", "无法暂存你的改动"), &e, None),
                Step::Switch(e) => {
                    app.after_branches_changed(id);
                    app.show_failure(lf!("Could not check out {title}", "无法检出 {title}"), &e, None);
                }
                Step::Done => {
                    app.after_branches_changed(id);
                    app.show_toast(lf!("Checked out {title} · your changes came along", "已检出 {title} · 本地改动已带过来"));
                }
                Step::Back(e) => {
                    app.after_branches_changed(id);
                    let mut request = DialogRequest::new(
                        DialogStyle::Caution,
                        Icon::Warning,
                        lf!("Checked out {title} · some of your changes clash with it", "已检出 {title} · 部分本地改动与它冲突"),
                        l("OK", "好"),
                    )
                    .notice()
                    .message(l(
                        "The clashing files are marked as conflicts in the Changes list: resolve them there. Your changes also stay in git's stash (stash@{0}) until you drop it.",
                        "冲突的文件已在变更列表中标出，请在那里解决。你的改动也仍保存在 git 的 stash（stash@{0}）里，直到你删除它。",
                    ));
                    request.output = Some(e);
                    app.ask(request);
                }
            },
        );
    }

    // MARK: Remotes

    pub fn fetch(&mut self) {
        if let Some(id) = self.selected {
            self.fetch_project(id);
        }
    }

    /// Brings every remote's branches up to date.
    pub fn fetch_project(&mut self, id: ProjectId) {
        self.run_activity(
            l("Fetching…", "正在获取…"),
            true,
            id,
            |dir, token| {
                remote::fetch(dir, Some(token))?;
                let counts = git::run_string(dir, ["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]).unwrap_or_default();
                Ok(behind_count(&counts))
            },
            move |app, result: git::Result<usize>| match result {
                Ok(behind) => {
                    if let Some(url) = app.project(id).map(|p| p.url.clone()) {
                        app.auto_fetch_done_by_hand(&url);
                    }
                    app.after_branches_changed(id);
                    app.show_toast(if behind > 0 {
                        lf!("Fetched · ↓{behind} to pull", "已获取 · 有 {behind} 个提交可拉取")
                    } else {
                        l("Fetched · up to date", "已获取 · 已是最新")
                    });
                }
                Err(e) if is_cancelled(&e) => app.after_branches_changed(id),
                Err(e) => app.show_failure(l("Fetch failed", "获取失败"), &e, App::remote_note(&e.message())),
            },
        );
    }

    pub fn pull(&mut self) {
        if let Some(id) = self.selected {
            self.pull_project(id, PullMode::Configured, false);
        }
    }

    /// Update Project: brings the upstream's commits into the current branch.
    pub fn pull_project(&mut self, id: ProjectId, mode: PullMode, autostash: bool) {
        self.pull_project_from(id, mode, autostash, None);
    }

    /// `source`: the branch on a remote to pull (#143); None for the one the current branch follows.
    pub fn pull_project_from(&mut self, id: ProjectId, mode: PullMode, autostash: bool, source: Option<RemoteBranch>) {
        self.pull_and(id, mode, autostash, source, AfterPull::Nothing);
    }

    /// `then`: whether the branch is pushed to the same place once that went through without a conflict (#223).
    pub(super) fn pull_and(&mut self, id: ProjectId, mode: PullMode, autostash: bool, source: Option<RemoteBranch>, then: AfterPull) {
        let Some(p) = self.project(id) else { return };
        let Some(branch) = p.status.branch.clone() else {
            self.show_toast(l("No branch is checked out (detached HEAD) · nothing to pull into", "当前不在任何分支上（游离 HEAD）· 无法拉取"));
            return;
        };
        let Some(upstream) = source.as_ref().map(|s| s.name()).or_else(|| p.status.upstream.clone()) else {
            self.show_toast_action(
                lf!("{branch} follows no remote branch · push it first", "{branch} 没有跟踪的远程分支 · 请先推送"),
                l("Pull from a Branch…", "从某个分支拉取…"),
                move |app| app.pick_remote_branch(RemoteBranchUse::Pull, id),
            );
            return;
        };
        if let Some(operation) = p.status.operation {
            let command = operation.command();
            self.show_toast(lf!("Finish or abort the {command} first", "请先完成或中止当前的 {command}"));
            return;
        }
        let git_directory = p.git_directory().map(|d| d.to_path_buf());
        if !self.viewer.save_edits() {
            return;
        }
        struct Pulled {
            before: Option<String>,
            after: Option<String>,
            count: usize,
            to_push: usize,
            clashes: bool,
        }
        let from = source.clone();
        self.run_activity(
            l("Pulling…", "正在拉取…"),
            true,
            id,
            move |dir, token| {
                let before = history::resolve_commit("HEAD", dir);
                remote::pull(mode, autostash, from.as_ref(), dir, Some(token))?;
                let after = history::resolve_commit("HEAD", dir);
                let there = if from.is_some() { "FETCH_HEAD" } else { "@{upstream}" };
                let commits = |range: String| git::run_string(dir, ["rev-list".to_string(), "--count".into(), range]).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
                // What came in from the upstream, not the merge commit or replayed commits of one's own.
                let count = before.as_ref().filter(|_| before != after).map_or(0, |b| commits(format!("{b}..{there}")));
                let to_push = if then == AfterPull::Nothing { 0 } else { commits(format!("{there}..HEAD")) };
                let clashes = git::run_string(dir, ["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
                Ok(Pulled { before, after, count, to_push, clashes: !clashes.trim().is_empty() })
            },
            move |app, result: git::Result<Pulled>| {
                app.after_branches_changed(id);
                match result {
                    Ok(pulled) => {
                        if pulled.clashes {
                            // The pull went through, but putting the local changes back clashed with it.
                            let stays = l("Your changes also stay in git's stash until you drop it.", "你的改动也仍保存在 git 的 stash 里，直到你删除它。");
                            app.show_conflicts_notice(
                                l("Pulled · your local changes clash with what came in", "已拉取 · 本地改动与拉下来的内容冲突"),
                                Some([Some(stays), then.not_pushed_note()].into_iter().flatten().collect::<Vec<_>>().join("\n\n")),
                            );
                        } else if pulled.to_push > 0 {
                            match source {
                                Some(source) => app.send_push_to(branch, source, then == AfterPull::PushAndFollow, true, true, id),
                                None => app.send_push(branch, None, upstream, pulled.to_push, true, id),
                            }
                        } else if pulled.before == pulled.after {
                            app.show_toast(lf!("Already up to date · nothing new on {upstream}", "已是最新 · {upstream} 没有新提交"));
                        } else {
                            let count = pulled.count;
                            app.show_toast(if count == 1 {
                                lf!("Pulled 1 commit from {upstream}", "已从 {upstream} 拉取 1 个提交")
                            } else {
                                lf!("Pulled {count} commits from {upstream}", "已从 {upstream} 拉取 {count} 个提交")
                            });
                        }
                    }
                    Err(e) if is_cancelled(&e) => {}
                    Err(e) => {
                        let message = e.message();
                        if message.contains("divergent branches") || message.contains("Not possible to fast-forward") {
                            let title = lf!("{branch} and {upstream} both have new commits", "{branch} 与 {upstream} 各有新提交");
                            let request = DialogRequest::new(DialogStyle::Info, Icon::Merge, title, "");
                            app.ask_how_to_pull(request, branch, source, upstream, autostash, then, id);
                        } else if !autostash
                            && (message.contains("would be overwritten by merge")
                                || message.contains("cannot pull with rebase")
                                || message.contains("commit or stash them")
                                || message.contains("commit your changes or stash them"))
                        {
                            app.offer_autostash_pull(upstream, mode, id, message, source, then);
                        } else if git_directory.as_deref().and_then(remote::operation).is_some() {
                            app.show_conflicts_notice(l("The pull stopped at conflicts", "拉取在冲突处停下了"), then.not_pushed_note());
                        } else {
                            app.show_failure(l("Pull failed", "拉取失败"), &e, App::remote_note(&message));
                        }
                    }
                }
            },
        );
    }

    /// Brings a branch that is not checked out up to its upstream (`git fetch <remote> x:x`), leaving HEAD, the index
    /// and the work tree as they are. Only ever forward: a branch that parted from its upstream is offered a checkout.
    pub fn update_branch(&mut self, r: GitRef, id: ProjectId) {
        let (Some(branch), Some(upstream)) = (r.name.strip_prefix("refs/heads/").map(str::to_string), r.upstream.clone()) else { return };
        let name = branch.clone();
        self.run_activity(
            lf!("Updating {branch}…", "正在更新 {branch}…"),
            true,
            id,
            move |dir, token| remote::update_branch(&name, dir, Some(token)),
            move |app, result: git::Result<remote::BranchUpdate>| {
                // The upstream came in even when the branch could not follow it: the lists show it either way.
                app.after_branches_changed(id);
                match result {
                    Ok(remote::BranchUpdate::Updated(count)) => app.show_toast(if count == 1 {
                        lf!("Updated {branch} · 1 commit from {upstream}", "已更新 {branch} · 从 {upstream} 拉取 1 个提交")
                    } else {
                        lf!("Updated {branch} · {count} commits from {upstream}", "已更新 {branch} · 从 {upstream} 拉取 {count} 个提交")
                    }),
                    Ok(remote::BranchUpdate::UpToDate { ahead: 0 }) => app.show_toast(lf!("{branch} is up to date", "{branch} 已是最新")),
                    Ok(remote::BranchUpdate::UpToDate { ahead }) => {
                        app.show_toast(lf!("{branch} is up to date · ahead of {upstream} by {ahead}", "{branch} 已是最新 · 本地多 {ahead} 个提交"))
                    }
                    Ok(remote::BranchUpdate::Diverged { ahead, behind }) => app.offer_checkout_to_pull(r, branch, upstream, ahead, behind, id),
                    Err(e) if is_cancelled(&e) => {}
                    Err(e) => app.show_failure(l("Update failed", "更新失败"), &e, App::remote_note(&e.message())),
                }
            },
        );
    }

    /// A branch and its upstream each have commits the other lacks: a merge or a rebase brings them together, and
    /// those work on the branch that is checked out.
    fn offer_checkout_to_pull(&mut self, r: GitRef, branch: String, upstream: String, ahead: usize, behind: usize, id: ProjectId) {
        let commits = |n: usize| if n == 1 { l("1 commit", "1 个提交") } else { lf!("{n} commits", "{n} 个提交") };
        let (theirs, mine) = (commits(behind), commits(ahead));
        let mut request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Branch,
            lf!("{branch} and {upstream} have diverged", "{branch} 和 {upstream} 已经分叉"),
            l("Check Out", "检出"),
        )
        .message(lf!(
            "{upstream} has {theirs} that {branch} does not, and {branch} has {mine} of its own. Only a merge or a rebase brings them together, and those happen on the branch that is checked out: check out {branch}, then pull.",
            "{upstream} 有 {theirs}是 {branch} 没有的，{branch} 自己也有 {mine}。只有合并或变基能把两边合到一起，而这要在检出的分支上做：先检出 {branch}，再拉取。"
        ))
        .confirm(move |app| app.checkout(r, id));
        request.cancel_title = Some(l("Close", "关闭"));
        self.ask(request);
    }

    fn offer_autostash_pull(&mut self, upstream: String, mode: PullMode, id: ProjectId, output: String, source: Option<RemoteBranch>, then: AfterPull) {
        let mut request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Archive,
            l("Your local changes are in the way", "本地改动挡住了拉取"),
            l("Stash, Pull, Put Back", "暂存后拉取再恢复"),
        )
        .message(lf!(
            "Put them aside, pull from {upstream}, then put them back? Where they clash, the files show up as conflicts to resolve.",
            "先把它们放到一边，从 {upstream} 拉取，再放回来？有冲突的文件会显示为冲突，待你解决。"
        ))
        .confirm(move |app| app.pull_and(id, mode, true, source, then));
        request.output = Some(output);
        self.ask(request);
    }

    pub fn show_conflicts_notice(&mut self, title: String, note: Option<String>) {
        let mut message = l(
            "The files in conflict are marked in the Changes list. Open one to pick a side for each conflict, then mark it resolved.",
            "冲突的文件已在变更列表中标出。打开文件为每处冲突选择保留哪一边，然后标记为已解决。",
        );
        if let Some(note) = note {
            message.push_str("\n\n");
            message.push_str(&note);
        }
        self.ask(DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, l("OK", "好")).notice().message(message));
    }

    pub fn push(&mut self) {
        if let Some(id) = self.selected {
            self.push_project(id);
        }
    }

    /// Ctrl+Shift+K: lists the commits a push would send, and pushes them on Enter.
    pub fn push_project(&mut self, id: ProjectId) {
        self.push_project_asking(id, true);
    }

    /// The Push button over the Changes list and the Log: with the dialog, or at once, as the setting for Commit and Push
    /// says (#163). Everywhere else a push asks, and can go to another branch.
    pub fn push_from_panel(&mut self, id: ProjectId) {
        self.push_project_asking(id, self.settings.confirm_commit_push);
    }

    /// A push, asking first with the list of commits unless `ask` is false (Commit and Push, or the panel's button, with
    /// the dialog switched off, #62). A branch with no upstream yet, or one that has to pull first, is always asked about.
    pub fn push_project_asking(&mut self, id: ProjectId, ask: bool) {
        let Some(p) = self.project_mut(id) else { return };
        let Some(branch) = p.status.branch.clone() else {
            self.show_toast(l("No branch is checked out (detached HEAD) · nothing to push", "当前不在任何分支上（游离 HEAD）· 无法推送"));
            return;
        };
        // Pressed twice: with no dialog in between, the first is on its way.
        if !ask && std::mem::replace(&mut p.push_begins, true) {
            return;
        }
        let upstream = p.status.upstream.clone();
        let url = p.url.clone();
        struct Plan {
            remotes: Vec<String>,
            remote: Option<String>,
            commits: Vec<Commit>,
            incoming: Vec<Commit>,
            force: ForcePush,
            was_reset: bool,
            /// What the commits change (#96), for the dialog.
            files: Vec<crate::core::git::FileChange>,
        }
        let b = branch.clone();
        let up = upstream.clone();
        let allow_protected = self.settings.force_push_protected;
        self.jobs.spawn(
            move || {
                let remotes = remote::remotes(&url);
                // With no upstream yet: the only remote, or "origin" among several.
                let remote = if up.is_some() {
                    None
                } else if remotes.len() == 1 {
                    remotes.first().cloned()
                } else if remotes.iter().any(|r| r == "origin") {
                    Some("origin".to_string())
                } else {
                    None
                };
                let mut plan = Plan { remotes, remote, commits: Vec::new(), incoming: Vec::new(), force: ForcePush::No, was_reset: false, files: Vec::new() };
                if up.is_none() && plan.remote.is_none() {
                    return plan;
                }
                plan.commits = remote::outgoing_commits(up.as_deref(), plan.remote.as_deref(), &url, 200);
                if up.is_some() {
                    // The upstream has commits the branch does not: pull them, or, when the branch was rewritten, force.
                    plan.incoming = history_edits::incoming_commits(&url, 50);
                    if !plan.incoming.is_empty() {
                        plan.was_reset = history_edits::was_at(&plan.incoming, &b, &url);
                        plan.force = ForcePush::of(&b, plan.was_reset, allow_protected, &url);
                    }
                }
                if ask || up.is_none() {
                    let base = up.as_ref().map(|_| "@{upstream}");
                    plan.files = super::push_review::pushed_files(&plan.commits, base, "HEAD", &url);
                }
                plan
            },
            move |app: &mut App, plan: Plan| {
                if let Some(p) = app.project_mut(id).filter(|_| !ask) {
                    p.push_begins = false;
                }
                if upstream.is_none() && plan.remote.is_none() {
                    if plan.remotes.is_empty() {
                        app.show_toast(l("This repository has no remote to push to", "这个仓库没有可推送的远程"));
                    } else {
                        // Several, and none of them "origin": the user says which (#143).
                        app.pick_remote_branch(RemoteBranchUse::Push { local: branch }, id);
                    }
                    return;
                }
                let remote = plan.remote.clone();
                let target = upstream.clone().unwrap_or_else(|| format!("{}/{branch}", remote.as_deref().unwrap_or("origin")));
                if let Some(upstream) = &upstream {
                    if !plan.incoming.is_empty() {
                        if plan.commits.is_empty() && plan.was_reset && plan.force != ForcePush::No {
                            app.offer_after_reset(branch, upstream.clone(), plan.incoming, plan.force, id);
                        } else if plan.commits.is_empty() {
                            let text = lf!("Nothing to push · {upstream} has commits to pull", "没有要推送的提交 · {upstream} 有可拉取的提交");
                            app.show_nothing_to_push(text, branch, id);
                        } else {
                            app.offer_reconcile(branch, upstream.clone(), plan.incoming, plan.force, id);
                        }
                        return;
                    }
                }
                if plan.commits.is_empty() && upstream.is_some() {
                    let text = lf!("Nothing to push · {branch} is level with {target}", "没有要推送的提交 · {branch} 与 {target} 一致");
                    app.show_nothing_to_push(text, branch, id);
                    return;
                }
                let n = plan.commits.len();
                if !ask && upstream.is_some() {
                    app.perform_push(branch, remote, target, n, id);
                    return;
                }
                let title = if upstream.is_none() {
                    let r = remote.as_deref().unwrap_or("origin");
                    lf!("Push {branch} to {r}?", "把 {branch} 推送到 {r}？")
                } else if n == 1 {
                    lf!("Push 1 commit to {target}?", "推送 1 个提交到 {target}？")
                } else {
                    lf!("Push {n} commits to {target}?", "推送 {n} 个提交到 {target}？")
                };
                let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowUpload, title, l("Push", "推送"));
                if upstream.is_none() {
                    request.message = if plan.commits.is_empty() {
                        lf!(
                            "{target} is created at a commit the remote already has, and {branch} follows it from now on.",
                            "将在远程已有的提交上创建 {target}，此后 {branch} 跟踪它。"
                        )
                    } else {
                        lf!("{target} does not exist yet: it is created, and {branch} follows it from now on.", "{target} 还不存在：将创建它，此后 {branch} 跟踪它。")
                    };
                }
                // The commits and the files they change (#96), and a way to look at the changes in the Log first.
                let base = upstream.as_ref().map(|_| "@{upstream}");
                let pushed = super::push_review::PushedCommits::new(&plan.commits, "HEAD", base, &branch, &target);
                app.offer_push_review(&mut request, &plan.commits, &plan.files, pushed, id);
                request.target = Some(App::push_target(&target, &branch, id));
                request.on_confirm = Some(Box::new(move |app: &mut App| app.perform_push(branch, remote, target, n, id)));
                app.ask(request);
            },
        );
    }

    /// The branch has nothing its upstream does not, as it was moved back (#228): a pull brings the commits back, a force push
    /// takes them off the remote as well.
    fn offer_after_reset(&mut self, branch: String, upstream: String, incoming: Vec<Commit>, force: ForcePush, id: ProjectId) {
        let message = if force == ForcePush::Kept {
            lf!("{upstream} still has the commits below. Pull brings them back here.", "{upstream} 上还有下面这些提交。“拉取”会把它们拿回本地。")
                + &l(" ", "")
                + &kept_note(&branch)
        } else {
            lf!(
                "{upstream} still has the commits below. Force Push takes them off the remote too; Pull brings them back here.",
                "{upstream} 上还有下面这些提交。“强制推送”会在远程也去掉它们，“拉取”会把它们拿回本地。"
            )
        };
        let title = lf!("{branch} was moved back behind {upstream}", "{branch} 已回退，落后于 {upstream}");
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::ArrowUndo, title, l("Pull", "拉取")).message(message);
        (request.items, request.hidden_count) = commit_items(&incoming, 5, Icon::Circle);
        request.target = Some(App::push_target(&upstream, &branch, id));
        App::offer_force(force, &mut request, &branch, &upstream, incoming, id);
        request.on_confirm = Some(Box::new(move |app: &mut App| {
            if app.project(id).and_then(|p| p.status.branch.as_ref()) != Some(&branch) {
                app.show_toast(lf!("{branch} is no longer checked out · nothing was pulled", "已经不在 {branch} 分支上 · 没有拉取"));
                return;
            }
            app.pull_project(id, PullMode::Configured, false);
        }));
        self.ask(request);
    }

    /// The dialog's second button: Force Push…, or the page of Settings that allows it.
    fn offer_force(force: ForcePush, request: &mut DialogRequest, branch: &str, upstream: &str, incoming: Vec<Commit>, id: ProjectId) {
        match force {
            ForcePush::Offered { expected } => {
                let (branch, upstream) = (branch.to_string(), upstream.to_string());
                request.alternate_title = Some(l("Force Push…", "强制推送…"));
                request.on_alternate = Some(Box::new(move |app: &mut App| app.confirm_force_push(branch, upstream, incoming, expected, id)));
            }
            ForcePush::Kept => {
                request.alternate_title = Some(l("Git Settings…", "Git 设置…"));
                request.on_alternate = Some(Box::new(|app: &mut App| {
                    app.settings_section = super::settings::SettingsSection::Git;
                    app.present(Popup::Settings);
                }));
            }
            ForcePush::No => {}
        }
    }

    /// The branch and its upstream have both moved on. Pulling is the way, and the push follows by itself (#223), unless
    /// the branch was rewritten on purpose (amend, rebase, reset): then Force Push replaces the upstream's commits.
    fn offer_reconcile(&mut self, branch: String, upstream: String, incoming: Vec<Commit>, force: ForcePush, id: ProjectId) {
        let mut message = lf!(
            "{upstream} has the commits below, which {branch} does not. They are pulled first, then yours are pushed.",
            "{upstream} 有下面这些 {branch} 没有的提交。先把它们拉取进来，再推送你的提交。"
        );
        match &force {
            ForcePush::Offered { .. } => message += &lf!(
                " If {branch} was rewritten on purpose (amend, rebase, reset), Force Push replaces them on the remote instead.",
                "如果 {branch} 是有意改写的（修改提交、变基、重置），可以用“强制推送”在远程替换掉它们。"
            ),
            ForcePush::Kept => message += &(l(" ", "") + &kept_note(&branch)),
            ForcePush::No => {}
        }
        let mut request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Branch,
            lf!("{branch} and {upstream} have both moved on", "{branch} 与 {upstream} 各自有了新提交"),
            "",
        )
        .message(message);
        (request.items, request.hidden_count) = commit_items(&incoming, 5, Icon::Circle);
        request.target = Some(App::push_target(&upstream, &branch, id));
        App::offer_force(force, &mut request, &branch, &upstream, incoming, id);
        self.ask_how_to_pull(request, branch, None, upstream, false, AfterPull::Push, id);
    }

    fn confirm_force_push(&mut self, branch: String, upstream: String, incoming: Vec<Commit>, expected: String, id: ProjectId) {
        let mut request = DialogRequest::new(
            DialogStyle::Destructive,
            Icon::Warning,
            lf!("Force push {branch} to {upstream}?", "强制推送 {branch} 到 {upstream}？"),
            l("Force Push", "强制推送"),
        )
        .message(lf!(
            "{upstream} becomes {branch} as it is here, and the commits below go off the remote, for everyone who uses it. If someone pushed to {upstream} since it was last fetched, nothing is overwritten.",
            "{upstream} 会变成本地 {branch} 的样子，下面这些提交会从远程去掉，影响所有使用它的人。如果上次获取后有人推送过 {upstream}，则不会覆盖任何内容。"
        ));
        (request.items, request.hidden_count) = commit_items(&incoming, 5, Icon::Subtract);
        let allow_protected = self.settings.force_push_protected;
        request.on_confirm = Some(Box::new(move |app: &mut App| {
            let b = branch.clone();
            app.run_activity(
                l("Force pushing…", "正在强制推送…"),
                true,
                id,
                move |dir, _| history_edits::force_push(&b, &expected, allow_protected, dir),
                move |app, result| {
                    app.after_branches_changed(id);
                    match result {
                        Ok(()) => app.show_toast(lf!("Force-pushed {branch} to {upstream}", "已强制推送 {branch} 到 {upstream}")),
                        Err(e) => {
                            let note = if e.message.contains("stale info") {
                                Some(lf!(
                                    "{upstream} has moved on since it was last fetched, so nothing was overwritten. Fetch, look at what came in, then decide again.",
                                    "{upstream} 在上次获取后又有了新提交，所以没有覆盖任何内容。请先获取，看看新来的提交，再决定。"
                                ))
                            } else {
                                App::remote_note(&e.message)
                            };
                            app.show_failure(l("Force push failed", "强制推送失败"), &e, note);
                        }
                    }
                },
            );
        }));
        self.ask(request);
    }

    fn perform_push(&mut self, branch: String, remote: Option<String>, target: String, count: usize, id: ProjectId) {
        self.send_push(branch, remote, target, count, false, id);
    }

    /// `pulled`: it follows a pull, which the message says too.
    fn send_push(&mut self, branch: String, remote: Option<String>, target: String, count: usize, pulled: bool, id: ProjectId) {
        let b = branch.clone();
        let r = remote.clone();
        self.run_activity(
            l("Pushing…", "正在推送…"),
            true,
            id,
            move |dir, token| remote::push(&b, r.as_deref(), dir, Some(token)),
            move |app, result| match result {
                Ok(()) => {
                    app.end_pushed_commits(id);
                    app.after_branches_changed(id);
                    let done = if count == 0 {
                        lf!("Pushed {branch} to {target}", "已推送 {branch} 到 {target}")
                    } else if count == 1 {
                        lf!("Pushed 1 commit to {target}", "已推送 1 个提交到 {target}")
                    } else {
                        lf!("Pushed {count} commits to {target}", "已推送 {count} 个提交到 {target}")
                    };
                    app.show_toast(if pulled { l("Pulled · ", "已拉取 · ") + &done } else { done });
                }
                Err(e) if is_cancelled(&e) => app.after_branches_changed(id),
                Err(e) => {
                    let message = e.message();
                    if remote::is_rejected_as_behind(&message) {
                        app.ask_how_to_pull(App::rejected_push(&target, message), branch, None, target, false, AfterPull::Push, id);
                    } else {
                        app.show_failure(l("Push failed", "推送失败"), &e, App::remote_note(&message));
                    }
                }
            },
        );
    }

    // MARK: Merge or rebase in progress

    pub fn continue_operation(&mut self) {
        if let Some(id) = self.selected {
            self.continue_operation_in(id);
        }
    }

    /// Continue in the banner: the rebase, cherry-pick or revert goes on; a merge is finished by committing it.
    pub fn continue_operation_in(&mut self, id: ProjectId) {
        let Some(p) = self.project(id) else { return };
        let Some(operation) = p.status.operation else { return };
        if p.status.conflict_count() > 0 {
            self.show_toast(l("Resolve the conflicts first", "请先解决冲突"));
            return;
        }
        if operation == remote::RepoOperation::Merge {
            self.focus_commit_message();
            self.commit_current(false);
            return;
        }
        let git_directory: Option<PathBuf> = p.git_directory().map(|d| d.to_path_buf());
        if !self.viewer.save_edits() {
            return;
        }
        let command = operation.command();
        self.run_activity(
            lf!("Continuing the {command}…", "正在继续 {command}…"),
            false,
            id,
            move |dir, _| {
                remote::continue_operation(operation, dir).map_err(|e| {
                    let stopped = git_directory.as_deref().and_then(remote::operation).is_some()
                        && !git::run_string(dir, ["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().trim().is_empty();
                    (e, stopped)
                })
            },
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(()) => app.show_toast(l("Done", "已完成")),
                    Err((_, true)) => app.show_conflicts_notice(l("Stopped at more conflicts", "又在冲突处停下了"), None),
                    Err((e, false)) => app.show_failure(lf!("Could not continue the {command}", "无法继续 {command}"), &e, None),
                }
            },
        );
    }

    pub fn abort_operation(&mut self) {
        if let Some(id) = self.selected {
            self.abort_operation_in(id);
        }
    }

    /// Abort in the banner: back to how things were before the merge or rebase started.
    pub fn abort_operation_in(&mut self, id: ProjectId) {
        let Some(operation) = self.project(id).and_then(|p| p.status.operation) else { return };
        let command = operation.command();
        let request = DialogRequest::new(
            DialogStyle::Destructive,
            Icon::DismissCircle,
            lf!("Abort the {command}?", "中止 {command}？"),
            l("Abort", "中止"),
        )
        .message(lf!(
            "The branch goes back to where it was before the {command} started, and what it brought in is dropped, conflict resolutions included.",
            "分支会回到 {command} 开始之前的状态，它带来的改动（包括已解决的冲突）都会丢弃。"
        ))
        .confirm(move |app| {
            app.run_activity(
                l("Aborting…", "正在中止…"),
                false,
                id,
                move |dir, _| remote::abort_operation(operation, dir),
                move |app, result| {
                    app.after_branches_changed(id);
                    match result {
                        Ok(()) => app.show_toast(l("Aborted · back to where you were", "已中止 · 回到了开始之前")),
                        Err(e) => app.show_failure(lf!("Could not abort the {command}", "无法中止 {command}"), &e, None),
                    }
                },
            );
        });
        self.ask(request);
    }

    // MARK: Conflicts

    /// Tells git the file is resolved. Asks first if it still has conflict markers in it.
    pub fn mark_resolved(&mut self, path: String, id: ProjectId) {
        if !self.viewer.save_edits() {
            return;
        }
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let full = crate::core::diff::join_repo_path(&url, &path);
        let resolve = move |app: &mut App| {
            let p = path.clone();
            let root = url.clone();
            let next = app.conflict_after(&path, id);
            app.jobs.spawn(
                move || remote::mark_resolved(&[p], &root),
                move |app: &mut App, result| match result {
                    Ok(()) => {
                        app.go_on_to(next, &path, id);
                        if let Some(project) = app.project_mut(id) {
                            project.refresh();
                        }
                        let name = file_name(&path);
                        app.show_toast(lf!("Marked {name} as resolved", "已将 {name} 标记为已解决"));
                    }
                    Err(e) => app.show_failure(l("Could not mark it as resolved", "无法标记为已解决"), &e, None),
                },
            );
        };
        if crate::core::ssh::is_remote(&full) {
            // On another computer (#13) the file is read there, off the window's thread.
            self.jobs.spawn(
                {
                    let full = full.clone();
                    move || crate::core::host::read(&full).is_some_and(|data| remote::has_conflict_markers(&data))
                },
                move |app: &mut App, has_markers: bool| app.resolve_unless_markers(has_markers, &full, resolve),
            );
            return;
        }
        let has_markers = std::fs::read(&full).is_ok_and(|data| remote::has_conflict_markers(&data));
        self.resolve_unless_markers(has_markers, &full, resolve);
    }

    /// Runs `resolve` straight away, or once the user agrees when the file still has conflict markers.
    fn resolve_unless_markers(&mut self, has_markers: bool, full: &std::path::Path, resolve: impl FnOnce(&mut App) + 'static) {
        if has_markers {
            let name = file_name(&full.to_string_lossy()).to_string();
            // In three panes (#178) they are nowhere to be seen.
            let on_screen = |r: &crate::core::diff::DiffRequest| crate::core::diff::join_repo_path(&r.root, &r.path) == full;
            let message = if self.viewer.three_way().is_some() && self.viewer.request.as_ref().is_some_and(on_screen) {
                l(
                    "A conflict that is still open stays in the file with git’s marker lines, <<<<<<< and >>>>>>>. Mark it as resolved anyway?",
                    "还没处理的冲突，会连同 git 的 <<<<<<< 和 >>>>>>> 标记留在文件里。仍然标记为已解决？",
                )
            } else {
                l(
                    "Lines starting with <<<<<<< or >>>>>>> are still in the file. Mark it as resolved anyway?",
                    "文件里还有以 <<<<<<< 或 >>>>>>> 开头的行。仍然标记为已解决？",
                )
            };
            let request = DialogRequest::new(
                DialogStyle::Caution,
                Icon::Warning,
                lf!("{name} still has conflict markers", "{name} 里还有冲突标记"),
                l("Mark as Resolved", "标记为已解决"),
            )
            .message(message)
            .confirm(resolve);
            self.ask(request);
        } else {
            resolve(self);
        }
    }

    /// The sides of a conflict that have the file at `path`; None when it did not clash.
    fn conflict_sides(&self, path: &str, id: ProjectId) -> Option<ConflictSides> {
        self.project(id)?.status.changes.iter().find(|c| c.path == path)?.conflict
    }

    /// The sides that have the file on screen, when it is in conflict and git could write no markers into it: a side has no
    /// such file, or it is no text. Only taking a side whole, or marking it as resolved, gets it out of there.
    pub fn whole_conflict(&self, request: &DiffRequest, id: ProjectId) -> Option<ConflictSides> {
        if request.kind != Some(ChangeKind::Conflicted) || self.viewer.conflict_count > 0 {
            return None;
        }
        let has_no_text = || !self.viewer.is_loading && self.viewer.document().is_some_and(|d| d.is_submodule || !matches!(d.content, Content::Text));
        self.conflict_sides(&request.path, id).filter(|sides| !sides.ours || !sides.theirs || has_no_text())
    }

    /// Resolves a file by taking HEAD's version, or the incoming one, whole.
    pub fn take_side(&mut self, side: ConflictSide, path: String, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        let deletes = self.conflict_sides(&path, id).is_some_and(|sides| !sides.has(side));
        let name = file_name(&path).to_string();
        let ours = side == ConflictSide::Ours;
        let mut message = l(
            "The other side’s changes to this file are dropped, and so are edits made to it during the merge.",
            "另一边对这个文件的改动会被丢弃，合并过程中对它的编辑也会丢弃。",
        );
        if deletes {
            message = l("This side has no such file, so it goes from the working tree. ", "这一边没有这个文件，所以它会从工作区删除。") + &message;
        }
        let request = DialogRequest::new(
            DialogStyle::Caution,
            Icon::Merge,
            if ours { lf!("Keep HEAD’s version of {name}?", "保留 HEAD 版本的 {name}？") } else { lf!("Take the incoming version of {name}?", "采用传入版本的 {name}？") },
            if ours { l("Keep HEAD’s", "保留 HEAD 的") } else { l("Take Incoming", "采用传入的") },
        )
        .message(message)
        .confirm(move |app| {
            let next = app.conflict_after(&path, id);
            let resolved = path.clone();
            app.jobs.spawn(
                move || remote::take_side(side, &path, &url),
                move |app: &mut App, result| match result {
                    Ok(()) => {
                        app.go_on_to(next, &resolved, id);
                        if let Some(p) = app.project_mut(id) {
                            p.refresh();
                        }
                        app.sync_viewer();
                        app.show_toast(lf!("Resolved {name}", "已解决 {name}"));
                    }
                    Err(e) => app.show_failure(lf!("Could not resolve {name}", "无法解决 {name}"), &e, None),
                },
            );
        });
        self.ask(request);
    }
}

/// The menu items that take one side of a conflict whole. Where a side has no such file, its item says what comes of it.
pub fn side_items(file: &FileChange, id: ProjectId) -> Vec<MenuItem> {
    let sides = [
        (ConflictSide::Ours, l("Keep HEAD’s Version", "保留 HEAD 的版本")),
        (ConflictSide::Theirs, l("Take Incoming Version", "采用传入的版本")),
    ];
    let item = |(side, title): (ConflictSide, String)| {
        let deletes = file.conflict.is_some_and(|sides| !sides.has(side));
        let title = if deletes { title + &l(" (Deletes the File)", "（会删除文件）") } else { title };
        let path = file.path.clone();
        MenuItem::new(title, move |app| app.take_side(side, path, id))
    };
    sides.into_iter().map(item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::change_tree::ChangeRow;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    fn git(dir: &Path, args: &[&str]) {
        assert!(Command::new("git").args(args).current_dir(dir).status().unwrap().success(), "git {args:?}");
    }

    #[track_caller]
    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    fn worktree(path: &str, branch: Option<&str>) -> git::Worktree {
        git::Worktree { path: PathBuf::from(path), branch: branch.map(str::to_string), ..git::Worktree::default() }
    }

    #[test]
    fn the_work_tree_holding_a_branch_is_another_one_with_its_folder_there() {
        let list = vec![
            worktree("/w/shop", Some("refs/heads/master")),
            worktree("/w/shop-fix", Some("refs/heads/fix")),
            git::Worktree { is_prunable: true, ..worktree("/w/gone", Some("refs/heads/old")) },
            worktree("/w/detached", None),
        ];
        assert_eq!(worktree_holding(&list, "refs/heads/master", Path::new("/w/shop-fix")).map(|w| w.path.clone()), Some(PathBuf::from("/w/shop")));
        // Checked out here: nothing to switch to.
        assert!(worktree_holding(&list, "refs/heads/master", Path::new("/w/shop/")).is_none());
        // A folder git still notes but which is gone: git's own refusal says so.
        assert!(worktree_holding(&list, "refs/heads/old", Path::new("/w/shop")).is_none());
        assert!(worktree_holding(&list, "refs/heads/nowhere", Path::new("/w/shop")).is_none());
    }

    /// A clone of a bare origin on master, pushed, and a linked work tree on fix-errors beside it.
    fn repositories(dir: &Path) -> (PathBuf, PathBuf) {
        git(dir, &["init", "-q", "--bare", "origin.git"]);
        git(dir, &["clone", "-q", "origin.git", "shop"]);
        let shop = dir.join("shop");
        for args in [&["config", "user.name", "Test Author"][..], &["config", "user.email", "test@example.com"], &["config", "commit.gpgsign", "false"],
                     &["checkout", "-q", "-b", "master"]] {
            git(&shop, args);
        }
        std::fs::write(shop.join("a.txt"), "a\n").unwrap();
        git(&shop, &["add", "-A"]);
        git(&shop, &["commit", "-q", "-m", "Start the shop"]);
        git(&shop, &["push", "-q", "-u", "origin", "master"]);
        git(&shop, &["worktree", "add", "-q", "-b", "fix-errors", "../shop-fix"]);
        (shop, dir.join("shop-fix"))
    }

    fn branch_ref(root: &Path, name: &str) -> GitRef {
        history::refs(root).unwrap().into_iter().find(|r| r.short_name == name).unwrap()
    }

    #[test]
    fn a_branch_checked_out_in_another_work_tree_brings_that_one_up_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let (shop, fix) = repositories(&dir);
        let mut app = App::new(Settings::load(&dir.join("settings.ini")));
        let mut p = Project::new(1, fix.clone());
        p.refresh();
        app.projects = vec![p];
        app.next_project_id = 2;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects[0].has_loaded && !app.projects[0].is_refreshing);
        // From the linked work tree, master (checked out in the main one, which is not listed): it is added and shown.
        app.checkout(branch_ref(&fix, "master"), 1);
        settle(&mut app, |app| app.selected.and_then(|id| app.project(id)).is_some_and(|p| same_folder(&p.url, &shop)));
        assert_eq!(crate::core::history_edits::current_branch(&fix).as_deref(), Some("fix-errors"), "nothing was checked out");
        let main = app.selected.unwrap();
        // Back in the linked one, origin/master, whose local branch is master: the main work tree, already listed.
        app.select(1);
        app.checkout(branch_ref(&fix, "origin/master"), 1);
        settle(&mut app, |app| app.selected == Some(main));
        assert_eq!(app.projects.iter().filter(|p| same_folder(&p.url, &shop)).count(), 1, "not added twice");
        assert_eq!(crate::core::history_edits::current_branch(&fix).as_deref(), Some("fix-errors"));
        assert_eq!(crate::core::history_edits::current_branch(&shop).as_deref(), Some("master"));
        // Set to show changes, a double-click on master in the linked one's graph compares, and stays there.
        app.settings.branch_double_click = crate::app::settings::BranchDoubleClick::Compare;
        app.select(1);
        app.git_graph.project = Some(1);
        app.graph_open(branch_ref(&fix, "master"));
        settle(&mut app, |app| app.project(1).is_some_and(|p| p.comparison.is_some()));
        let comparison = app.project(1).unwrap().comparison.clone().unwrap();
        assert!(comparison.fork_point && comparison.title == "master");
        assert_eq!(app.selected, Some(1));
        // The branch checked out here is not compared with itself: it says so, as a checkout does.
        app.project_mut(1).unwrap().comparison = None;
        app.graph_open(branch_ref(&fix, "fix-errors"));
        assert!(app.project(1).unwrap().comparison.is_none());
        // Set to none, a double-click does nothing at all: a hand that lands on a branch twice must not check it out.
        app.settings.branch_double_click = crate::app::settings::BranchDoubleClick::Nothing;
        let before = crate::core::history_edits::current_branch(&fix);
        app.graph_open(branch_ref(&fix, "master"));
        app.graph_open(branch_ref(&fix, "fix-errors"));
        assert!(app.project(1).unwrap().comparison.is_none(), "nothing to compare");
        assert_eq!(crate::core::history_edits::current_branch(&fix), before, "and nothing checked out");
        assert_eq!(app.selected, Some(1));
    }

    /// A file that clashed can be taken whole from either side, also once it was added, until the merge is done; the side
    /// that deleted it says what comes of it (discussion 156).
    #[test]
    fn either_side_of_a_conflict_is_offered_until_the_merge_is_done() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        let commit = |message: &str| {
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-q", "-m", message]);
        };
        git(&root, &["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")] {
            git(&root, &["config", key, value]);
        }
        write("both.txt", "start\n");
        write("gone.txt", "of gone.txt\n");
        write("lamp.bin", "\0start");
        commit("Start");
        git(&root, &["checkout", "-q", "-b", "other"]);
        write("both.txt", "theirs\n");
        write("lamp.bin", "\0theirs");
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        commit("Theirs");
        git(&root, &["checkout", "-q", "main"]);
        write("both.txt", "ours\n");
        write("gone.txt", "ours\n");
        write("lamp.bin", "\0ours");
        commit("Ours");
        assert!(git::run(&root, ["merge", "-q", "other"]).is_err(), "it stops at the conflicts");

        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.projects = vec![Project::new(1, root.clone())];
        app.next_project_id = 2;
        app.selected = Some(1);
        let change = |app: &App, path: &str| app.projects[0].changes().iter().find(|c| c.path == path).cloned();
        let is = |path: &'static str, kind: ChangeKind| move |app: &App| !app.projects[0].is_refreshing && change(app, path).map(|c| c.kind) == Some(kind);
        let text = |path: &str| std::fs::read_to_string(root.join(path)).unwrap_or_default();
        let (ours, theirs) = (l("Keep HEAD’s Version", "保留 HEAD 的版本"), l("Take Incoming Version", "采用传入的版本"));
        let titles = |app: &App, path: &str| side_items(&change(app, path).unwrap(), 1).into_iter().map(|item| item.title).collect::<Vec<_>>();
        // Picks a side's item and says yes. Returns what was asked, once git is through: it still has the index locked for
        // a moment when the file has changed already, and the next command would be refused.
        let pick = |app: &mut App, path: &str, index: usize| {
            let item = side_items(&change(app, path).unwrap(), 1).swap_remove(index);
            (item.action.unwrap())(app);
            let message = app.dialog.as_ref().unwrap().message.clone();
            app.toast = None;
            app.answer_dialog(true);
            settle(app, |app| app.toast.is_some());
            message
        };

        app.projects[0].refresh();
        settle(&mut app, is("gone.txt", ChangeKind::Conflicted));
        // The bar over a file without markers says how the sides differ, never that nothing is left to do.
        for (path, conflicts, whole) in [("both.txt", 1, None), ("gone.txt", 0, Some((true, false))), ("lamp.bin", 0, Some((true, true)))] {
            app.projects[0].selected_change_id = Some(ChangeRow::file_id(path));
            app.sync_viewer();
            settle(&mut app, |app| app.viewer.request.as_ref().is_some_and(|r| r.path == path) && !app.viewer.is_loading);
            let request = app.viewer.request.clone().unwrap();
            assert_eq!((app.viewer.conflict_count, app.whole_conflict(&request, 1).map(|sides| (sides.ours, sides.theirs))), (conflicts, whole), "{path}");
        }
        assert_eq!(titles(&app, "both.txt"), [ours.clone(), theirs.clone()]);
        assert_eq!(titles(&app, "gone.txt"), [ours.clone(), theirs.clone() + &l(" (Deletes the File)", "（会删除文件）")]);
        let message = pick(&mut app, "gone.txt", 1);
        assert!(message.starts_with(&l("This side has no such file", "这一边没有这个文件")), "{message}");
        settle(&mut app, is("gone.txt", ChangeKind::Deleted));
        assert!(!root.join("gone.txt").exists());

        // Added with its markers, and taken from there; then the other side of the first one after all.
        git(&root, &["add", "both.txt"]);
        app.projects[0].refresh();
        settle(&mut app, is("both.txt", ChangeKind::Modified));
        assert_eq!(titles(&app, "both.txt"), [ours, theirs]);
        let message = pick(&mut app, "both.txt", 1);
        assert!(message.starts_with(&l("The other side’s changes", "另一边对这个文件的改动")), "{message}");
        settle(&mut app, |_| text("both.txt") == "theirs\n");
        pick(&mut app, "gone.txt", 0);
        settle(&mut app, |app| text("gone.txt") == "ours\n" && change(app, "gone.txt").is_none());

        // The merge is done: only a change now.
        commit("Merged");
        write("both.txt", "later\n");
        app.projects[0].refresh();
        settle(&mut app, |app| app.projects[0].status.operation.is_none() && !app.projects[0].is_refreshing);
        assert_eq!(change(&app, "both.txt").map(|c| (c.kind, c.conflict)), Some((ChangeKind::Modified, None)));
    }
}
