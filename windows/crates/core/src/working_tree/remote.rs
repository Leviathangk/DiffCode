//! The working tree's file operations on another computer (#13): the files are copied, moved and checked where they
//! are, by commands in its ssh connections, so that nothing but the answers crosses the network, and permissions and
//! links stay what they were.
//!
//! The copies an operation keeps for undoing it live on that computer, in a folder beside the repository's own files
//! (`.git/diffcode-undo`), on the same disk, so that moving a file there and back is a rename. Leftovers of an
//! earlier run of DiffCode are cleared after a week.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{Backup, Failure, Record, Result, Stamp};
use crate::lang::l;
use crate::lf;
use crate::ssh::{self, quote};

/// `__dc_st PATH` prints what tells whether a file there changed: "time crc size" (crc and size as `cksum` gives them;
/// of the link's target path for a link), or "-" when nothing is there. Links are not followed.
const STAMP_FUNCTION: &str = "__dc_st() { if [ -L \"$1\" ]; then __dc_c=$(readlink -- \"$1\" | cksum); elif [ -f \"$1\" ]; then __dc_c=$(cksum <\"$1\"); \
elif [ -e \"$1\" ]; then __dc_c='0 0'; else echo -; return; fi; printf '%s %s\\n' \"$($__dc_m \"$1\" 2>/dev/null || echo 0)\" \"$__dc_c\"; }\n";

/// A stamp as `__dc_st` printed it; None for "-" (or anything else it does not print).
fn parse_stamp(text: &str) -> Option<Stamp> {
    let fields: Vec<&str> = text.split(' ').collect();
    let [time, crc, size] = fields[..] else { return None };
    Some(Stamp {
        size: size.parse().ok()?,
        modified: SystemTime::UNIX_EPOCH + Duration::from_secs(time.parse().ok()?),
        crc: Some(crc.parse().ok()?),
    })
}

/// A stamp as `__dc_st` prints it.
fn stamp_text(stamp: &Option<Stamp>) -> String {
    match stamp {
        None => "-".into(),
        Some(s) => {
            let time = s.modified.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            format!("{time} {} {}", s.crc.unwrap_or(0), s.size)
        }
    }
}

/// The path on that computer of a path of DiffCode's.
fn there(path: &Path) -> String {
    ssh::location(path).map(|at| at.path).unwrap_or_default()
}

fn words(paths: &[String]) -> String {
    paths.iter().map(|p| quote(p)).collect::<Vec<_>>().join(" ")
}

/// Runs `script` in `root` there; fails when it cannot be run or does not finish with status 0.
fn run_there(root: &Path, script: &str) -> Result<String> {
    let Some(at) = ssh::location(root) else { return Err(Failure::new("Not on another computer.")) };
    let reply = ssh::run(&at.target, &format!("cd -- {} || exit 3\n{script}", quote(&at.path)), None)
        .map_err(|e| Failure::new(e.message()))?;
    if reply.status != 0 {
        let said = reply.error_text().trim().to_string();
        let label = at.target.label();
        return Err(Failure::new(if said.is_empty() { lf!("The command failed on {label}.", "命令在 {label} 上失败了。") } else { said }));
    }
    Ok(reply.output_text())
}

/// Answer lines of a script that prints one line per path.
fn lines(output: &str, count: usize) -> Result<Vec<String>> {
    let lines: Vec<String> = output.split_terminator('\n').take(count).map(str::to_string).collect();
    if lines.len() < count {
        return Err(Failure::new(l("An answer was cut short.", "回复不完整。")));
    }
    Ok(lines)
}

/// A folder for one operation's copies, beside the files they are copies of.
pub(super) fn make_backup_directory(root: &Path) -> Result<PathBuf> {
    let at = ssh::location(root).ok_or_else(|| Failure::new("Not on another computer."))?;
    let output = run_there(
        root,
        "h=$(git rev-parse --git-path diffcode-undo) || exit 4\n\
         case $h in /*) ;; *) h=$PWD/$h;; esac\n\
         mkdir -p -- \"$h\" || exit 4\n\
         find \"$h\" ! -path \"$h\" -prune -mtime +7 -exec rm -rf -- {} + 2>/dev/null\n\
         mktemp -d \"$h/XXXXXXXX\"",
    )?;
    let path = output.trim();
    if !path.starts_with('/') || !path.contains("/diffcode-undo/") {
        let label = at.target.label();
        return Err(Failure::new(lf!("No folder for the copies could be made on {label}.", "无法在 {label} 上创建存放副本的文件夹。")));
    }
    Ok(at.sibling(path))
}

