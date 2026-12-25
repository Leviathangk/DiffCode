//! Cloning a repository from its address (#196): which addresses git can clone from, the folder a clone goes in, and what
//! git says of how far it is. The same rules as in `Cloning.swift`.

use crate::git::{self, CancelToken, Error};
use crate::lang::l;
use crate::ssh::Typed;
use std::path::{Path, PathBuf};
use std::time::Duration;

// MARK: - The address

/// What was typed as an address for git: without the `git clone` it was copied with, and for a page of a repository on a
/// site that shows them (`https://github.com/owner/repo/tree/main`), the repository's own.
pub fn address(typed: &str) -> String {
    let quote = |c: char| c == '"' || c == '\'';
    let line = typed.trim();
    let words: Vec<&str> = line.split_whitespace().map(|w| w.trim_matches(quote)).collect();
    if words.len() > 2 && words[0] == "git" && words[1] == "clone" {
        return repository_of_page(words[2..].iter().find(|w| is_address(w)).copied().unwrap_or(line));
    }
    let address = line.trim_matches(quote);
    // `github.com/owner/repo`, as a browser may show it.
    let parts: Vec<&str> = address.split('/').collect();
    if parts.len() > 2 && parts[0].contains('.') && !parts[0].starts_with('.') && !parts[0].contains([':', '@', '\\']) {
        return repository_of_page(&format!("https://{address}"));
    }
    repository_of_page(address)
}

fn scheme(address: &str) -> Option<(String, &str)> {
    address.split_once("://").map(|(scheme, rest)| (scheme.to_ascii_lowercase(), rest))
}

/// A folder of this computer rather than an address elsewhere.
fn is_folder(text: &str) -> bool {
    Path::new(text).is_absolute() || text.starts_with("~/") || text.starts_with('/')
}

/// Whether git takes it for the address of a repository: a URL, `git@server:owner/repo.git`, or a folder of this computer.
pub fn is_address(text: &str) -> bool {
    if folder_name(text).is_empty() {
        return false;
    }
    if let Some((scheme, _)) = scheme(text) {
        return ["http", "https", "ssh", "git", "file"].contains(&scheme.as_str());
    }
    if is_folder(text) {
        return true;
    }
    let Some((place, path)) = text.split_once(':') else { return false };
    !place.is_empty() && !place.starts_with('-') && !place.contains('/') && !place.contains(char::is_whitespace) && !path.starts_with(':')
}

pub fn problem(typed: &str) -> Option<String> {
    (!is_address(&address(typed)))
        .then(|| l("Type a repository's address: https://github.com/owner/repo.git", "请填写仓库地址，比如 https://github.com/owner/repo.git"))
}

fn repository_of_page(address: &str) -> String {
    let Some((name, rest)) = scheme(address).filter(|(s, _)| s == "http" || s == "https") else { return address.to_string() };
    let page = rest.split(['?', '#']).next().unwrap_or_default();
    let parts: Vec<&str> = page.split('/').filter(|p| !p.is_empty()).collect();
    let site = parts.first().and_then(|p| p.split('@').next_back()).unwrap_or_default().to_ascii_lowercase();
    let own: Vec<&str> = match site.strip_prefix("www.").unwrap_or(&site) {
        "github.com" | "gitee.com" | "bitbucket.org" | "codeberg.org" => parts.into_iter().take(3).collect(),
        // Groups in groups: the repository's own pages are behind a dash.
        "gitlab.com" => parts.into_iter().take_while(|p| *p != "-").collect(),
        _ => return address.to_string(),
    };
    if own.len() < 3 { address.to_string() } else { format!("{name}://{}", own.join("/")) }
}

