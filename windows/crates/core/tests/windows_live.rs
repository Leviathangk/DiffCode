//! The conversation with a computer that runs Windows, against the machine itself when it is named in the
//! environment: `DIF_SSH_TEST_WINDOWS` (`me@server`, or an alias from `~/.ssh/config`). Without it there is nothing
//! to test against and every test here returns.
//!
//! A Windows computer has no `/bin/sh`: its ssh hands the command to `cmd.exe` (or to PowerShell), and what starts
//! the shell the conversation goes through is the Git Bash the machine has. Nothing here asks what the computer
//! runs: the first connection tries `exec /bin/sh`, and the failure it gets is what starts the search for Git Bash.
//! So a test that simply uses the computer is a test of that path.

use diffcode_core::ssh::{self, Target};

fn target() -> Option<Target> {
    let host = std::env::var("DIF_SSH_TEST_WINDOWS").ok()?;
    if host.is_empty() {
        return None;
    }
    Target::parse(&host)
}

#[test]
fn a_windows_computer_answers_through_its_git_bash() {
    let Some(target) = target() else { return };
    // The shell starts and the protocol answers: this is the part a Windows computer could not do at all.
    let reply = ssh::run(&target, "echo hello", None).expect("the shell there answers");
    assert_eq!(reply.status, 0, "{}", reply.error_text());
    assert_eq!(reply.output_text().trim(), "hello");
    // A folder named by a drive letter is absolute there, and git names it that way.
    let reply = ssh::run(&target, "cd / && pwd", None).unwrap();
    assert!(ssh::is_absolute_there(reply.output_text().trim()));
    // A command that ends in `exit` must not take the shell with it: it runs in a subshell, so the next command
    // still has a connection to go through. This is the shape of the one that adds a repository.
    let leaving = ssh::run(&target, "[ -d . ] || exit 3; cd -- . || exit 4; echo still-here", None).unwrap();
    assert_eq!(leaving.status, 0, "{}", leaving.error_text());
    assert_eq!(leaving.output_text().trim(), "still-here");
    let after = ssh::run(&target, "echo alive", None).expect("the shell survived `exit`");
    assert_eq!(after.output_text().trim(), "alive");
}

/// A folder there that holds several repositories, as a workspace usually does, is added as all of them.
///
/// `DIF_SSH_TEST_WINDOWS_WORKSPACE` names one (`me@server:E:/work`); the folder must hold at least one repository
/// directly, which is what the test then looks for.
#[test]
fn a_workspace_there_offers_the_repositories_inside_it() {
    let Some(host) = target() else { return };
    let Ok(workspace) = std::env::var("DIF_SSH_TEST_WINDOWS_WORKSPACE") else { return };
    let Some(typed) = ssh::Typed::parse(&workspace) else { panic!("not a folder: {workspace}") };
    assert!(!typed.from_home, "{workspace} must name a path, not a folder in the home one");
    let at = ssh::Location { target: host.clone(), path: typed.path.clone() };
    let found = ssh::nested_repositories(&at, 3);
    assert!(!found.is_empty(), "nothing found in {workspace}");
    for repository in &found {
        // Each is a folder there, named the way git there names it.
        let at = ssh::location(repository).unwrap_or_else(|| panic!("{repository:?}"));
        assert!(at.path.starts_with(&typed.path), "{repository:?}");
        // And git there agrees it is a repository.
        let reply = ssh::run(&host, &format!("cd -- {} && git rev-parse --show-toplevel", ssh::quote(&at.path)), None).unwrap();
        assert_eq!(reply.status, 0, "{repository:?}: {}", reply.error_text());
    }
}

/// A folder there that is a repository itself brings the repositories in its work tree (#125).
///
/// `DIF_SSH_TEST_WINDOWS_NESTED` names one (`me@server:E:/work`) with at least one repository in it, ignored or not
/// tracked.
#[test]
fn a_repository_there_brings_the_repositories_inside_it() {
    if target().is_none() {
        return;
    }
    let Ok(folder) = std::env::var("DIF_SSH_TEST_WINDOWS_NESTED") else { return };
    let Some(typed) = ssh::Typed::parse(&folder) else { panic!("not a folder: {folder}") };
    let at = ssh::Location { target: typed.target.clone(), path: typed.path.clone() };
    let started = std::time::Instant::now();
    let found = diffcode_core::git::repositories_for(&at.to_path(), 3);
    println!("{} repositories in {:?}", found.len(), started.elapsed());
    assert!(found.len() > 1, "nothing found inside {folder}");
    for repository in &found {
        let at = ssh::location(repository).unwrap_or_else(|| panic!("{repository:?}"));
        println!("  {}", at.path);
        // Git there names the same folder, so the project it becomes is the one adding it by itself would make.
        assert_eq!(diffcode_core::git::repository_root(repository).as_ref(), Some(repository));
    }
}

/// The linked work trees of the repositories in that folder (#166): the look at a repository's status notices as many
/// as git lists, and each is a work tree there with the branch git says.
#[test]
fn linked_work_trees_there_are_noticed_and_listed() {
    if target().is_none() {
        return;
    }
    let Ok(folder) = std::env::var("DIF_SSH_TEST_WINDOWS_NESTED") else { return };
    let Some(typed) = ssh::Typed::parse(&folder) else { panic!("not a folder: {folder}") };
    let at = ssh::Location { target: typed.target.clone(), path: typed.path.clone() };
    for repository in diffcode_core::git::repositories_for(&at.to_path(), 3) {
        let directory = diffcode_core::remote::git_directory(&repository).unwrap();
        let started = std::time::Instant::now();
        let noticed = diffcode_core::remote::state(&directory).1.unwrap();
        let (looked, started) = (started.elapsed(), std::time::Instant::now());
        let list = diffcode_core::git::worktrees(&repository);
        println!("{}: {} linked, noticed in {looked:?}, listed in {:?}", ssh::display(&repository), list.len() - 1, started.elapsed());
        assert_eq!(list[0].path, repository);
        assert_eq!(list.iter().skip(1).filter(|w| !w.is_prunable).count(), noticed.lines().count(), "{noticed}");
        for worktree in list.iter().filter(|w| !w.is_prunable) {
            assert_eq!(diffcode_core::git::repository_root(&worktree.path).as_ref(), Some(&worktree.path));
            let status = diffcode_core::git::status(&worktree.path, None).unwrap();
            println!("  {} on {:?}, {} changed", ssh::display(&worktree.path), status.branch, status.changes.len());
            assert_eq!(status.branch.map(|b| format!("refs/heads/{b}")), worktree.branch);
        }
    }
}
