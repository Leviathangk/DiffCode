//! Tags, pushing a branch that is not checked out, dropping a commit, archives, and the web page that opens a pull
//! request (#33): git's own commands, as the Log's and the branches' menus run them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::git::{self, CancelToken, Commit, Result};
use crate::history_edits::{self, HeadMove, ResetMode};
use crate::lang::l;
use crate::lf;

fn run(dir: &Path, args: Vec<String>, cancel: Option<&CancelToken>) -> Result<()> {
    let mut c = git::cmd(dir, args);
    if let Some(t) = cancel {
        c = c.cancel(t);
    }
    c.run().map(|_| ())
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

// MARK: Tags

/// Why `name` cannot be a new tag, or None when it can (the rules of `git check-ref-format`).
pub fn tag_name_problem(name: &str, existing: &HashSet<String>) -> Option<String> {
    let trimmed = name.trim_matches(' ');
    if trimmed.is_empty() {
        return Some(l("Type a name", "请输入名称"));
    }
    if existing.contains(trimmed) {
        return Some(lf!("A tag named “{trimmed}” already exists", "已有名为“{trimmed}”的标签"));
    }
    // The same rules as a branch's, which never clash with branches: tags are names of their own.
    crate::remote::branch_name_problem(trimmed, &HashSet::new()).map(|_| l("Not a valid tag name", "不是有效的标签名"))
}

/// A tag at `commit` with just a name, as the IDE's New Tag makes one.
pub fn create_tag(name: &str, commit: &str, dir: &Path) -> Result<()> {
    run(dir, args(&["tag", name, commit]), None)
}

/// What a tag points at: its own object for an annotated tag (which keeps its message), else the commit.
pub fn tag_object(name: &str, dir: &Path) -> Option<String> {
    let out = git::run_string(dir, ["rev-parse".to_string(), "--verify".into(), "--quiet".into(), format!("refs/tags/{name}")]).ok()?;
    let oid = out.trim();
    (!oid.is_empty()).then(|| oid.to_string())
}

pub fn delete_tag(name: &str, dir: &Path) -> Result<()> {
    run(dir, args(&["tag", "--delete", name]), None)
}

/// Puts a deleted tag back on what it pointed at (`tag_object`), annotated or not.
pub fn restore_tag(name: &str, object: &str, dir: &Path) -> Result<()> {
    run(dir, vec!["update-ref".into(), format!("refs/tags/{name}"), object.into(), String::new()], None)
}

pub fn push_tag(name: &str, remote: &str, dir: &Path, cancel: Option<&CancelToken>) -> Result<()> {
    run(dir, vec!["push".into(), "--quiet".into(), remote.into(), format!("refs/tags/{name}:refs/tags/{name}")], cancel)
}

pub fn delete_remote_tag(name: &str, remote: &str, dir: &Path, cancel: Option<&CancelToken>) -> Result<()> {
    run(dir, vec!["push".into(), "--quiet".into(), remote.into(), "--delete".into(), format!("refs/tags/{name}")], cancel)
}

// MARK: Pushing a branch

/// The remote a branch with no upstream is pushed to: the only one, or "origin" among several.
pub fn default_remote(remotes: &[String]) -> Option<String> {
    if remotes.len() == 1 {
        remotes.first().cloned()
    } else {
        remotes.iter().find(|r| *r == "origin").cloned()
    }
}

/// Pushes a local branch (checked out or not) to `branch` on `remote`; with `set_upstream`, it follows that from now on.
pub fn push_branch(local: &str, remote: &str, branch: &str, set_upstream: bool, dir: &Path, cancel: Option<&CancelToken>) -> Result<()> {
    let mut a = args(&["push", "--quiet"]);
    if set_upstream {
        a.push("--set-upstream".into());
    }
    a.extend([remote.to_string(), format!("refs/heads/{local}:refs/heads/{branch}")]);
    run(dir, a, cancel)
}

// MARK: Dropping a commit

/// Why `commit` cannot be dropped from the current branch, or None when it can: it is on the branch, has a parent,
/// is not a merge, and no merge came after it (replaying the rest would flatten that merge).
pub fn drop_problem(commit: &Commit, dir: &Path) -> Option<String> {
    if commit.is_merge() {
        return Some(l("Merge commits can't be dropped", "合并提交不能丢弃"));
    }
    if commit.parents.is_empty() {
        return Some(l("The first commit can't be dropped", "第一个提交不能丢弃"));
    }
    if !history_edits::is_ancestor(&commit.hash, "HEAD", dir) {
        return Some(l("Only commits of the current branch can be dropped", "只能丢弃当前分支上的提交"));
    }
    if history_edits::count(&["--merges", &format!("{}..HEAD", commit.hash)], dir) > 0 {
        return Some(l("A merge came after it · it can't be dropped here", "它之后有合并提交 · 不能在这里丢弃"));
    }
    None
}

/// Takes `commit` out of the current branch: the commits after it are replayed onto its parent. Stops at conflicts
/// (an error, with the rebase in progress). With `autostash`, local changes are put aside and back.
pub fn drop_commit(commit: &str, autostash: bool, dir: &Path) -> Result<HeadMove> {
    let (branch, before) = (history_edits::current_branch(dir), history_edits::head(dir)?);
    let mut a = args(&["rebase"]);
    if autostash {
        a.push("--autostash".into());
    }
    a.extend(["--onto".to_string(), format!("{commit}^"), commit.to_string()]);
    git::cmd(dir, a).env("GIT_EDITOR", "true").run()?;
    Ok(HeadMove { branch, before, after: history_edits::head(dir)?, mode: ResetMode::Keep, snapshot: None })
}

// MARK: Archives

/// The kind of archive git writes, by the file's name.
pub fn archive_format(file: &Path) -> &'static str {
    let name = file.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        "tar.gz"
    } else if name.ends_with(".tar") {
        "tar"
    } else {
        "zip"
    }
}