/// Copies of `paths` in `directory`, named by their place in the list; None for a path with nothing there.
/// `following_links`: a link's target is copied rather than the link.
pub(super) fn back_up(paths: &[String], root: &Path, directory: &Path, following_links: bool) -> Result<Vec<Option<PathBuf>>> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let output = run_there(
        root,
        &format!(
            "d={}; i=0\nfor f in {}; do\n  if [ -e \"$f\" ] || [ -L \"$f\" ]; then cp {} -- \"$f\" \"$d/$i\" && echo 1 || echo e; else echo 0; fi\n  i=$((i+1))\ndone",
            quote(&there(directory)),
            words(paths),
            if following_links { "-p" } else { "-pPR" }
        ),
    )?;
    let at = ssh::location(directory).ok_or_else(|| Failure::new("Not on another computer."))?;
    lines(&output, paths.len())?
        .iter()
        .enumerate()
        .map(|(index, line)| match line.as_str() {
            "1" => Ok(Some(at.sibling(&format!("{}/{index}", at.path)))),
            "0" => Ok(None),
            _ => {
                let path = &paths[index];
                Err(Failure::new(lf!("“{path}” could not be copied.", "无法复制“{path}”。")))
            }
        })
        .collect()
}

/// The stamps of `paths` now, None where nothing is there.
pub(super) fn stamps(paths: &[String], root: &Path) -> Vec<Option<Stamp>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let script = format!("{STAMP_FUNCTION}for f in {}; do __dc_st \"$f\"; done", words(paths));
    match run_there(root, &script).and_then(|output| lines(&output, paths.len())) {
        Ok(lines) => lines.iter().map(|line| parse_stamp(line)).collect(),
        Err(_) => paths.iter().map(|_| None).collect(),
    }
}

/// Removes the files at `paths` (not folders).
pub(super) fn remove_files(paths: &[String], root: &Path) -> Result<()> {
    if !paths.is_empty() {
        run_there(root, &format!("rm -f -- {}", words(paths)))?;
    }
    Ok(())
}

/// Where there is no Recycle Bin: moves the files and folders at `paths` into `directory`, named by their place in the
/// list. Returns where each went (None for a path with nothing there) and the paths that could not be moved.
pub(super) fn move_away(paths: &[String], root: &Path, directory: &Path) -> Result<(Vec<Option<PathBuf>>, Vec<String>)> {
    if paths.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let output = run_there(
        root,
        &format!(
            "d={}; i=0\nfor f in {}; do\n  if [ -e \"$f\" ] || [ -L \"$f\" ]; then mv -- \"$f\" \"$d/$i\" && echo 1 || echo e; else echo 0; fi\n  i=$((i+1))\ndone",
            quote(&there(directory)),
            words(paths)
        ),
    )?;
    let at = ssh::location(directory).ok_or_else(|| Failure::new("Not on another computer."))?;
    let mut moved = Vec::new();
    let mut failed = Vec::new();
    for (index, line) in lines(&output, paths.len())?.iter().enumerate() {
        moved.push((line == "1").then(|| at.sibling(&format!("{}/{index}", at.path))));
        if line == "e" {
            failed.push(paths[index].clone());
        }
    }
    Ok((moved, failed))
}

/// `undo`'s files there: in one command, each entry is put back only if its file is still what the operation left.
/// Returns the new stamp of every path put back, and how many were left as they were.
/// Moves the file or folder at `path` to `destination` (both relative to `root`), making the folders above it (#81).
pub(super) fn move_item(path: &str, destination: &str, root: &Path) -> Result<()> {
    let make = destination.rsplit_once('/').map(|(parent, _)| format!("mkdir -p -- {} && ", quote(parent))).unwrap_or_default();
    run_there(root, &format!("{make}mv -- {} {}", quote(path), quote(destination)))?;
    Ok(())
}

/// Makes the folder at `path` and those above it.
pub(super) fn make_folder(path: &str, root: &Path) -> Result<()> {
    run_there(root, &format!("mkdir -p -- {}", quote(path)))?;
    Ok(())
}

