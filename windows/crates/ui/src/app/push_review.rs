//! What a push sends, before it goes (#96): its commits, then the files they change together, each with the lines it
//! gains and loses; and the way to look at those changes in the Log.

use std::path::Path;

use super::dialog::{DialogItem, DialogRequest};
use super::project::{LogRange, ProjectId, ProjectTab};
use super::App;
use crate::core::git::{Commit, FileChange};
use crate::core::history;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote::RemoteBranch;
use crate::icons::Icon;

/// The files a push changes, on a worker thread. `base`: what the remote has now (the upstream), against which they
/// are counted; None for a branch the remote does not have yet, whose commits' own changes are put together.
pub fn pushed_files(commits: &[Commit], base: Option<&str>, head: &str, dir: &Path) -> Vec<FileChange> {
    if commits.is_empty() {
        return Vec::new();
    }
    match base {
        Some(base) => history::compare_files(base, Some(head), dir).unwrap_or_default(),
        None => history::combined_files(commits, dir).map(|files| files.into_iter().map(|f| f.change).collect()).unwrap_or_default(),
    }
}

/// The commits, all of them, and the first `limit` files, under a heading each; the files left out are counted.
pub fn push_items(commits: &[Commit], files: &[FileChange], limit: usize) -> (Vec<DialogItem>, usize) {
    let n = commits.len();
    let mut items = vec![DialogItem {
        title: if n == 1 { l("1 commit", "1 个提交") } else { lf!("{n} commits", "{n} 个提交") },
        is_header: true,
        ..Default::default()
    }];
    items.extend(
        commits.iter().map(|c| DialogItem { title: c.subject.clone(), detail: c.short_hash(), icon: Some(Icon::Circle), ..Default::default() }),
    );
    if files.is_empty() {
        return (items, 0);
    }
    let added = files.iter().filter_map(|f| f.additions).sum();
    let removed = files.iter().filter_map(|f| f.deletions).sum();
    let f = files.len();
    items.push(DialogItem {
        title: if f == 1 { l("1 file changed", "改动了 1 个文件") } else { lf!("{f} files changed", "改动了 {f} 个文件") },
        is_header: true,
        lines: Some((added, removed)),
        ..Default::default()
    });
    items.extend(files.iter().take(limit).map(|c| DialogItem {
        title: c.name().to_string(),
        detail: c.directory().to_string(),
        kind: Some(c.kind),
        lines: c.additions.map(|a| (a, c.deletions.unwrap_or(0))),
        ..Default::default()
    }));
    (items, f.saturating_sub(limit))
}

/// What View Changes in the push dialog lists.
pub struct PushedCommits {
    pub hashes: Vec<String>,
    /// What is pushed ("HEAD", a branch's full name).
    pub include: String,
    /// What the remote has (the upstream), or with none the parent of the first commit the push sends; None when that
    /// is the first commit of all.
    pub exclude: Option<String>,
    pub include_title: String,
    /// Where they go: "origin/main".
    pub target: String,
    /// What the heading's Push asks about, where the push bar would push something else: a branch that is not checked
    /// out, or one that goes to a branch it does not follow (#143).
    pub push: Option<(String, RemoteBranch)>,
}

impl PushedCommits {
    pub fn new(commits: &[Commit], include: &str, base: Option<&str>, include_title: &str, target: &str) -> Self {
        PushedCommits {
            hashes: commits.iter().map(|c| c.hash.clone()).collect(),
            include: include.to_string(),
            exclude: base.map(str::to_string).or_else(|| commits.last().and_then(|c| c.parents.first().cloned())),
            include_title: include_title.to_string(),
            target: target.to_string(),
            push: None,
        }
    }

    pub fn pushing(mut self, local: &str, target: RemoteBranch) -> Self {
        self.push = Some((local.to_string(), target));
        self
    }
}

impl App {
    /// Puts the commits and files in the push dialog, with View Changes.
    pub fn offer_push_review(&mut self, request: &mut DialogRequest, commits: &[Commit], files: &[FileChange], pushed: PushedCommits, id: ProjectId) {
        if commits.is_empty() {
            return;
        }
        (request.items, request.hidden_count) = push_items(commits, files, 300);
        request.width = Some(520.0);
        request.alternate_title = Some(l("View Changes", "查看改动"));
        request.on_alternate = Some(Box::new(move |app: &mut App| app.show_pushed_commits(pushed, id)));
    }

