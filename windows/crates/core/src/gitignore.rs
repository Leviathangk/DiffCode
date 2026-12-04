//! Lines for `.gitignore` or `.git/info/exclude`, written when files git does not track are added to one of them from
//! a right-click, and undone like any other edit.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::git;
use crate::working_tree::{make_backup_directory, stamp, Backup, Entry, Record, Result};

/// The line that leaves out exactly `path` (relative to the repository's folder, forward slashes): anchored with a
/// leading slash, so a file of the same name in another folder stays; a folder ends in a slash; the characters
/// patterns treat as wildcards, and trailing spaces, are escaped.
pub fn pattern(path: &str, is_directory: bool) -> String {
    let mut escaped = String::with_capacity(path.len() + 2);
    for c in path.chars() {
        if matches!(c, '\\' | '*' | '?' | '[') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    // git drops spaces at the end of a line unless each is escaped.
    let spaces = escaped.len() - escaped.trim_end_matches(' ').len();
    if spaces > 0 {
        escaped.truncate(escaped.len() - spaces);
        escaped.push_str(&"\\ ".repeat(spaces));
    }
    format!("/{escaped}{}", if is_directory { "/" } else { "" })
}

/// `data` with each of `patterns` it does not have yet on a line of its own at the end, in the file's own line
/// endings; its bytes before that are left as they were. None when it already has every one of them.
pub fn appending(patterns: &[String], data: &[u8]) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(data);
    let mut seen: HashSet<&str> = text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line)).collect();
    let missing: Vec<&String> = patterns.iter().filter(|p| seen.insert(p.as_str())).collect();
    if missing.is_empty() {
        return None;
    }
    let newline: &[u8] = if text.contains("\r\n") { b"\r\n" } else { b"\n" };
    let mut result = data.to_vec();
    if result.last().is_some_and(|b| *b != b'\n') {
        result.extend_from_slice(newline);
    }
    for p in missing {
        result.extend_from_slice(p.as_bytes());
        result.extend_from_slice(newline);
    }
    Some(result)
}

/// Where git keeps this clone's own ignore list, `.git/info/exclude` (in the main repository's folder for a linked
/// work tree; through the share for a WSL repository).
pub fn exclude_file(root: &Path) -> Result<PathBuf> {
    let out = git::run_string(root, ["rev-parse", "--git-path", "info/exclude"])?;
    let path = git::path_from_git(root, out.trim_end_matches(['\r', '\n']));
    Ok(if path.is_absolute() { path } else { root.join(path) })
}