/// Whether what was typed as a folder on another computer is an address to clone from: a web address, or one of the sites
/// that store repositories, where no folder can be opened. Any other server may be either.
pub fn is_hosted(typed: &str) -> bool {
    let address = address(typed);
    if !is_address(&address) {
        return false;
    }
    if scheme(&address).is_some_and(|(s, _)| ["http", "https", "git"].contains(&s.as_str())) {
        return true;
    }
    const SITES: [&str; 10] = [
        "github.com",
        "ssh.github.com",
        "gist.github.com",
        "gitlab.com",
        "altssh.gitlab.com",
        "gitee.com",
        "bitbucket.org",
        "altssh.bitbucket.org",
        "codeberg.org",
        "ssh.dev.azure.com",
    ];
    Typed::parse(&address).is_some_and(|t| {
        let host = t.target.host.to_ascii_lowercase();
        SITES.contains(&host.as_str()) || host == "vs-ssh.visualstudio.com"
    })
}

impl Typed {
    /// Written as servers that only store repositories have them: `git@server:team/app.git`.
    pub fn looks_cloned(&self) -> bool {
        self.target.user.as_deref() == Some("git") || self.path.ends_with(".git")
    }
}

/// The site of an address, to name it by.
pub fn site(address: &str) -> &str {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let place = rest.split('/').next().unwrap_or_default();
    place.split('@').next_back().and_then(|p| p.split(':').next()).unwrap_or_default()
}

// MARK: - The folder

/// The folder git makes for a clone of `address`: its last part, without ".git". "" when it names none.
pub fn folder_name(address: &str) -> String {
    let slash = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let mut rest = address;
    if let Some((_, after)) = rest.split_once("://") {
        // Only a server so far.
        let Some(path) = after.find('/') else { return String::new() };
        rest = &after[path..];
    } else if !rest.starts_with('/') {
        rest = rest.split_once(':').map_or(rest, |(_, path)| path);
    }
    rest = rest.trim_end_matches(slash);
    if let Some(parent) = rest.strip_suffix(".git").filter(|p| p.ends_with(slash)) {
        rest = parent.trim_end_matches(slash);
    }
    let mut name = rest.rsplit(slash).next().unwrap_or_default();
    for ending in [".git", ".bundle"] {
        name = name.strip_suffix(ending).unwrap_or(name);
    }
    if ["", ".", "..", "~"].contains(&name) { String::new() } else { name.to_string() }
}

/// Where git runs to make `folder`, and `folder` from there: it makes the folders on the way that are missing.
pub fn start(folder: &Path) -> (PathBuf, String) {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut names = vec![name(folder)];
    let mut directory = folder.parent().unwrap_or(folder);
    while !directory.is_dir() {
        let Some(parent) = directory.parent() else { break };
        names.insert(0, name(directory));
        directory = parent;
    }
    (directory.to_path_buf(), names.join("/"))
}

/// Takes away what a stopped clone left in `folder`, which was `there` before (and empty) or was not. Git does so itself,
/// but not once it is writing the files, and never on Windows, where it is ended without a word. A scanner may still hold
/// a file there for a moment.
pub fn clean_up(folder: &Path, there: bool) {
    for _ in 0..20 {
        let left = if there {
            let entries: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
            entries.iter().filter(|p| if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) }.is_err()).count() > 0
        } else {
            folder.exists() && std::fs::remove_dir_all(folder).is_err()
        };
        if !left {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Takes away the folders git made on the way to `folder` from `directory`, now that nothing came of it: empty ones only.
fn remove_way(folder: &Path, directory: &Path) {
    for parent in folder.ancestors().skip(1).take_while(|p| *p != directory && p.starts_with(directory)) {
        if std::fs::remove_dir(parent).is_err() {
            return;
        }
    }
}

// MARK: - What git says

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Preparing,
    Receiving,
    Resolving,
    Writing,
    Large,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub phase: Phase,
    pub percent: Option<u32>,
    /// How much has arrived and how fast, in git's words: "1.20 MiB, 500.00 KiB/s".
    pub amount: String,
}

/// The last thing `text`, a piece of what git wrote, says of how far it is.
pub fn progress(text: &str) -> Option<Progress> {
    text.split(['\r', '\n']).rev().find_map(progress_line)
}

