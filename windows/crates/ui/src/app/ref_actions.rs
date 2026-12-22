//! Tags, pushing any local branch, archives of a commit, and the web page that starts a pull request (#33), from the
//! Log's and the Git graph's menus.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::dialog::{DialogOption, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{App, PlatformRequest};
use crate::core::git::Commit;
use crate::core::history::{self, GitRef, RefKind};
use crate::core::history_edits;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::ref_edits;
use crate::core::remote;
use crate::icons::Icon;
use crate::platform::FileKind;

impl App {
    // MARK: Tags

    /// "New Tag…" (#158): at the commit that is checked out. The Log's and the graph's menus tag any other.
    pub fn new_tag_at_head(&mut self) {
        let Some(id) = self.selected else { return };
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        self.jobs.spawn(
            move || history::commit("HEAD", &url),
            move |app: &mut App, head: Option<Commit>| match head {
                Some(commit) => app.new_tag(commit, id),
                None if app.project(id).is_some_and(|p| p.status.is_initial) => app.show_toast(l("There are no commits yet", "还没有提交")),
                None => app.show_toast(l("Could not read the last commit", "无法读取上次提交")),
            },
        );
    }

    /// "New Tag Here…": a tag with just a name, as the IDE's; it can go to the remote straight away.
    pub fn new_tag(&mut self, commit: Commit, id: ProjectId) {
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        self.jobs.spawn(
            move || {
                let existing: HashSet<String> =
                    history::refs(&url).unwrap_or_default().into_iter().filter(|r| r.kind == RefKind::Tag).map(|r| r.short_name).collect();
                (existing, ref_edits::default_remote(&remote::remotes(&url)))
            },
            move |app: &mut App, (existing, remote_name): (HashSet<String>, Option<String>)| {
                let hash = commit.short_hash();
                let mut request = DialogRequest::new(DialogStyle::Info, Icon::Tag, lf!("New Tag at {hash}", "在 {hash} 新建标签"), l("Create", "创建"))
                    .message(commit.subject.clone())
                    .with_input(l("Tag name", "标签名"), "", move |typed| ref_edits::tag_name_problem(typed, &existing));
                if let Some(r) = &remote_name {
                    request.option = Some(DialogOption { title: lf!("Push it to {r}", "同时推送到 {r}"), is_on: false });
                }
                let request = request.answer(move |app, answer| {
                    let name = answer.text.trim_matches(' ').to_string();
                    let push_to = if answer.option { remote_name } else { None };
                    app.create_tag(name, commit, push_to, id);
                });
                app.ask(request);
            },
        );
    }

    fn create_tag(&mut self, name: String, commit: Commit, push_to: Option<String>, id: ProjectId) {
        enum Outcome {
            Created,
            Pushed,
            NotCreated(String),
            NotPushed(String),
        }
        let (n, target, remote_name) = (name.clone(), commit.hash.clone(), push_to.clone());
        self.run_activity(
            lf!("Creating {name}…", "正在创建 {name}…"),
            push_to.is_some(),
            id,
            move |dir, cancel| {
                if let Err(e) = ref_edits::create_tag(&n, &target, dir) {
                    return Outcome::NotCreated(e.message());
                }
                match &remote_name {
                    None => Outcome::Created,
                    Some(r) => match ref_edits::push_tag(&n, r, dir, Some(cancel)) {
                        Ok(()) => Outcome::Pushed,
                        Err(e) => Outcome::NotPushed(e.message()),
                    },
                }
            },
            move |app, outcome| {
                app.after_branches_changed(id);
                let hash = commit.short_hash();
                let remote_name = push_to.unwrap_or_default();
                match outcome {
                    Outcome::Created => {
                        app.show_toast_action(lf!("Created the tag {name} at {hash}", "已在 {hash} 创建标签 {name}"), l("Undo", "撤销"), move |app| {
                            app.remove_tag(name, id)
                        })
                    }
                    Outcome::Pushed => app.show_toast(lf!("Created the tag {name} and pushed it to {remote_name}", "已创建标签 {name} 并推送到 {remote_name}")),
                    Outcome::NotCreated(message) => app.show_failure(lf!("Could not create {name}", "无法创建 {name}"), &message, None),
                    Outcome::NotPushed(message) => {
                        let note = App::remote_note(&message);
                        app.show_failure(lf!("Created {name}, but could not push it to {remote_name}", "已创建 {name}，但无法推送到 {remote_name}"), &message, note);
                    }
                }
            },
        );
    }