/// Adds `patterns` to the ignore file at `file`, made if missing, keeping a copy of what it held so that undoing gives
/// it back. None when it already has all of them. Written in place, so a linked file stays linked.
pub fn add_patterns(patterns: &[String], file: &Path) -> Result<Option<Record>> {
    let old = match std::fs::read(file) {
        Ok(data) => Some(data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let Some(new) = appending(patterns, old.as_deref().unwrap_or_default()) else { return Ok(None) };
    let directory = make_backup_directory()?;
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ".gitignore".into());
    let backup = match &old {
        Some(data) => {
            let copy = directory.join(&name);
            std::fs::write(&copy, data)?;
            Some(Backup::Copy(copy))
        }
        None => None,
    };
    let parent = file.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&parent)?;
    std::fs::write(file, new)?;
    let mut record = Record::new(&parent);
    record.entries.push(Entry { path: name, backup, after: stamp(file) });
    record.directory = Some(directory);
    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::working_tree::undo;
    use std::process::Command;

    fn repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("diffcode-ignore-{}", crate::diff::unique_name()));
        std::fs::create_dir_all(&dir).unwrap();
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.name", "Test Author"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "commit.gpgsign", "false"],
        ] {
            assert!(Command::new("git").args(&args).current_dir(&dir).status().unwrap().success());
        }
        dir
    }

    fn write(root: &Path, path: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x\n").unwrap();
    }

    fn untracked(root: &Path) -> Vec<String> {
        let out = git::run_string(root, ["status", "--porcelain", "--untracked-files=all"]).unwrap();
        let mut paths: Vec<String> = out.lines().filter_map(|l| l.strip_prefix("?? ")).map(str::to_string).collect();
        paths.sort();
        paths
    }

    #[test]
    fn a_pattern_is_anchored_and_escaped() {
        assert_eq!(pattern(".wiscode", true), "/.wiscode/");
        assert_eq!(pattern("build/out.log", false), "/build/out.log");
        assert_eq!(pattern("a*b?[c].txt", false), "/a\\*b\\?\\[c].txt");
        assert_eq!(pattern("back\\slash", false), "/back\\\\slash");
        assert_eq!(pattern("two  ", false), "/two\\ \\ ");
        // At the start of a line these would be a comment or a negation; after the slash they are plain.
        assert_eq!(pattern("#notes", false), "/#notes");
        assert_eq!(pattern("!keep", false), "/!keep");
    }

    #[test]
    fn patterns_join_the_file_in_its_own_line_endings_and_only_once() {
        let s = |v: Option<Vec<u8>>| v.map(|d| String::from_utf8(d).unwrap());
        assert_eq!(s(appending(&["/a/".into()], b"")), Some("/a/\n".into()));
        assert_eq!(s(appending(&["/b".into()], b"*.log")), Some("*.log\n/b\n".into()));
        assert_eq!(s(appending(&["/b".into(), "/c".into()], b"*.log\r\n/b\r\n")), Some("*.log\r\n/b\r\n/c\r\n".into()));
        assert_eq!(appending(&["/b".into(), "/b".into()], b"/b\n"), None);
        assert_eq!(s(appending(&["/d".into(), "/d".into()], b"")), Some("/d\n".into()));
    }

    #[test]
    fn a_folder_added_to_gitignore_leaves_the_list_and_undo_takes_the_file_away() {
        let root = repo();
        write(&root, ".wiscode/ci-cache/flutter/a.dart");
        write(&root, ".wiscode/runtime-assets/b.json");
        write(&root, "lib/.wiscode/c.txt");
        write(&root, "notes.md");
        let file = root.join(".gitignore");
        let record = add_patterns(&[pattern(".wiscode", true)], &file).unwrap().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "/.wiscode/\n");
        assert_eq!(untracked(&root), [".gitignore", "lib/.wiscode/c.txt", "notes.md"]);
        assert!(add_patterns(&["/.wiscode/".into()], &file).unwrap().is_none());
        let (_, skipped) = undo(&record);
        assert_eq!(skipped, 0);
        assert!(!file.exists(), "the .gitignore made for it is gone again");
        assert_eq!(untracked(&root).len(), 4);
        record.discard();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_wildcard_in_a_name_ignores_only_that_file_and_undo_gives_the_old_file_back() {
        let root = repo();
        std::fs::write(root.join(".gitignore"), "*.log").unwrap();
        // Windows allows no `*` in a file name; brackets it does.
        let mut names = vec!["[x].md", "x.md"];
        let mut patterns = vec![pattern("[x].md", false)];
        if cfg!(not(windows)) {
            names.extend(["a*b.txt", "aXb.txt"]);
            patterns.push(pattern("a*b.txt", false));
        }
        for name in &names {
            write(&root, name);
        }
        let file = root.join(".gitignore");
        let record = add_patterns(&patterns, &file).unwrap().unwrap();
        let expected: &[&str] = if cfg!(windows) { &[".gitignore", "x.md"] } else { &[".gitignore", "aXb.txt", "x.md"] };
        assert_eq!(untracked(&root), expected);
        let _ = undo(&record);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "*.log");
        record.discard();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_exclude_file_is_this_clones_own_even_in_a_linked_work_tree() {
        let root = repo();
        let exclude = exclude_file(&root).unwrap();
        assert_eq!(exclude.canonicalize().unwrap(), root.join(".git/info/exclude").canonicalize().unwrap());
        write(&root, "a.txt");
        for args in [vec!["add", "-A"], vec!["commit", "-q", "-m", "Initial import"]] {
            assert!(Command::new("git").args(&args).current_dir(&root).status().unwrap().success());
        }
        let linked = root.join("linked");
        assert!(Command::new("git").args(["worktree", "add", "-q"]).arg(&linked).args(["-b", "side"]).current_dir(&root).status().unwrap().success());
        let from_linked = exclude_file(&linked).unwrap();
        assert_eq!(from_linked.canonicalize().unwrap(), exclude.canonicalize().unwrap());
        write(&linked, "scratch/y.txt");
        let record = add_patterns(&["/scratch/".into()], &from_linked).unwrap().unwrap();
        assert!(untracked(&linked).iter().all(|p| !p.starts_with("scratch/")));
        assert!(!linked.join(".gitignore").exists());
        record.discard();
        let _ = std::fs::remove_dir_all(&root);
    }
}
