//! Managing remotes (#41): reading them with their URLs, the names git takes, and adding, renaming, pointing
//! elsewhere and removing one with everything undo needs to put it back.

use std::path::Path;

use crate::git::{self, Error, Result};
use crate::lang::l;
use crate::lf;

/// A remote as the repository's configuration names it: where it fetches from and, when set apart, where pushes go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRemote {
    pub name: String,
    /// `remote.<name>.url`, the first when there are several; empty for a remote without one.
    pub url: String,
    /// `remote.<name>.pushurl` when one is set and differs from `url`.
    pub push_url: Option<String>,
}

/// What removing a remote takes away, put back on undo: its settings, its remote-tracking branches, and the settings
/// of the local branches that followed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedRemote {
    pub name: String,
    pub settings: Vec<Setting>,
    pub refs: Vec<SavedRef>,
    pub tracking: Vec<Tracking>,
    /// Whether `remote.pushDefault` named it.
    pub was_push_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    /// None for a key written without a value, which git reads as true.
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRef {
    pub name: String,
    /// A commit, or for a symbolic ref (`refs/remotes/origin/HEAD`) the ref it points at.
    pub target: String,
    pub symbolic: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracking {
    pub branch: String,
    /// `branch.<name>.merge`, when the branch tracked a branch of this remote.
    pub merge: Option<String>,
    pub tracked: bool,
    /// Whether `branch.<name>.pushRemote` named it.
    pub pushed_to: bool,
}

// MARK: Reading

/// Every remote of the repository, `origin` first and the rest as git lists them.
pub fn remote_list(dir: &Path) -> Result<Vec<GitRemote>> {
    let names: Vec<String> = git::run_string(dir, ["remote"])?.lines().filter(|l| !l.is_empty()).map(str::to_string).collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    // Status 1: nothing matched.
    let config = git::cmd(dir, ["config", "-z", "--get-regexp", "^remote\\."]).ok(&[0, 1]).run_string()?;
    Ok(parse_remotes(&names, &config))
}

/// The remotes named in `names`, with their URLs from `git config -z --get-regexp` output.
pub fn parse_remotes(names: &[String], config: &str) -> Vec<GitRemote> {
    let mut urls: Vec<(String, String)> = Vec::new();
    let mut push_urls: Vec<(String, String)> = Vec::new();
    for (key, value) in config_entries(config) {
        let (Some(key), Some(value)) = (ConfigKey::parse(&key), value) else { continue };
        let Some(name) = key.subsection.filter(|_| key.section == "remote") else { continue };
        match key.variable.as_str() {
            "url" => urls.push((name, value)),
            "pushurl" => push_urls.push((name, value)),
            _ => {}
        }
    }
    let first = |list: &[(String, String)], name: &str| list.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
    names
        .iter()
        .filter(|n| *n == "origin")
        .chain(names.iter().filter(|n| *n != "origin"))
        .map(|name| {
            let url = first(&urls, name).unwrap_or_default();
            let push = first(&push_urls, name).filter(|p| *p != url);
            GitRemote { name: name.clone(), url, push_url: push }
        })
        .collect()
}

/// `git config -z` output: each entry is the key, a newline and the value, or the key alone for a key written without
/// a value.
pub fn config_entries(text: &str) -> Vec<(String, Option<String>)> {
    text.split('\0')
        .filter(|e| !e.is_empty())
        .map(|entry| match entry.split_once('\n') {
            Some((key, value)) => (key.to_string(), Some(value.to_string())),
            None => (entry.to_string(), None),
        })
        .collect()
}

/// A configuration key cut where git cuts it: `section.subsection.variable`, the subsection keeping its dots and case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigKey {
    pub section: String,
    pub subsection: Option<String>,
    pub variable: String,
}