    /// Undo after a tag was created here: it goes again.
    fn remove_tag(&mut self, name: String, id: ProjectId) {
        let n = name.clone();
        self.run_activity(
            lf!("Deleting {name}…", "正在删除 {name}…"),
            false,
            id,
            move |dir, _| ref_edits::delete_tag(&n, dir),
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(()) => app.show_toast(lf!("Undone · the tag {name} is gone", "已撤销 · 标签 {name} 已删除")),
                    Err(e) => app.show_failure(lf!("Could not delete {name}", "无法删除 {name}"), &e, None),
                }
            },
        );
    }

    /// Deletes a tag here (not on any remote); Undo in the toast puts it back, message and all.
    pub fn delete_tag(&mut self, r: GitRef, id: ProjectId) {
        if r.kind != RefKind::Tag {
            return;
        }
        let name = r.short_name.clone();
        let n = name.clone();
        self.run_activity(
            lf!("Deleting {name}…", "正在删除 {name}…"),
            false,
            id,
            move |dir, _| {
                let object = ref_edits::tag_object(&n, dir);
                ref_edits::delete_tag(&n, dir).map(|()| object)
            },
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(Some(object)) => app.show_toast_action(lf!("Deleted the tag {name}", "已删除标签 {name}"), l("Undo", "撤销"), move |app| {
                        app.restore_tag(name, object, id)
                    }),
                    Ok(None) => app.show_toast(lf!("Deleted the tag {name}", "已删除标签 {name}")),
                    Err(e) => app.show_failure(lf!("Could not delete {name}", "无法删除 {name}"), &e, None),
                }
            },
        );
    }

    fn restore_tag(&mut self, name: String, object: String, id: ProjectId) {
        let n = name.clone();
        self.run_activity(
            lf!("Restoring {name}…", "正在恢复 {name}…"),
            false,
            id,
            move |dir, _| ref_edits::restore_tag(&n, &object, dir),
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(()) => app.show_toast(lf!("Restored the tag {name}", "已恢复标签 {name}")),
                    Err(e) => app.show_failure(lf!("Could not restore {name}", "无法恢复 {name}"), &e, None),
                }
            },
        );
    }

    pub fn push_tag(&mut self, r: GitRef, remote_name: String, id: ProjectId) {
        if r.kind != RefKind::Tag {
            return;
        }
        let name = r.short_name.clone();
        let (n, rm) = (name.clone(), remote_name.clone());
        self.run_activity(
            lf!("Pushing {name}…", "正在推送 {name}…"),
            true,
            id,
            move |dir, cancel| ref_edits::push_tag(&n, &rm, dir, Some(cancel)),
            move |app, result| {
                app.after_branches_changed(id);
                match result {
                    Ok(()) => app.show_toast(lf!("Pushed the tag {name} to {remote_name}", "已把标签 {name} 推送到 {remote_name}")),
                    Err(e) => {
                        let note = if e.message().contains("already exists") {
                            Some(lf!(
                                "{remote_name} has a tag of that name at another commit. DiffCode doesn't replace it.",
                                "{remote_name} 上已有同名标签，指向别的提交。DiffCode 不会替换它。"
                            ))
                        } else {
                            App::remote_note(&e.message())
                        };
                        app.show_failure(lf!("Could not push {name}", "无法推送 {name}"), &e, note);
                    }
                }
            },
        );
    }

    /// Deletes a tag on a remote, for everyone, once confirmed; the tag here stays.
    pub fn delete_remote_tag(&mut self, r: GitRef, remote_name: String, id: ProjectId) {
        if r.kind != RefKind::Tag {
            return;
        }
        let name = r.short_name.clone();
        let request = DialogRequest::new(
            DialogStyle::Destructive,
            Icon::Delete,
            lf!("Delete the tag {name} from {remote_name}?", "从 {remote_name} 删除标签 {name}？"),
            l("Delete", "删除"),
        )
        .message(l(
            "The tag goes away on the server, for everyone who uses it. The tag here stays.",
            "服务器上的这个标签会被删除，所有使用它的人都会受影响。本地的标签保留。",
        ))
        .confirm(move |app| {
            let (n, rm) = (name.clone(), remote_name.clone());
            app.run_activity(
                lf!("Deleting {name}…", "正在删除 {name}…"),
                true,
                id,
                move |dir, cancel| ref_edits::delete_remote_tag(&n, &rm, dir, Some(cancel)),
                move |app, result| {
                    app.after_branches_changed(id);
                    match result {
                        Ok(()) => app.show_toast(lf!("Deleted the tag {name} from {remote_name}", "已从 {remote_name} 删除标签 {name}")),
                        Err(e) => {
                            let note = App::remote_note(&e.message());
                            app.show_failure(lf!("Could not delete {name} from {remote_name}", "无法从 {remote_name} 删除 {name}"), &e, note);
                        }
                    }
                },
            );
        });
        self.ask(request);
    }

    // MARK: Pushing a branch

    /// "Push…" on a local branch: the one checked out pushes as Git ▸ Push does; another goes to its upstream, or with
    /// none to the remote under its own name (followed from then on), once the commits it sends are confirmed.
    pub fn push_branch(&mut self, r: GitRef, id: ProjectId) {
        if r.kind != RefKind::Local {
            return;
        }
        if r.is_head {
            self.push_project(id);
            return;
        }
        let Some(url) = self.project(id).map(|p| p.url.clone()) else { return };
        struct Plan {
            remotes: Vec<String>,
            /// The remote and the branch there, and whether that is the upstream it follows.
            target: Option<(String, String, bool)>,
            commits: Vec<Commit>,
            /// What the commits change (#96), for the dialog.
            files: Vec<crate::core::git::FileChange>,
        }
        let (full, local, upstream, gone) = (r.name.clone(), r.short_name.clone(), r.upstream.clone(), r.upstream_gone);
        self.jobs.spawn(
            move || {
                let remotes = remote::remotes(&url);
                let followed = upstream.filter(|_| !gone).and_then(|u| history_edits::split_remote_branch(&u, &remotes));
                let target = match followed {
                    Some((rm, b)) => Some((rm, b, true)),
                    None => ref_edits::default_remote(&remotes).map(|rm| (rm, local.clone(), false)),
                };
                let commits = match &target {
                    Some((rm, b, true)) => history_edits::commits(&[&format!("{rm}/{b}..{full}")], &url, 50),
                    Some((rm, _, false)) => history_edits::commits(&[&full, "--not", &format!("--remotes={rm}")], &url, 50),
                    None => Vec::new(),
                };
                let base = match &target {
                    Some((rm, b, true)) => Some(format!("refs/remotes/{rm}/{b}")),
                    _ => None,
                };
                let files = super::push_review::pushed_files(&commits, base.as_deref(), &full, &url);
                Plan { remotes, target, commits, files }
            },
            move |app: &mut App, plan: Plan| {
                let local = r.short_name.clone();
                let Some((remote_name, branch, follows)) = plan.target else {
                    if plan.remotes.is_empty() {
                        app.show_toast(l("This repository has no remote to push to", "这个仓库没有可推送的远程"));
                    } else {
                        app.pick_remote_branch(super::push_targets::RemoteBranchUse::Push { local }, id);
                    }
                    return;
                };
                let destination = format!("{remote_name}/{branch}");
                if follows {
                    if r.behind > 0 {
                        let text = lf!("{destination} has commits {local} doesn't · update {local} first", "{destination} 有 {local} 没有的提交 · 请先更新 {local}");
                        app.show_nothing_to_push(text, local, id);
                        return;
                    }
                    if plan.commits.is_empty() {
                        let text = lf!("Nothing to push · {local} is level with {destination}", "没有要推送的提交 · {local} 与 {destination} 一致");
                        app.show_nothing_to_push(text, local, id);
                        return;
                    }
                }
                let n = plan.commits.len();
                let title = if !follows {
                    lf!("Push {local} to {remote_name}?", "把 {local} 推送到 {remote_name}？")
                } else if n == 1 {
                    lf!("Push 1 commit of {local} to {destination}?", "把 {local} 的 1 个提交推送到 {destination}？")
                } else {
                    lf!("Push {n} commits of {local} to {destination}?", "把 {local} 的 {n} 个提交推送到 {destination}？")
                };
                let mut request = DialogRequest::new(DialogStyle::Info, Icon::ArrowUp, title, l("Push", "推送"));
                if !follows {
                    request = request.message(lf!(
                        "{destination} is created if it does not exist yet, and {local} follows it from now on.",
                        "如果 {destination} 还不存在，会创建它；此后 {local} 跟踪它。"
                    ));
                }
                // The commits and the files they change (#96), and a way to look at the changes in the Log first.
                let base = follows.then(|| format!("refs/remotes/{destination}"));
                let pushed = super::push_review::PushedCommits::new(&plan.commits, &r.name, base.as_deref(), &local, &destination)
                    .pushing(&local, remote::RemoteBranch::new(&remote_name, &branch));
                app.offer_push_review(&mut request, &plan.commits, &plan.files, pushed, id);
                request.target = Some(App::push_target(&destination, &local, id));
                let request = request.confirm(move |app| {
                    let (l2, rm, b) = (local.clone(), remote_name.clone(), branch.clone());
                    app.run_activity(
                        lf!("Pushing {local}…", "正在推送 {local}…"),
                        true,
                        id,
                        move |dir, cancel| ref_edits::push_branch(&l2, &rm, &b, !follows, dir, Some(cancel)),
                        move |app, result| {
                            if result.is_ok() {
                                app.end_pushed_commits(id);
                            }
                            app.after_branches_changed(id);
                            match result {
                                Ok(()) => app.show_toast(lf!("Pushed {local} to {destination}", "已把 {local} 推送到 {destination}")),
                                Err(e) => {
                                    let note = if remote::is_rejected_as_behind(&e.message()) {
                                        Some(lf!(
                                            "{destination} has commits {local} doesn't. Update {local} first, then push again.",
                                            "{destination} 有 {local} 没有的提交。请先更新 {local}，再推送。"
                                        ))
                                    } else {
                                        App::remote_note(&e.message())
                                    };
                                    app.show_failure(l("Push failed", "推送失败"), &e, note);
                                }
                            }
                        },
                    );
                });
                app.ask(request);
            },
        );
    }

    // MARK: Archives

    /// "Export Archive…": the files of a commit, branch or tag as a .zip (or .tar.gz, by the name typed).
    pub fn export_archive(&mut self, revision: String, title: String, id: ProjectId) {
        let Some(folder) = self.project(id).map(|p| p.name.clone()) else { return };
        let safe = title.replace(['/', '\\'], "-");
        self.requests.push(PlatformRequest::SaveFile {
            title: l("Export Archive", "导出压缩包"),
            name: format!("{folder}-{safe}.zip"),
            kind: FileKind { name: l("ZIP archive", "ZIP 压缩包"), extension: "zip".into() },
            then: Box::new(move |app, path| app.write_archive(revision, title, path, id)),
        });
    }

    fn write_archive(&mut self, revision: String, title: String, path: PathBuf, id: ProjectId) {
        let file = path.clone();
        self.run_activity(
            lf!("Exporting {title}…", "正在导出 {title}…"),
            false,
            id,
            move |dir, _| ref_edits::archive(&revision, &file, dir),
            move |app, result| match result {
                Ok(()) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    app.show_toast_action(lf!("Exported {title} to {name}", "已把 {title} 导出到 {name}"), l("Show", "显示"), move |app| {
                        app.requests.push(PlatformRequest::Reveal(path))
                    });
                }
                Err(e) => app.show_failure(lf!("Could not export {title}", "无法导出 {title}"), &e, None),
            },
        );
    }

    // MARK: Pull requests

    /// The page that opens a pull request from `r`: for a remote branch itself, for a local branch the one it follows.
    /// None when its remote is not on a host whose pages are known.
    pub fn pull_request_page(r: &GitRef, remote_urls: &HashMap<String, String>) -> Option<String> {
        let remote_branch = match r.kind {
            RefKind::Remote => r.short_name.clone(),
            RefKind::Local if !r.upstream_gone => r.upstream.clone()?,
            _ => return None,
        };
        let remotes: Vec<String> = remote_urls.keys().cloned().collect();
        let (remote_name, branch) = history_edits::split_remote_branch(&remote_branch, &remotes)?;
        if branch == "HEAD" {
            return None;
        }
        ref_edits::pull_request_url(remote_urls.get(&remote_name)?, &branch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str, short: &str, kind: RefKind, upstream: Option<&str>) -> GitRef {
        GitRef {
            name: name.into(),
            short_name: short.into(),
            kind,
            target: String::new(),
            upstream: upstream.map(str::to_string),
            ahead: 0,
            behind: 0,
            upstream_gone: false,
            is_head: false,
            date: 0,
        }
    }

    #[test]
    fn a_pull_request_starts_from_the_branch_on_the_remote() {
        let urls: HashMap<String, String> =
            [("origin".to_string(), "git@github.com:me/app.git".to_string()), ("fork".to_string(), "/tmp/f".to_string())].into_iter().collect();
        let local = branch("refs/heads/fix", "fix", RefKind::Local, Some("origin/fix"));
        assert_eq!(App::pull_request_page(&local, &urls).as_deref(), Some("https://github.com/me/app/pull/new/fix"));
        let remote_branch = branch("refs/remotes/origin/a/b", "origin/a/b", RefKind::Remote, None);
        assert_eq!(App::pull_request_page(&remote_branch, &urls).as_deref(), Some("https://github.com/me/app/pull/new/a/b"));
        assert_eq!(App::pull_request_page(&branch("refs/heads/new", "new", RefKind::Local, None), &urls), None);
        assert_eq!(App::pull_request_page(&branch("refs/remotes/fork/x", "fork/x", RefKind::Remote, None), &urls), None);
        assert_eq!(App::pull_request_page(&branch("refs/tags/v1", "v1", RefKind::Tag, None), &urls), None);
    }
}