/// Removes the folders at `paths`, in that order, where they are empty.
pub(super) fn remove_empty_folders(paths: &[String], root: &Path) {
    let script: Vec<String> = paths.iter().map(|p| format!("rmdir -- {} 2>/dev/null", quote(p))).collect();
    let _ = run_there(root, &(script.join("\n") + "\ntrue"));
}

pub(super) fn undo_there(record: &Record) -> (Vec<(String, Option<Stamp>)>, usize) {
    if record.entries.is_empty() {
        return (Vec::new(), 0);
    }
    let mut script = String::from(STAMP_FUNCTION);
    script.push_str(
        "u() {\n\
         \x20 [ \"$(__dc_st \"$1\")\" = \"$2\" ] || { echo s; return; }\n\
         \x20 if [ \"$4\" = 1 ]; then\n\
         \x20   { [ -e \"$3\" ] || [ -L \"$3\" ]; } && mkdir -p -- \"$(dirname -- \"$1\")\" && mv -- \"$3\" \"$1\" || { echo s; return; }\n\
         \x20 else\n\
         \x20   if [ -L \"$1\" ]; then rm -f -- \"$1\" || { echo s; return; }; fi\n\
         \x20   if [ -n \"$3\" ]; then\n\
         \x20     mkdir -p -- \"$(dirname -- \"$1\")\" && mv -f -- \"$3\" \"$1\" || { echo s; return; }\n\
         \x20     [ -L \"$1\" ] || touch -- \"$1\"\n\
         \x20   elif [ \"$2\" != - ]; then rm -f -- \"$1\" || { echo s; return; }\n\
         \x20   fi\n\
         \x20 fi\n\
         \x20 echo \"r $(__dc_st \"$1\")\"\n\
         }\n",
    );
    for entry in &record.entries {
        let (backup, moved) = match &entry.backup {
            Some(Backup::Copy(copy)) => (there(copy), 0),
            Some(Backup::Aside(place)) | Some(Backup::Moved(place)) => (there(place), 1),
            _ => (String::new(), 0),
        };
        script.push_str(&format!("u {} {} {} {moved}\n", quote(&entry.path), quote(&stamp_text(&entry.after)), quote(&backup)));
    }
    let Ok(lines) = run_there(&record.root, &script).and_then(|output| lines(&output, record.entries.len())) else {
        return (Vec::new(), record.entries.len());
    };
    let mut restored = Vec::new();
    let mut skipped = 0;
    for (entry, line) in record.entries.iter().zip(lines) {
        match line.strip_prefix("r ") {
            Some(stamp) => restored.push((entry.path.clone(), parse_stamp(stamp))),
            None => skipped += 1,
        }
    }
    (restored, skipped)
}