fn progress_line(line: &str) -> Option<Progress> {
    if ["Enumerating", "Counting", "Compressing"].iter().any(|w| line.starts_with(&format!("remote: {w} objects"))) {
        return Some(Progress { phase: Phase::Preparing, percent: None, amount: String::new() });
    }
    let (phase, rest) = [
        ("Receiving objects:", Phase::Receiving),
        ("Resolving deltas:", Phase::Resolving),
        ("Updating files:", Phase::Writing),
        ("Checking out files:", Phase::Writing),
        ("Filtering content:", Phase::Large),
    ]
    .into_iter()
    .find_map(|(start, phase)| Some((phase, line.strip_prefix(start)?)))?;
    let percent: u32 = rest.trim_start().split_once('%')?.0.parse().ok()?;
    let amount = rest.split_once(')').map_or(String::new(), |(_, after)| {
        let parts: Vec<&str> = after.split(", ").map(str::trim).filter(|p| !p.is_empty() && !p.starts_with("done")).collect();
        parts.join(", ").replace(" | ", ", ")
    });
    Some(Progress { phase, percent: Some(percent.min(100)), amount })
}

/// What git wrote without how far it was at each moment: why it failed.
pub fn message(text: &str) -> String {
    let lines: Vec<&str> = text
        .split(['\r', '\n'])
        .filter(|line| !line.is_empty() && progress_line(line).is_none() && !line.starts_with("Cloning into ") && !line.starts_with("remote: Total "))
        .collect();
    lines.join("\n").trim().to_string()
}

/// Whether the repository is there after all, with files missing: git keeps it when only writing them failed.
pub fn left_repository(message: &str) -> bool {
    message.contains("Clone succeeded, but checkout failed")
}