impl ConfigKey {
    pub fn parse(key: &str) -> Option<ConfigKey> {
        let first = key.find('.')?;
        let last = key.rfind('.')?;
        Some(ConfigKey {
            section: key[..first].to_lowercase(),
            subsection: (first != last).then(|| key[first + 1..last].to_string()),
            variable: key[last + 1..].to_lowercase(),
        })
    }
}

/// Why `name` cannot name a new remote, in the user's words; None when it can. Git's own rules for the branches it
/// would make, `refs/remotes/<name>/…`.
pub fn remote_name_problem(name: &str, taken: &[String]) -> Option<String> {
    if name.is_empty() {
        return Some(l("Name the remote", "请填写名称"));
    }
    if name.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some(l("A remote's name has no spaces", "名称里不能有空格"));
    }
    let refused = name.chars().any(|c| "~^:?*[\\".contains(c))
        || name.contains("..")
        || name.contains("@{")
        || name.starts_with('-')
        || name.ends_with('.')
        || name.split('/').any(|c| c.is_empty() || c.starts_with('.') || c.ends_with(".lock"));
    if refused {
        return Some(lf!("Git does not accept “{name}” as a name", "Git 不接受“{name}”这个名称"));
    }
    if taken.iter().any(|t| t == name) {
        return Some(lf!("There is a remote named “{name}” already", "已经有名为“{name}”的远程仓库"));
    }
    None
}

/// Why `url` cannot be a remote's address; None when it can.
pub fn remote_url_problem(url: &str) -> Option<String> {
    if url.is_empty() {
        return Some(l("Enter the address", "请填写地址"));
    }
    if url.contains(['\n', '\r']) {
        return Some(l("An address is one line", "地址只能有一行"));
    }
    None
}

// MARK: Changing

pub fn add_remote(name: &str, url: &str, dir: &Path) -> Result<()> {
    git::run(dir, ["remote", "add", "--", name, url]).map(|_| ())
}

/// `git remote <command>` on `names`. Older versions of git take no `--` before them (seen in 2.24); only a name that
/// looks like an option needs it.
fn naming<'a>(command: &'a str, names: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["remote", command];
    if names.iter().any(|n| n.starts_with('-')) {
        args.push("--");
    }
    args.extend(names);
    args
}

/// Renames a remote with its remote-tracking branches; the branches that track it follow.
pub fn rename_remote(name: &str, new_name: &str, dir: &Path) -> Result<()> {
    git::run(dir, naming("rename", &[name, new_name])).map(|_| ())
}

/// Points a remote somewhere else; a separate push URL stays as it is.
pub fn set_remote_url(name: &str, url: &str, dir: &Path) -> Result<()> {
    let key = format!("remote.{name}.url");
    let current = git::cmd(dir, ["config", "--get", key.as_str()]).ok(&[0, 1]).run_string()?;
    if current.trim_end_matches(['\n', '\r']).is_empty() {
        // `set-url` changes a URL there is; a remote without one gets its first.
        git::run(dir, ["config", "--local", "--", key.as_str(), url]).map(|_| ())
    } else {
        git::run(dir, ["remote", "set-url", "--", name, url]).map(|_| ())
    }
}

/// Takes a remote's URL away, when undoing what gave a remote without one its first.
pub fn unset_remote_url(name: &str, dir: &Path) -> Result<()> {
    let key = format!("remote.{name}.url");
    git::cmd(dir, ["config", "--local", "--unset-all", key.as_str()]).ok(&[0, 5]).run().map(|_| ())
}

/// Removes a remote, its remote-tracking branches and the tracking settings that named it, and hands back what
/// `restore_remote` needs to put them back.
pub fn remove_remote(name: &str, dir: &Path) -> Result<RemovedRemote> {
    let remote_config = git::cmd(dir, ["config", "--local", "-z", "--get-regexp", "^remote\\."]).ok(&[0, 1]).run_string()?;
    let branch_config = git::cmd(dir, ["config", "--local", "-z", "--get-regexp", "^branch\\."]).ok(&[0, 1]).run_string()?;
    let pattern = format!("refs/remotes/{name}");
    let refs = git::run_string(dir, ["for-each-ref", "--format=%(objectname)%00%(refname)%00%(symref)", pattern.as_str()])?;
    let removed = removed_remote(name, &remote_config, &branch_config, &refs);
    git::run(dir, naming("remove", &[name]))?;
    Ok(removed)
}