/// Removes folders of copies there, in the background.
pub(super) fn discard(directories: Vec<PathBuf>) {
    let folders: Vec<(ssh::Target, String)> = directories
        .iter()
        .filter_map(|d| ssh::location(d))
        // Only ever a folder `make_backup_directory` made.
        .filter(|at| at.path.contains("/diffcode-undo/"))
        .map(|at| (at.target, at.path))
        .collect();
    if folders.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for (target, path) in folders {
            let _ = ssh::run(&target, &format!("rm -rf -- {}", quote(&path)), None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The operations on a repository "on another computer", with a local shell standing in for ssh.
    #[cfg(unix)]
    mod there {
        use crate::git::{self, ChangeKind, FileChange};
        use crate::ssh::tests::stand_in;
        use crate::ssh::{self, Location, Target};
        use crate::working_tree::tests::{repo, sh};
        use crate::working_tree::*;
        use std::path::{Path, PathBuf};

        fn remote(root: &Path) -> PathBuf {
            Location { target: Target::parse("test@stand-in-edits").unwrap(), path: root.to_string_lossy().into_owned() }.to_path()
        }

        fn read(root: &Path, path: &str) -> Option<String> {
            std::fs::read_to_string(root.join(path)).ok()
        }

        fn changes(there: &Path) -> Vec<FileChange> {
            git::status(there, None).unwrap().changes
        }

        fn pick(changes: &[FileChange], paths: &[&str]) -> Vec<FileChange> {
            changes.iter().filter(|c| paths.contains(&c.path.as_str())).cloned().collect()
        }

        #[test]
        fn rollback_hunks_delete_and_undo_there() {
            if !git::is_available() {
                return;
            }
            stand_in();
            let dir = repo();
            let root = dir.path().canonicalize().unwrap();
            let there = remote(&root);
            std::fs::write(root.join("a.txt"), "one\n").unwrap();
            std::fs::write(root.join("docs.md"), "# Docs\nSome text.\n").unwrap();
            std::fs::write(root.join("run.sh"), "#!/bin/sh\necho one\necho two\n").unwrap();
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(root.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            sh(&root, &["add", "."]);
            sh(&root, &["commit", "-q", "-m", "init"]);
            std::fs::write(root.join("a.txt"), "two\n").unwrap();
            sh(&root, &["mv", "docs.md", "guide.md"]);
            std::fs::write(root.join("guide.md"), "# Docs\nSome text.\nA new last line.\n").unwrap();

            // Rolled back, with the copies there, and undone.
            let (record, failure) = rollback(&pick(&changes(&there), &["a.txt", "guide.md"]), &there).unwrap();
            assert!(failure.is_none(), "{failure:?}");
            assert_eq!(read(&root, "a.txt").as_deref(), Some("one\n"));
            assert!(root.join("docs.md").exists() && !root.join("guide.md").exists());
            let copies = record.directory.clone().unwrap();
            assert!(ssh::is_remote(&copies));
            let copies_here = PathBuf::from(ssh::location(&copies).unwrap().path);
            assert!(copies_here.starts_with(root.join(".git/diffcode-undo")), "{copies_here:?}");
            let (_, skipped) = undo(&record);
            assert_eq!(skipped, 0);
            assert_eq!(read(&root, "a.txt").as_deref(), Some("two\n"));
            assert_eq!(read(&root, "guide.md").as_deref(), Some("# Docs\nSome text.\nA new last line.\n"));
            assert!(!root.join("docs.md").exists());
            assert!(changes(&there).iter().any(|c| c.path == "guide.md" && c.kind == ChangeKind::Renamed));
            record.discard();
            for _ in crate::util::patience() {
                if !copies_here.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(!copies_here.exists(), "the copies go with the record");

            // Undo leaves a file alone once it changed again.
            let (record, _) = rollback(&pick(&changes(&there), &["a.txt"]), &there).unwrap();
            std::fs::write(root.join("a.txt"), "written after the rollback\n").unwrap();
            assert_eq!(undo(&record).1, 1);
            assert_eq!(read(&root, "a.txt").as_deref(), Some("written after the rollback\n"));
            record.discard();

            // One hunk, keeping the file executable.
            std::fs::write(root.join("run.sh"), "#!/bin/sh\necho ONE\necho two\n").unwrap();
            let change = pick(&changes(&there), &["run.sh"]).remove(0);
            let request = crate::diff::DiffRequest {
                root: there.clone(),
                path: change.path.clone(),
                old_path: None,
                kind: Some(change.kind),
                source: crate::diff::Source::Worktree { base: "HEAD".into() },
                ignore_whitespace: false,
                index_version: None,
            };
            let doc = crate::diff::load(&request);
            let HunkResult::Reverted(record) = revert_hunk(&request, &doc.hunks()[0], doc.left.lines(), doc.right.lines()).unwrap() else {
                panic!("stale")
            };
            assert_eq!(read(&root, "run.sh").as_deref(), Some("#!/bin/sh\necho one\necho two\n"));
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(root.join("run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
            }
            assert_eq!(undo(&record).1, 0);
            assert_eq!(read(&root, "run.sh").as_deref(), Some("#!/bin/sh\necho ONE\necho two\n"));
            record.discard();

            // New files deleted (kept aside there), a link among them, and brought back.
            std::fs::write(root.join("loose.txt"), "untracked\n").unwrap();
            std::os::unix::fs::symlink("a.txt", root.join("link.txt")).unwrap();
            let (record, failed) = trash(&pick(&changes(&there), &["loose.txt", "link.txt"]), &there).unwrap();
            assert!(failed.is_empty(), "{failed:?}");
            assert_eq!(record.entries.len(), 2);
            assert!(!root.join("loose.txt").exists() && std::fs::symlink_metadata(root.join("link.txt")).is_err());
            assert_eq!(undo(&record).1, 0);
            assert_eq!(read(&root, "loose.txt").as_deref(), Some("untracked\n"));
            assert_eq!(std::fs::read_link(root.join("link.txt")).unwrap(), Path::new("a.txt"));
            record.discard();
        }

        #[test]
        fn ignore_files_there_are_added_to_and_given_back() {
            if !git::is_available() {
                return;
            }
            stand_in();
            let dir = repo();
            let root = dir.path().canonicalize().unwrap();
            let there = remote(&root);
            std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
            std::fs::create_dir_all(root.join("tmp")).unwrap();
            std::fs::write(root.join("tmp/x.txt"), "x\n").unwrap();
            std::fs::create_dir_all(root.join("cache")).unwrap();
            std::fs::write(root.join("cache/y.txt"), "y\n").unwrap();
            let gitignore = there.join(".gitignore");
            let record = crate::gitignore::add_patterns(&["/tmp/".into()], &gitignore, &there).unwrap().unwrap();
            assert_eq!(read(&root, ".gitignore").as_deref(), Some("*.log\n/tmp/\n"));
            assert!(crate::gitignore::add_patterns(&["/tmp/".into()], &gitignore, &there).unwrap().is_none());
            let exclude = crate::gitignore::exclude_file(&there).unwrap();
            assert_eq!(ssh::location(&exclude).unwrap().path, root.join(".git/info/exclude").to_string_lossy());
            let second = crate::gitignore::add_patterns(&["/cache/".into()], &exclude, &there).unwrap().unwrap();
            let listed: Vec<String> = changes(&there).iter().map(|c| c.path.clone()).collect();
            assert_eq!(listed, [".gitignore"]);
            assert_eq!(undo(&record).1, 0);
            assert_eq!(read(&root, ".gitignore").as_deref(), Some("*.log\n"));
            assert_eq!(undo(&second).1, 0);
            assert!(!read(&root, ".git/info/exclude").unwrap_or_default().contains("/cache/"));
            record.discard();
            second.discard();
        }

        #[test]
        fn staging_rollback_there_comes_back_whole() {
            if !git::is_available() {
                return;
            }
            stand_in();
            let dir = repo();
            let root = dir.path().canonicalize().unwrap();
            let there = remote(&root);
            std::fs::write(root.join("a.txt"), "one\n").unwrap();
            std::fs::write(root.join("b.txt"), "bee\n").unwrap();
            sh(&root, &["add", "."]);
            sh(&root, &["commit", "-q", "-m", "init"]);
            std::fs::write(root.join("a.txt"), "staged\n").unwrap();
            std::fs::write(root.join("b.txt"), "BEE staged\n").unwrap();
            sh(&root, &["add", "."]);
            std::fs::write(root.join("a.txt"), "newer\n").unwrap();
            std::fs::write(root.join("b.txt"), "BEE newer\n").unwrap();
            let status = git::status_with(&there, None, true).unwrap();
            let mut targets: Vec<FileChange> = status.unstaged.iter().filter(|c| c.path == "a.txt" || c.path == "b.txt").cloned().collect();
            targets.extend(status.staged.iter().filter(|c| c.path == "b.txt").cloned());
            let (record, failure) = crate::staging::rollback_staging(&targets, &there).unwrap();
            assert!(failure.is_none());
            assert_eq!(read(&root, "a.txt").as_deref(), Some("staged\n"));
            assert_eq!(read(&root, "b.txt").as_deref(), Some("bee\n"));
            undo(&record);
            assert_eq!(read(&root, "a.txt").as_deref(), Some("newer\n"));
            assert_eq!(read(&root, "b.txt").as_deref(), Some("BEE newer\n"));
            assert_eq!(sh(&root, &["show", ":b.txt"]), "BEE staged\n");
            record.discard();
        }
    }

    #[test]
    fn stamps_are_read_and_written_as_the_shell_prints_them() {
        let stamp = parse_stamp("1733390000 4294967295 12").unwrap();
        assert_eq!(stamp.size, 12);
        assert_eq!(stamp.crc, Some(4294967295));
        assert_eq!(stamp_text(&Some(stamp)), "1733390000 4294967295 12");
        assert_eq!(parse_stamp("-"), None);
        assert_eq!(stamp_text(&None), "-");
    }
}