/// Clones the repository at `address` into `folder`, which is not there yet, or empty. Cancelled, nothing of it stays.
pub fn clone(address: &str, folder: &Path, token: &CancelToken, mut on_progress: impl FnMut(Progress) + Send + 'static) -> git::Result<()> {
    let there = folder.exists();
    let (directory, path) = start(folder);
    let source = match address.strip_prefix("~/") {
        Some(rest) => crate::util::home_dir().join(rest).to_string_lossy().into_owned(),
        None => address.to_string(),
    };
    let result = git::cmd(&directory, ["clone", "--progress", "--", &source, &path]).cancel(token).on_error_text(move |text| {
        if let Some(progress) = progress(text) {
            on_progress(progress);
        }
    });
    match result.run() {
        Ok(_) => Ok(()),
        Err(Error::Failed { status, message: said }) => {
            remove_way(folder, &directory);
            Err(Error::Failed { status, message: message(&said) })
        }
        Err(Error::Cancelled) => {
            clean_up(folder, there);
            remove_way(folder, &directory);
            Err(Error::Cancelled)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    #[test]
    fn an_address_is_read_as_it_is_pasted() {
        let https = "https://github.com/owner/repo.git";
        for (typed, expected) in [
            (" https://github.com/owner/repo.git\n", https),
            ("git clone https://github.com/owner/repo.git", https),
            ("git clone --depth 1 -b dev \"https://github.com/owner/repo.git\" folder", https),
            ("git clone git@github.com:owner/repo.git", "git@github.com:owner/repo.git"),
            ("'git@github.com:owner/repo.git'", "git@github.com:owner/repo.git"),
            ("github.com/owner/repo", "https://github.com/owner/repo"),
            ("https://github.com/owner/repo/tree/main/src?tab=readme#top", "https://github.com/owner/repo"),
            ("https://www.github.com/owner/repo/", "https://www.github.com/owner/repo"),
            ("https://gitlab.com/group/sub/repo/-/tree/main", "https://gitlab.com/group/sub/repo"),
            ("https://git.example.com/a/b/c/d", "https://git.example.com/a/b/c/d"),
            ("https://github.com/owner", "https://github.com/owner"),
        ] {
            assert_eq!(address(typed), expected, "{typed}");
        }
    }

    #[test]
    fn what_git_can_clone_from() {
        for address in [
            "https://github.com/owner/repo",
            "http://git.example.com/repo.git",
            "ssh://git@server:2222/srv/repo.git",
            "git://server/repo",
            "file:///srv/repo.git",
            "git@github.com:owner/repo.git",
            "server:repo",
            "/srv/repo",
            "~/code/repo",
        ] {
            assert_eq!(problem(address), None, "{address}");
        }
        // "ext::" runs a command, and a leading dash would be an option.
        for text in
            ["", "repo", "owner/repo", "https://github.com", "https://github.com/", "ftp://server/repo", "ext::sh -c true", "-u:repo", "git clone", "a b:repo", "server:", "/"]
        {
            assert!(problem(text).is_some(), "{text}");
        }
        #[cfg(windows)]
        for folder in [r"C:\work\shop", "C:/work/shop", r"\\server\share\shop", r"\\wsl.localhost\Ubuntu\home\me\shop"] {
            assert_eq!((problem(folder), folder_name(folder).as_str(), is_hosted(folder)), (None, "shop", false), "{folder}");
        }
    }

    #[test]
    fn the_folder_is_named_as_git_names_it() {
        for (address, name) in [
            ("https://github.com/owner/repo.git", "repo"),
            ("https://github.com/owner/repo/", "repo"),
            ("git@github.com:owner/repo.git", "repo"),
            ("server:repo.git", "repo"),
            ("/srv/shop/.git", "shop"),
            ("/srv/shop.git/", "shop"),
            ("ssh://git@server:2222/a/b.c.git", "b.c"),
            ("/srv/shop.bundle", "shop"),
            ("https://github.com", ""),
            ("server:", ""),
            ("/", ""),
            ("server:..", ""),
        ] {
            assert_eq!(folder_name(address), name, "{address}");
        }
    }

    #[test]
    fn addresses_of_sites_that_only_store_repositories() {
        for address in [
            "git@github.com:owner/repo.git",
            "ssh://git@github.com/owner/repo.git",
            "ssh://git@ssh.github.com:443/owner/repo.git",
            "https://git.example.com/repo.git",
            "git@gitee.com:owner/repo.git",
            "git clone git@gitlab.com:a/b.git",
            "GitHub.com:owner/repo",
        ] {
            assert!(is_hosted(address), "{address}");
        }
        for location in ["me@server:/srv/app", "ssh://me@server:2222/srv/app", "git@git.example.com:team/app.git", "me@pc:D:/code/app", ""] {
            assert!(!is_hosted(location), "{location}");
        }
        let looks = |text: &str| Typed::parse(text).unwrap().looks_cloned();
        assert!(looks("git@git.example.com:team/app") && looks("me@server:/srv/app.git") && !looks("me@server:/srv/app"));
        assert_eq!(site("https://me@github.com:443/owner/repo"), "github.com");
        assert_eq!(site("git@github.com:owner/repo.git"), "github.com");
    }

    #[test]
    fn how_far_it_is() {
        let at = |phase, percent, amount: &str| Some(Progress { phase, percent, amount: amount.into() });
        for (text, expected) in [
            ("Cloning into 'repo'...\nremote: Enumerating objects: 12, done.\nremote: Counting objects:  50% (6/12)\r", at(Phase::Preparing, None, "")),
            ("Receiving objects:  42% (5/12), 1.20 MiB | 500.00 KiB/s\r", at(Phase::Receiving, Some(42), "1.20 MiB, 500.00 KiB/s")),
            (
                "Receiving objects:  42% (5/12)\rReceiving objects: 100% (12/12), 2.00 MiB | 1.00 MiB/s, done.\nResolving deltas:  10% (1/10)\r",
                at(Phase::Resolving, Some(10), ""),
            ),
            ("Receiving objects: 100% (12/12), 2.00 MiB | 1.00 MiB/s, done.\n", at(Phase::Receiving, Some(100), "2.00 MiB, 1.00 MiB/s")),
            ("Updating files:  70% (7/10)\r", at(Phase::Writing, Some(70), "")),
            ("Filtering content:  25% (1/4), 1.00 MiB | 2.00 MiB/s\r", at(Phase::Large, Some(25), "1.00 MiB, 2.00 MiB/s")),
            ("Cloning into 'repo'...\nwarning: redirecting to https://example.com/\n", None),
            // Cut in the middle of a line.
            ("ceiving objects:  42% (5", None),
            ("Receiving objects:  4", None),
        ] {
            assert_eq!(progress(text), expected, "{text}");
        }
    }

    #[test]
    fn why_it_failed_is_what_is_left_without_the_progress() {
        let said = "Cloning into 'repo'...\nremote: Enumerating objects: 3, done.\nremote: Total 3 (delta 0), reused 0\nReceiving objects:  42% (5/12)\rfatal: early EOF\n";
        assert_eq!(message(said), "fatal: early EOF");
        let said = "Cloning into 'repo'...\nremote: Repository not found.\nfatal: repository 'x' not found\n";
        assert_eq!(message(said), "remote: Repository not found.\nfatal: repository 'x' not found");
    }

    /// A repository to clone: two files on `main`.
    fn source(root: &Path) -> PathBuf {
        let folder = root.join("origin/shop");
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(folder.join(name), "one\n").unwrap();
        }
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["add", "."],
            &["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "commit", "-qm", "First"],
        ] {
            git::run(&folder, args.iter().copied()).unwrap();
        }
        folder
    }

    fn names(folder: &Path) -> Vec<String> {
        std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    fn file_url(folder: &Path) -> String {
        let path = folder.to_string_lossy().replace('\\', "/");
        format!("file:///{}", path.trim_start_matches('/'))
    }

    #[test]
    fn a_clone_arrives_with_the_folders_on_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let (source, target) = (source(dir.path()), dir.path().join("new/deep/shop"));
        assert_eq!(start(&target), (dir.path().to_path_buf(), "new/deep/shop".to_string()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let list = seen.clone();
        clone(&file_url(&source), &target, &CancelToken::new(), move |p| list.lock().unwrap().push(p)).unwrap();
        assert!(target.join("b.txt").is_file());
        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|p| p.phase == Phase::Receiving && p.percent == Some(100)), "{seen:?}");
    }

    #[test]
    fn a_failed_clone_says_why_and_leaves_no_folders() {
        let dir = tempfile::tempdir().unwrap();
        let said = clone(&file_url(&dir.path().join("nowhere")), &dir.path().join("new/shop"), &CancelToken::new(), |_| {}).unwrap_err().message();
        assert!(said.contains("fatal:") && !said.contains("Cloning into"), "{said}");
        assert!(names(dir.path()).is_empty());
    }

    /// A server that takes connections and never says a word: git waits for it until it is stopped.
    #[test]
    fn a_stopped_clone_leaves_nothing() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://127.0.0.1:{}/shop.git", server.local_addr().unwrap().port());
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        for target in [dir.path().join("new/shop"), empty.clone()] {
            let token = CancelToken::new();
            let (at, stop, from) = (target.clone(), token.clone(), address.clone());
            let work = std::thread::spawn(move || clone(&from, &at, &stop, |_| {}));
            let begun = Instant::now();
            while !target.join(".git").exists() && begun.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(target.join(".git").exists(), "it waits for the server");
            // On Windows, its helper is at the server by then.
            std::thread::sleep(Duration::from_millis(300));
            let stopped = Instant::now();
            token.cancel();
            assert!(matches!(work.join().unwrap(), Err(Error::Cancelled)));
            assert!(stopped.elapsed() < Duration::from_secs(5), "{:?}", stopped.elapsed());
        }
        assert_eq!(names(dir.path()), ["empty"], "that one was there before");
        assert!(names(&empty).is_empty());
    }

    #[test]
    fn what_git_left_is_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        for (name, there) in [("made", false), ("was", true)] {
            let folder = dir.path().join(name);
            std::fs::create_dir_all(folder.join(".git/objects")).unwrap();
            std::fs::write(folder.join("a.txt"), "half").unwrap();
            // Git keeps its objects read only.
            let object = folder.join(".git/objects/one");
            std::fs::write(&object, "half").unwrap();
            let mut access = std::fs::metadata(&object).unwrap().permissions();
            access.set_readonly(true);
            std::fs::set_permissions(&object, access).unwrap();
            clean_up(&folder, there);
        }
        assert_eq!(names(dir.path()), ["was"]);
        assert!(names(&dir.path().join("was")).is_empty());
    }
}