/// The archive's name without its extension: "app-v1.0" for "app-v1.0.tar.gz".
pub fn archive_stem(file: &Path) -> String {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for suffix in [".tar.gz", ".tgz", ".tar", ".zip"] {
        if lower.ends_with(suffix) {
            return name[..name.len() - suffix.len()].to_string();
        }
    }
    name
}

/// Writes the files of `revision` to an archive, all in one folder named as the archive is.
pub fn archive(revision: &str, file: &Path, dir: &Path) -> Result<()> {
    let a = vec![
        "archive".to_string(),
        format!("--format={}", archive_format(file)),
        format!("--prefix={}/", archive_stem(file)),
        format!("--output={}", file.display()),
        revision.to_string(),
    ];
    run(dir, a, None)
}

// MARK: Pull requests

/// Each remote and the URL it fetches from.
pub fn remote_urls(dir: &Path) -> HashMap<String, String> {
    parse_remote_urls(&git::run_string(dir, ["remote", "-v"]).unwrap_or_default())
}

/// `git remote -v`: "origin\thttps://… (fetch)" and the same with "(push)".
pub fn parse_remote_urls(text: &str) -> HashMap<String, String> {
    let mut urls = HashMap::new();
    for line in text.lines() {
        let Some(rest) = line.strip_suffix(" (fetch)") else { continue };
        if let Some((name, url)) = rest.split_once('\t') {
            urls.insert(name.to_string(), url.trim().to_string());
        }
    }
    urls
}

/// The web page that starts a pull (merge) request from `branch` of a repository at `remote_url`, on the hosts whose
/// pages are known: GitHub, GitLab (also one's own, named so) and Bitbucket. None for any other.
pub fn pull_request_url(remote_url: &str, branch: &str) -> Option<String> {
    let (host, path) = web_location(remote_url)?;
    let base = format!("https://{host}/{path}");
    let lower = host.to_lowercase();
    if lower == "github.com" || lower.starts_with("github.") {
        return Some(format!("{base}/pull/new/{}", encode(branch, true)));
    }
    if lower.contains("gitlab") {
        return Some(format!("{base}/-/merge_requests/new?merge_request%5Bsource_branch%5D={}", encode(branch, false)));
    }
    if lower == "bitbucket.org" {
        return Some(format!("{base}/pull-requests/new?source={}", encode(branch, false)));
    }
    None
}