/// What removing `name` takes away, from `git config --local -z --get-regexp` output for `remote.` and `branch.` and
/// `for-each-ref` lines of object, ref and symbolic target separated by NULs.
pub fn removed_remote(name: &str, remote_config: &str, branch_config: &str, refs: &str) -> RemovedRemote {
    let mut settings = Vec::new();
    let mut was_push_default = false;
    for (key, value) in config_entries(remote_config) {
        let Some(parsed) = ConfigKey::parse(&key) else { continue };
        if parsed.section != "remote" {
            continue;
        }
        if parsed.subsection.as_deref() == Some(name) {
            settings.push(Setting { key, value });
        } else if parsed.subsection.is_none() && parsed.variable == "pushdefault" && value.as_deref() == Some(name) {
            was_push_default = true;
        }
    }
    // Per branch, in the order the configuration names them.
    #[derive(Default)]
    struct BranchConfig {
        branch: String,
        remote: Option<String>,
        merge: Option<String>,
        push_remote: Option<String>,
    }
    let mut branches: Vec<BranchConfig> = Vec::new();
    for (key, value) in config_entries(branch_config) {
        let (Some(parsed), Some(value)) = (ConfigKey::parse(&key), value) else { continue };
        let Some(branch) = parsed.subsection.filter(|_| parsed.section == "branch") else { continue };
        if !["remote", "merge", "pushremote"].contains(&parsed.variable.as_str()) {
            continue;
        }
        let at = match branches.iter().position(|b| b.branch == branch) {
            Some(at) => at,
            None => {
                branches.push(BranchConfig { branch, ..Default::default() });
                branches.len() - 1
            }
        };
        match parsed.variable.as_str() {
            "remote" => branches[at].remote = Some(value),
            "merge" => branches[at].merge = Some(value),
            _ => branches[at].push_remote = Some(value),
        }
    }
    let tracking = branches
        .into_iter()
        .filter_map(|b| {
            let tracked = b.remote.as_deref() == Some(name);
            let pushed_to = b.push_remote.as_deref() == Some(name);
            (tracked || pushed_to).then_some(Tracking { branch: b.branch, merge: if tracked { b.merge } else { None }, tracked, pushed_to })
        })
        .collect();
    let refs = refs
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\0').collect();
            if parts.len() < 2 || parts[1].is_empty() {
                return None;
            }
            Some(match parts.get(2).filter(|s| !s.is_empty()) {
                Some(target) => SavedRef { name: parts[1].to_string(), target: target.to_string(), symbolic: true },
                None => SavedRef { name: parts[1].to_string(), target: parts[0].to_string(), symbolic: false },
            })
        })
        .collect();
    RemovedRemote { name: name.to_string(), settings, refs, tracking, was_push_default }
}