    /// View Changes in the push dialog: the Log lists the commits the push sends and no others (as a comparison's
    /// commits are listed, #37), all of them picked, so that their changes show together. The push bar over the Log
    /// then pushes them.
    pub fn show_pushed_commits(&mut self, pushed: PushedCommits, id: ProjectId) {
        if self.popup.is_some() {
            self.dismiss_popup(false);
        }
        self.selected_group = None;
        if self.selected != Some(id) {
            self.select(id);
        }
        let Some(p) = self.project_mut(id) else { return };
        let n = pushed.hashes.len();
        let target = &pushed.target;
        let heading = if n == 1 { lf!("1 commit to push to {target}", "要推送到 {target} 的 1 个提交") } else { lf!("{n} commits to push to {target}", "要推送到 {target} 的 {n} 个提交") };
        p.history = None;
        p.history_paths.clear();
        p.log_range = pushed.exclude.clone().map(|exclude| LogRange {
            include: pushed.include.clone(),
            exclude,
            include_title: pushed.include_title.clone(),
            exclude_title: pushed.target.clone(),
            newer_side: true,
            heading: Some(heading),
            push: pushed.push.clone(),
        });
        p.log_refs = if pushed.exclude.is_none() && pushed.include != "HEAD" { vec![pushed.include.clone()] } else { Vec::new() };
        p.log_all_branches = false;
        p.log_query.set_text("");
        p.log_author = None;
        p.browsed_path = None;
        p.revision_view = None;
        p.follows_list = true;
        p.show_tab(ProjectTab::Log);
        p.commits.clear();
        p.pick_commit(None);
        p.selected_commit_file_id = None;
        // The docked graph lists them itself when the push sends all there is, and picks them with the Log (#179).
        self.clear_docked_pick(id);
        let Some(p) = self.project_mut(id) else { return };
        let hashes = pushed.hashes;
        p.load_log(
            true,
            n + 1,
            Some(Box::new(move |app: &mut App| {
                if let Some(p) = app.project_mut(id) {
                    let listed: Vec<String> = p.commits.iter().map(|c| c.hash.clone()).filter(|h| hashes.contains(h)).collect();
                    p.selected_commit_id = listed.first().cloned();
                    p.selected_commit_ids = listed.into_iter().collect();
                }
                app.show_log_pick_in_graph(id);
                app.commit_selection_changed(id);
            })),
        );
        self.list_visible = true;
        self.sync_viewer();
        self.focus_list();
    }

    /// Once they are pushed, the Log lists the whole history again, the pushed commits still picked in it.
    pub fn end_pushed_commits(&mut self, id: ProjectId) {
        let Some(p) = self.project_mut(id) else { return };
        if p.log_range.as_ref().is_some_and(|r| r.heading.is_some()) {
            p.log_range = None;
            self.show_log_pick_in_graph(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::git::ChangeKind;

    fn commit(hash: &str, subject: &str) -> Commit {
        Commit {
            hash: hash.into(),
            parents: Vec::new(),
            author: "Test Author".into(),
            email: "test@example.com".into(),
            date: 0,
            refs: Vec::new(),
            subject: subject.into(),
            body: String::new(),
        }
    }

    fn file(path: &str, kind: ChangeKind, lines: Option<(usize, usize)>) -> FileChange {
        let mut change = FileChange::new(path, None, kind);
        change.additions = lines.map(|l| l.0);
        change.deletions = lines.map(|l| l.1);
        change
    }

    #[test]
    fn the_commits_then_the_files_with_their_lines() {
        let commits = [commit("b", "Describe the shop"), commit("a", "Add up the cart")];
        let files = [
            file("docs/notes.md", ChangeKind::Added, Some((1, 0))),
            file("src/cart/Cart.kt", ChangeKind::Modified, Some((2, 1))),
            file("logo.png", ChangeKind::Added, None),
        ];
        let (items, hidden) = push_items(&commits, &files, 300);
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["2 commits", "Describe the shop", "Add up the cart", "3 files changed", "notes.md", "Cart.kt", "logo.png"]);
        let headers: Vec<bool> = items.iter().map(|i| i.is_header).collect();
        assert_eq!(headers, [true, false, false, true, false, false, false]);
        assert_eq!(items[3].lines, Some((3, 1)), "all of them together");
        assert_eq!(items[5].lines, Some((2, 1)));
        assert_eq!(items[5].detail, "src/cart");
        assert_eq!(items[6].lines, None, "a binary file has no lines");
        assert_eq!(hidden, 0);
    }

    #[test]
    fn many_files_are_counted() {
        let files: Vec<FileChange> = (0..5).map(|i| file(&format!("f{i}.txt"), ChangeKind::Modified, Some((1, 1)))).collect();
        let (items, hidden) = push_items(&[commit("a", "One")], &files, 3);
        let titles: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["1 commit", "One", "5 files changed", "f0.txt", "f1.txt", "f2.txt"]);
        assert_eq!(hidden, 2);
        assert_eq!(push_items(&[commit("a", "One")], &[], 300).0.len(), 2, "no files heading without files");
    }

    #[test]
    fn view_changes_lists_what_the_remote_lacks() {
        let mut first = commit("a1", "Start");
        first.parents = vec!["p0".into()];
        let commits = [commit("b2", "Next"), first];
        let followed = PushedCommits::new(&commits, "HEAD", Some("@{upstream}"), "main", "origin/main");
        assert_eq!(followed.exclude.as_deref(), Some("@{upstream}"));
        let new = PushedCommits::new(&commits, "refs/heads/topic", None, "topic", "origin/topic");
        assert_eq!(new.exclude.as_deref(), Some("p0"), "the parent of the first commit sent");
        assert_eq!(new.hashes, ["b2", "a1"]);
    }
}