/// Percent-encodes a branch name for a URL: in a path its slashes stay.
fn encode(text: &str, path: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (path && b == b'/');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The host and "owner/repository" of a remote's URL, written as git takes them: https://host/owner/repo.git,
/// ssh://git@host:22/owner/repo.git, or git@host:owner/repo.git.
pub fn web_location(remote_url: &str) -> Option<(String, String)> {
    let text = remote_url.trim();
    let (host, path) = if let Some((_, rest)) = text.split_once("://") {
        let (host, path) = rest.split_once('/')?;
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
        let host = host.split_once(':').map_or(host, |(h, _)| h);
        (host, path)
    } else {
        let (host, path) = text.split_once(':')?;
        if host.contains('/') || host.contains('\\') || host.len() == 1 {
            // A local path (C:\… or a folder), not scp-like host:path.
            return None;
        }
        (host.rsplit_once('@').map_or(host, |(_, h)| h), path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (!host.is_empty() && path.contains('/')).then(|| (host.to_string(), path.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::working_tree::tests::{repo, sh};

    #[test]
    fn pull_request_pages_on_the_hosts_that_have_them() {
        let cases: [(&str, &str, Option<&str>); 8] = [
            ("git@github.com:me/app.git", "feature/x", Some("https://github.com/me/app/pull/new/feature/x")),
            ("https://github.com/me/app", "fix", Some("https://github.com/me/app/pull/new/fix")),
            (
                "ssh://git@gitlab.com:2222/group/sub/app.git",
                "a b",
                Some("https://gitlab.com/group/sub/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=a%20b"),
            ),
            (
                "https://user@gitlab.example.com/team/app.git",
                "dev",
                Some("https://gitlab.example.com/team/app/-/merge_requests/new?merge_request%5Bsource_branch%5D=dev"),
            ),
            ("git@bitbucket.org:me/app.git", "dev", Some("https://bitbucket.org/me/app/pull-requests/new?source=dev")),
            ("git@example.com:me/app.git", "dev", None),
            ("/srv/git/app.git", "dev", None),
            ("C:\\repos\\app.git", "dev", None),
        ];
        for (remote, branch, page) in cases {
            assert_eq!(pull_request_url(remote, branch).as_deref(), page, "{remote}");
        }
        let urls = parse_remote_urls("origin\tgit@github.com:me/app.git (fetch)\norigin\tgit@github.com:me/app.git (push)\nfork\t/tmp/f (fetch)\n");
        assert_eq!(urls.get("origin").map(String::as_str), Some("git@github.com:me/app.git"));
        assert_eq!(urls.get("fork").map(String::as_str), Some("/tmp/f"));
        assert_eq!(urls.len(), 2);
    }

    #[test]
    fn names_and_archives() {
        assert!(tag_name_problem("v1.0", &["v1.0".to_string()].into_iter().collect()).is_some());
        assert!(tag_name_problem("bad name", &HashSet::new()).is_some());
        assert!(tag_name_problem("", &HashSet::new()).is_some());
        assert_eq!(tag_name_problem("release/1.2", &HashSet::new()), None);
        assert_eq!(default_remote(&["origin".into()]).as_deref(), Some("origin"));
        assert_eq!(default_remote(&["upstream".into(), "origin".into()]).as_deref(), Some("origin"));
        assert_eq!(default_remote(&["a".into(), "b".into()]), None);
        assert_eq!(archive_format(Path::new("/x/a.tgz")), "tar.gz");
        assert_eq!(archive_format(Path::new("/x/a.ZIP")), "zip");
        assert_eq!(archive_stem(Path::new("/x/app-v1.tar.gz")), "app-v1");
    }

    fn commit(root: &Path, file: &str, text: &str, message: &str) -> String {
        std::fs::write(root.join(file), text).unwrap();
        sh(root, &["add", file]);
        sh(root, &["commit", "-q", "-m", message]);
        sh(root, &["rev-parse", "HEAD"]).trim().to_string()
    }

    fn find(root: &Path, revision: &str, hash: &str) -> Commit {
        history_edits::commits(&[revision], root, 20).into_iter().find(|c| c.hash == hash).unwrap()
    }

    #[test]
    fn tags_are_made_deleted_and_put_back() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        let first = commit(root, "a.txt", "1\n", "one");
        commit(root, "a.txt", "2\n", "two");
        create_tag("v1.0", &first, root).unwrap();
        assert_eq!(sh(root, &["rev-parse", "v1.0^{commit}"]).trim(), first);
        sh(root, &["tag", "-a", "-m", "Release notes", "v2.0"]);
        let annotated = tag_object("v2.0", root).unwrap();
        assert_eq!(sh(root, &["cat-file", "-t", &annotated]).trim(), "tag");
        delete_tag("v2.0", root).unwrap();
        assert_eq!(tag_object("v2.0", root), None);
        restore_tag("v2.0", &annotated, root).unwrap();
        assert_eq!(sh(root, &["tag", "-l", "--format=%(contents:subject)", "v2.0"]).trim(), "Release notes");
    }

    #[test]
    fn dropping_a_commit_replays_the_ones_after_it() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        let first = commit(root, "a.txt", "1\n", "one");
        commit(root, "a.txt", "1\n2\n", "two");
        let unwanted = commit(root, "b.txt", "b\n", "unwanted");
        commit(root, "c.txt", "c\n", "after");
        assert!(drop_problem(&find(root, "HEAD", &first), root).is_some(), "the first commit");
        let target = find(root, "HEAD", &unwanted);
        assert_eq!(drop_problem(&target, root), None);
        let moved = drop_commit(&unwanted, false, root).unwrap();
        assert!(!root.join("b.txt").exists());
        assert_eq!(std::fs::read_to_string(root.join("c.txt")).unwrap(), "c\n");
        assert_eq!(sh(root, &["log", "--format=%s"]).trim(), "after\ntwo\none");
        history_edits::undo_head_move(&moved, root).unwrap();
        assert_eq!(sh(root, &["rev-parse", "HEAD~1"]).trim(), unwanted);
        // Not after a merge.
        sh(root, &["switch", "-q", "-c", "side"]);
        commit(root, "s.txt", "s\n", "side");
        sh(root, &["switch", "-q", "-"]);
        let before_merge = commit(root, "m.txt", "m\n", "main");
        sh(root, &["merge", "-q", "--no-edit", "side"]);
        assert!(drop_problem(&find(root, "HEAD", &before_merge), root).is_some());
    }

    #[test]
    fn an_archive_holds_the_files_in_one_folder() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        let first = commit(root, "a.txt", "1\n", "one");
        commit(root, "b.txt", "b\n", "two");
        let out = tempfile::tempdir().unwrap();
        let tarball = out.path().join("app-v1.tar");
        archive(&first, &tarball, root).unwrap();
        let listing = std::process::Command::new("tar").arg("-tf").arg(&tarball).output().unwrap();
        let names = String::from_utf8_lossy(&listing.stdout).to_string();
        assert!(names.contains("app-v1/a.txt"), "{names}");
        assert!(!names.contains("b.txt"));
        let zip = out.path().join("app-1234567.zip");
        archive(&first, &zip, root).unwrap();
        assert!(std::fs::read(&zip).unwrap().starts_with(b"PK"));
    }

    #[test]
    fn tags_and_branches_go_to_the_remote() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        let root = dir.path();
        commit(root, "a.txt", "1\n", "one");
        let server = tempfile::tempdir().unwrap();
        sh(server.path(), &["init", "-q", "--bare"]);
        sh(root, &["remote", "add", "origin", &server.path().to_string_lossy()]);
        sh(root, &["switch", "-q", "-c", "feature"]);
        let tip = commit(root, "f.txt", "f\n", "feature");
        sh(root, &["switch", "-q", "-"]);
        push_branch("feature", "origin", "feature", true, root, None).unwrap();
        assert_eq!(sh(server.path(), &["rev-parse", "refs/heads/feature"]).trim(), tip);
        assert_eq!(sh(root, &["rev-parse", "--abbrev-ref", "feature@{upstream}"]).trim(), "origin/feature");
        create_tag("v1", &tip, root).unwrap();
        push_tag("v1", "origin", root, None).unwrap();
        assert_eq!(sh(server.path(), &["tag", "-l", "v1"]).trim(), "v1");
        delete_remote_tag("v1", "origin", root, None).unwrap();
        assert_eq!(sh(server.path(), &["tag", "-l", "v1"]).trim(), "");
        assert!(tag_object("v1", root).is_some(), "the tag here stays");
        assert_eq!(remote_urls(root).get("origin").map(|u| u.trim_end_matches('/').to_string()), Some(server.path().to_string_lossy().trim_end_matches('/').to_string()));
    }
}