/// Puts back a removed remote as it was: settings in their order, remote-tracking branches at their commits, and the
/// local branches' tracking.
pub fn restore_remote(removed: &RemovedRemote, dir: &Path) -> Result<()> {
    let name = removed.name.as_str();
    if git::run_string(dir, ["remote"])?.lines().any(|l| l == name) {
        return Err(Error::Failed {
            status: 1,
            message: lf!("There is a remote named “{name}” again", "又有了名为“{name}”的远程仓库"),
        });
    }
    for setting in &removed.settings {
        git::run(dir, ["config", "--local", "--add", "--", setting.key.as_str(), setting.value.as_deref().unwrap_or("true")])?;
    }
    let lines: String = removed.refs.iter().filter(|r| !r.symbolic).map(|r| format!("create {} {}\n", r.name, r.target)).collect();
    if !lines.is_empty() {
        git::cmd(dir, ["update-ref", "--stdin"]).stdin(lines.into_bytes()).run()?;
    }
    for link in removed.refs.iter().filter(|r| r.symbolic) {
        git::run(dir, ["symbolic-ref", link.name.as_str(), link.target.as_str()])?;
    }
    for track in &removed.tracking {
        if track.tracked {
            git::run(dir, ["config", "--local", "--", &format!("branch.{}.remote", track.branch), name])?;
            if let Some(merge) = &track.merge {
                git::run(dir, ["config", "--local", "--", &format!("branch.{}.merge", track.branch), merge.as_str()])?;
            }
        }
        if track.pushed_to {
            git::run(dir, ["config", "--local", "--", &format!("branch.{}.pushRemote", track.branch), name])?;
        }
    }
    if removed.was_push_default {
        git::run(dir, ["config", "--local", "--", "remote.pushDefault", name])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::working_tree::tests::{repo, sh};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// Through DiffCode's own git runs: an MSYS2 git would read `main@{upstream}` as `main@upstream` otherwise (#118).
    fn output(root: &Path, args: &[&str]) -> String {
        let out = git::cmd(root, args.iter().copied()).run_string();
        assert!(out.is_ok(), "git {args:?}: {out:?}");
        out.unwrap_or_default().trim().to_string()
    }

    fn config(root: &Path, key: &str) -> Option<String> {
        let out = std::process::Command::new("git").args(["config", "--get-all", key]).current_dir(root).output().unwrap();
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches(['\n', '\r']).to_string())
    }

    #[test]
    fn remotes_are_read_with_their_urls_origin_first() {
        let config = [
            "remote.gitlab.url\nhttps://gitlab.com/me/app.git",
            "remote.gitlab.fetch\n+refs/heads/*:refs/remotes/gitlab/*",
            "remote.origin.url\ngit@github.com:me/app.git",
            "remote.origin.pushurl\ngit@github.com:me/app.git",
            "remote.my.mirror.url\nhttps://example.com/one.git",
            "remote.my.mirror.pushurl\nssh://example.com/two.git",
            "remote.pushdefault\norigin",
        ]
        .join("\0")
            + "\0";
        let remotes = parse_remotes(&names(&["gitlab", "my.mirror", "origin", "bare"]), &config);
        let remote = |name: &str, url: &str, push: Option<&str>| GitRemote {
            name: name.to_string(),
            url: url.to_string(),
            push_url: push.map(str::to_string),
        };
        assert_eq!(
            remotes,
            vec![
                remote("origin", "git@github.com:me/app.git", None),
                remote("gitlab", "https://gitlab.com/me/app.git", None),
                remote("my.mirror", "https://example.com/one.git", Some("ssh://example.com/two.git")),
                remote("bare", "", None),
            ]
        );
    }

    #[test]
    fn config_keys_keep_the_dots_and_case_of_their_subsection() {
        assert_eq!(
            ConfigKey::parse("remote.My.Mirror.URL"),
            Some(ConfigKey { section: "remote".into(), subsection: Some("My.Mirror".into()), variable: "url".into() })
        );
        assert_eq!(
            ConfigKey::parse("Remote.pushDefault"),
            Some(ConfigKey { section: "remote".into(), subsection: None, variable: "pushdefault".into() })
        );
        assert_eq!(ConfigKey::parse("nodots"), None);
        let entries = config_entries("a.b\nvalue\0c.d\0e.f\n\0");
        assert_eq!(
            entries,
            vec![("a.b".to_string(), Some("value".to_string())), ("c.d".to_string(), None), ("e.f".to_string(), Some(String::new()))]
        );
    }

    #[test]
    fn names_git_refuses_are_told_apart() {
        assert_eq!(remote_name_problem("gitlab", &names(&["origin"])), None);
        assert_eq!(remote_name_problem("team/mirror", &[]), None);
        assert_eq!(remote_name_problem("my.remote", &[]), None);
        assert!(remote_name_problem("", &[]).is_some());
        assert!(remote_name_problem("origin", &names(&["origin"])).is_some());
        for bad in [
            "my remote", "a..b", "-f", "a:b", "x~1", "a^", "q?", "s*", "b[1", "back\\slash", "x@{1}", "/lead", "trail/", "dou//ble",
            ".hidden", "a/.b", "end.", "x.lock", "a/b.lock/c", "tab\there",
        ] {
            assert!(remote_name_problem(bad, &[]).is_some(), "{bad}");
        }
        assert!(remote_url_problem("").is_some());
        assert!(remote_url_problem("https://a\nb").is_some());
        assert_eq!(remote_url_problem("../other"), None);
    }

    #[test]
    fn what_removing_takes_away_is_read_from_the_config_and_refs() {
        let remote_config = ["remote.origin.url\nu1", "remote.gitlab.url\nu2", "remote.gitlab.fetch\nf2", "remote.gitlab.mirror", "remote.pushdefault\ngitlab"]
            .join("\0")
            + "\0";
        let branch_config = [
            "branch.main.remote\ngitlab",
            "branch.main.merge\nrefs/heads/main",
            "branch.feature.x.remote\norigin",
            "branch.feature.x.merge\nrefs/heads/x",
            "branch.feature.x.pushremote\ngitlab",
        ]
        .join("\0")
            + "\0";
        let refs = "1111\0refs/remotes/gitlab/main\0\n1111\0refs/remotes/gitlab/HEAD\0refs/remotes/gitlab/main\n";
        let removed = removed_remote("gitlab", &remote_config, &branch_config, refs);
        let setting = |key: &str, value: Option<&str>| Setting { key: key.to_string(), value: value.map(str::to_string) };
        assert_eq!(
            removed.settings,
            vec![setting("remote.gitlab.url", Some("u2")), setting("remote.gitlab.fetch", Some("f2")), setting("remote.gitlab.mirror", None)]
        );
        assert!(removed.was_push_default);
        assert_eq!(
            removed.refs,
            vec![
                SavedRef { name: "refs/remotes/gitlab/main".into(), target: "1111".into(), symbolic: false },
                SavedRef { name: "refs/remotes/gitlab/HEAD".into(), target: "refs/remotes/gitlab/main".into(), symbolic: true },
            ]
        );
        assert_eq!(
            removed.tracking,
            vec![
                Tracking { branch: "main".into(), merge: Some("refs/heads/main".into()), tracked: true, pushed_to: false },
                Tracking { branch: "feature.x".into(), merge: None, tracked: false, pushed_to: true },
            ]
        );
    }

    /// Adds, renames, repoints, removes and restores remotes of the repository at `root`, reached as `dir` (here, or
    /// "on another computer").
    fn add_rename_repoint_remove_and_restore(root: &Path, dir: &Path) {
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        sh(root, &["add", "a.txt"]);
        sh(root, &["commit", "-q", "-m", "First"]);
        add_remote("origin", "https://example.com/app.git", dir).unwrap();
        add_remote("work.mirror", "git@example.com:team/app.git", dir).unwrap();
        let remotes = remote_list(dir).unwrap();
        assert_eq!(remotes.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["origin", "work.mirror"]);
        assert_eq!(remotes[1].url, "git@example.com:team/app.git");

        // What a fetch from it would have left: its branches, its HEAD, and a branch tracking it.
        let head = output(root, &["rev-parse", "HEAD"]);
        sh(root, &["update-ref", "refs/remotes/work.mirror/main", &head]);
        sh(root, &["update-ref", "refs/remotes/work.mirror/topic/one", &head]);
        sh(root, &["symbolic-ref", "refs/remotes/work.mirror/HEAD", "refs/remotes/work.mirror/main"]);
        sh(root, &["config", "branch.main.remote", "work.mirror"]);
        sh(root, &["config", "branch.main.merge", "refs/heads/main"]);
        sh(root, &["config", "remote.pushDefault", "work.mirror"]);

        rename_remote("work.mirror", "mirror", dir).unwrap();
        assert_eq!(output(root, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "mirror/main");
        set_remote_url("mirror", "ssh://example.com/elsewhere.git", dir).unwrap();
        let remotes = remote_list(dir).unwrap();
        assert_eq!(
            remotes[1],
            GitRemote { name: "mirror".into(), url: "ssh://example.com/elsewhere.git".into(), push_url: None }
        );

        let removed = remove_remote("mirror", dir).unwrap();
        assert_eq!(remote_list(dir).unwrap().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["origin"]);
        assert_eq!(output(root, &["for-each-ref", "refs/remotes/mirror"]), "");
        assert_eq!(config(root, "branch.main.remote"), None);
        assert_eq!(config(root, "remote.pushDefault"), None);
        assert_eq!(removed.refs.len(), 3);

        restore_remote(&removed, dir).unwrap();
        assert_eq!(remote_list(dir).unwrap().iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["origin", "mirror"]);
        assert_eq!(config(root, "remote.mirror.url").as_deref(), Some("ssh://example.com/elsewhere.git"));
        assert_eq!(config(root, "remote.mirror.fetch").as_deref(), Some("+refs/heads/*:refs/remotes/mirror/*"));
        assert_eq!(output(root, &["rev-parse", "refs/remotes/mirror/topic/one"]), head);
        assert_eq!(output(root, &["symbolic-ref", "refs/remotes/mirror/HEAD"]), "refs/remotes/mirror/main");
        assert_eq!(output(root, &["rev-parse", "--abbrev-ref", "main@{upstream}"]), "mirror/main");
        assert_eq!(config(root, "remote.pushDefault").as_deref(), Some("mirror"));

        // Undo again, with the name taken meanwhile, says so and changes nothing.
        let again = restore_remote(&removed, dir).unwrap_err();
        assert!(again.message().contains("mirror"), "{again}");
        assert_eq!(config(root, "remote.mirror.url").as_deref(), Some("ssh://example.com/elsewhere.git"));
    }

    #[test]
    fn remotes_are_added_renamed_pointed_elsewhere_and_removed_here() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        add_rename_repoint_remove_and_restore(dir.path(), dir.path());
    }

    #[cfg(unix)]
    #[test]
    fn the_same_works_over_ssh() {
        use crate::ssh::tests::stand_in;
        use crate::ssh::{Location, Target};
        if !git::is_available() {
            return;
        }
        stand_in();
        let dir = repo();
        let root = dir.path().canonicalize().unwrap();
        let there = Location { target: Target::parse("test@stand-in-remotes").unwrap(), path: root.to_string_lossy().into_owned() }.to_path();
        add_rename_repoint_remove_and_restore(&root, &there);
    }

    #[test]
    fn gits_refusal_comes_back_in_its_own_words() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        add_remote("origin", "https://example.com/app.git", dir.path()).unwrap();
        let twice = add_remote("origin", "https://example.com/other.git", dir.path()).unwrap_err();
        assert!(twice.message().contains("origin"), "{twice}");
        assert!(!rename_remote("nothing", "else", dir.path()).unwrap_err().message().is_empty());
    }

    #[test]
    fn a_remote_without_a_url_gets_one_and_gives_it_back() {
        if !git::is_available() {
            return;
        }
        let dir = repo();
        sh(dir.path(), &["config", "remote.bare.fetch", "+refs/heads/*:refs/remotes/bare/*"]);
        set_remote_url("bare", "https://example.com/bare.git", dir.path()).unwrap();
        assert_eq!(config(dir.path(), "remote.bare.url").as_deref(), Some("https://example.com/bare.git"));
        unset_remote_url("bare", dir.path()).unwrap();
        assert_eq!(config(dir.path(), "remote.bare.url"), None);
    }
}
