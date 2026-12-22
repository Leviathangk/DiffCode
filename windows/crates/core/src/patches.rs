//! Patch files (#141): commits as `git format-patch` writes them, which `git am` and `git apply` both take, and the
//! working tree's changes to some files as one diff for `git apply`. The bytes are git's own, in whatever encoding and
//! with whatever line endings the files have.

use std::path::Path;

use crate::commit::stage;
use crate::git::{self, ChangeKind, FileChange, EMPTY_TREE};
use crate::working_tree::Result;

/// Settings of the user's that would make a patch other people's git cannot read, or that is more than the patch, put
/// back to git's own for one command.
const PLAIN: [&str; 10] = [
    "diff.relative=false",
    "diff.suppressBlankEmpty=false",
    "format.coverLetter=false",
    "format.mboxrd=false",
    "format.signOff=false",
    "format.thread=false",
    "format.useAutoBase=false",
    "i18n.logOutputEncoding=UTF-8",
    "log.showRoot=true",
    "log.showSignature=false",
];

/// How a patch is written whatever the settings are: a/ and b/ before the paths, three lines around each change, and
/// binary files with their contents.
const DIFF: [&str; 9] =
    ["--no-ext-diff", "--no-textconv", "--no-color", "--binary", "-M", "-U3", "--submodule=short", "--src-prefix=a/", "--dst-prefix=b/"];

fn plain(command: &[&str]) -> Vec<String> {
    PLAIN.iter().flat_map(|setting| ["-c", setting]).chain(command.iter().copied()).map(str::to_string).collect()
}

/// Commits as one patch file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitPatch {
    pub data: Vec<u8>,
    /// The commits in it.
    pub count: usize,
    /// Those that have no patch, and are not in it: merges, and commits that change nothing.
    pub left_out: usize,
}

/// `hashes` (newest first, as the lists run) as one patch, a message for each, the oldest first.
pub fn of_commits(hashes: &[String], dir: &Path) -> Result<CommitPatch> {
    let lines = |hashes: &[String]| hashes.iter().flat_map(|h| [h.as_str(), "\n"]).collect::<String>().into_bytes();
    // Git is asked first which of them have a patch: `format-patch -1` of a merge takes the commit before it, and
    // `git am` stops at a message with no change in it.
    let args = plain(&["log", "--no-walk=unsorted", "--stdin", "--no-renames", "--name-only", "--format=%x01%H %P"]);
    let listed = git::cmd(dir, args).stdin(lines(hashes)).run()?;
    let kept = with_patches(&String::from_utf8_lossy(&listed));
    let left_out = hashes.len().saturating_sub(kept.len());
    if kept.is_empty() {
        return Ok(CommitPatch { left_out, ..Default::default() });
    }
    let mut args = plain(&["format-patch", "--stdout", "--no-attach"]);
    args.extend(DIFF.iter().map(|a| a.to_string()));
    let command = match kept.as_slice() {
        // Alone, a commit is where format-patch starts from, not the one it writes.
        [only] => git::cmd(dir, args).arg("-1").arg(only),
        // It writes them from the last to the first.
        _ => git::cmd(dir, args).arg("--no-walk=unsorted").arg("--stdin").stdin(lines(&kept)),
    };
    Ok(CommitPatch { data: command.run()?, count: kept.len(), left_out })
}

/// The commits of `git log --name-only --format=%x01%H %P` with one parent or none, and a file changed.
fn with_patches(log: &str) -> Vec<String> {
    log.split('\u{1}')
        .filter_map(|record| {
            let mut lines = record.lines();
            let hashes: Vec<&str> = lines.next()?.split_whitespace().collect();
            let changes = lines.any(|line| !line.is_empty());
            (matches!(hashes.len(), 1 | 2) && changes).then(|| hashes[0].to_string())
        })
        .collect()
}

/// Whether a change can go in a patch: a file with conflicts has only its markers to show.
pub fn takes(change: &FileChange) -> bool {
    change.kind != ChangeKind::Conflicted
}

/// What the working tree changes in `changes`, against HEAD, whatever of it is staged: unversioned files, deletions and
/// renames too. It is put together in an index of DiffCode's own; the repository's stays as it is. Empty when there is
/// nothing to it.
pub fn of_changes(changes: &[FileChange], root: &Path) -> Result<Vec<u8>> {
    let whole: Vec<FileChange> = changes.iter().filter(|c| takes(c)).cloned().collect();
    if whole.is_empty() {
        return Ok(Vec::new());
    }
    let staged = stage(&whole, &[], root)?;
    let mut args = plain(&["diff", "--cached"]);
    args.extend(DIFF.iter().map(|a| a.to_string()));
    args.push(if staged.unborn { EMPTY_TREE } else { "HEAD" }.to_string());
    Ok(staged.cmd(root, args).run()?)
}

/// A name for a patch file, from a commit's subject or a project's name: its words joined with "-", as format-patch
/// names its files, without what a file's name cannot have on some system, and not too long.
pub fn file_name(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars() {
        let kept = !(c.is_whitespace() || c.is_control() || "/\\:*?\"<>|".contains(c));
        if kept {
            name.push(c);
        } else if !name.ends_with('-') {
            name.push('-');
        }
        if name.chars().count() >= 60 {
            break;
        }
    }
    let name = name.trim_matches(['-', '.']);
    format!("{}.patch", if name.is_empty() { "changes" } else { name })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::working_tree::tests::sh;

    /// A repository with files of every kind, its settings as unhelpful to patches as they get, and a clone of it as it
    /// is before the changes.
    struct Fixture {
        folder: tempfile::TempDir,
        root: PathBuf,
    }

    fn binary(seed: u8) -> Vec<u8> {
        (0..2000u32).map(|i| (i * 7 % 251) as u8 ^ seed).collect()
    }

    impl Fixture {
        fn new() -> Fixture {
            let folder = tempfile::tempdir().unwrap();
            let root = folder.path().join("shop");
            std::fs::create_dir(&root).unwrap();
            let made = Fixture { folder, root };
            sh(&made.root, &["init", "-q", "-b", "main"]);
            made.configure(&made.root);
            made.write("cart.py", b"one\ntwo\nthree\n");
            made.write("old name.txt", b"a\nb\nc\nd\ne\nf\n");
            made.write("gone.txt", b"goodbye\n");
            made.write("windows.txt", b"first\r\nsecond\r\nthird\r\n");
            made.write("gbk.txt", b"\xb9\xba\xce\xef\xb3\xb5\nend");
            made.write("logo.bin", &binary(0));
            made.commit("Start the shop");
            for (key, value) in [
                ("diff.noprefix", "true"),
                ("diff.mnemonicPrefix", "true"),
                ("diff.submodule", "log"),
                ("diff.context", "0"),
                ("color.diff", "always"),
                ("format.attach", "part"),
                ("format.coverLetter", "auto"),
                ("format.noprefix", "true"),
                ("format.signOff", "true"),
                ("log.showRoot", "false"),
            ] {
                sh(&made.root, &["config", key, value]);
            }
            made
        }

        fn configure(&self, root: &Path) {
            for (key, value) in
                [("user.name", "Test Author"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.autocrlf", "false")]
            {
                sh(root, &["config", key, value]);
            }
        }

        fn write(&self, name: &str, data: &[u8]) {
            std::fs::write(self.root.join(name), data).unwrap();
        }

        fn commit(&self, message: &str) -> String {
            sh(&self.root, &["add", "-A"]);
            sh(&self.root, &["commit", "-q", "--allow-empty", "-m", message]);
            self.hash("HEAD")
        }

        fn hash(&self, revision: &str) -> String {
            sh(&self.root, &["rev-parse", revision]).trim().to_string()
        }

        /// A clone of the repository as it is now.
        fn clone(&self, name: &str) -> PathBuf {
            let to = self.folder.path().join(name);
            let from = self.root.to_string_lossy().into_owned();
            sh(self.folder.path(), &["-c", "core.autocrlf=false", "clone", "-q", &from, &to.to_string_lossy()]);
            self.configure(&to);
            to
        }

        fn patch(&self, data: &[u8]) -> String {
            let file = self.folder.path().join("made.patch");
            std::fs::write(&file, data).unwrap();
            file.to_string_lossy().into_owned()
        }

        /// Everything a change can do to a file.
        fn change_everything(&self) {
            self.write("cart.py", b"one\nTWO\nthree\nfour");
            std::fs::rename(self.root.join("old name.txt"), self.root.join("\u{65b0}\u{540d}\u{5b57}.txt")).unwrap();
            std::fs::remove_file(self.root.join("gone.txt")).unwrap();
            self.write("windows.txt", b"first\r\nSECOND\r\nthird\r\nfourth\r\n");
            self.write("gbk.txt", b"\xb9\xba\xce\xef\xb3\xb5\n\xca\xd5\xd2\xf8\nend");
            self.write("logo.bin", &binary(90));
            self.write("fresh.txt", b"brand new\r\nno last line break");
        }
    }

    fn tree(root: &Path) -> String {
        sh(root, &["rev-parse", "HEAD^{tree}"])
    }

    #[test]
    fn a_commit_goes_into_a_clone_whole() {
        if !git::is_available() {
            return;
        }
        let shop = Fixture::new();
        let (by_mail, by_diff) = (shop.clone("by mail"), shop.clone("by diff"));
        shop.change_everything();
        let hash = shop.commit("Change it all: \u{6539}\u{4e00}\u{904d}");
        let made = of_commits(&[hash], &shop.root).unwrap();
        assert_eq!((made.count, made.left_out), (1, 0));
        let text = String::from_utf8_lossy(&made.data).into_owned();
        assert!(text.contains("rename from old name.txt") && text.contains("GIT binary patch"), "{text}");
        assert!(text.contains("+SECOND\r\n"), "line endings are the file's own");
        assert!(made.data.windows(4).any(|w| w == b"\xca\xd5\xd2\xf8"), "so are its bytes");
        let patch = shop.patch(&made.data);
        // Git takes the CR off the lines of a mail unless told not to.
        sh(&by_mail, &["am", "-q", "--keep-cr", &patch]);
        assert_eq!(tree(&by_mail), tree(&shop.root));
        assert_eq!(sh(&by_mail, &["log", "-1", "--format=%an <%ae> %s"]), sh(&shop.root, &["log", "-1", "--format=%an <%ae> %s"]));
        sh(&by_diff, &["apply", "--index", &patch]);
        assert_eq!(sh(&by_diff, &["write-tree"]), tree(&shop.root));
    }

    #[test]
    fn several_commits_go_in_oldest_first_without_merges_and_empty_ones() {
        if !git::is_available() {
            return;
        }
        let shop = Fixture::new();
        let (by_mail, by_diff) = (shop.clone("by mail"), shop.clone("by diff"));
        shop.write("cart.py", b"one\ntwo\nthree\nfour\n");
        let first = shop.commit("First");
        sh(&shop.root, &["switch", "-q", "-c", "side", "HEAD~1"]);
        shop.write("side.txt", b"side\n");
        let side = shop.commit("Beside it");
        sh(&shop.root, &["switch", "-q", "main"]);
        sh(&shop.root, &["merge", "-q", "--no-edit", "side"]);
        let merge = shop.hash("HEAD");
        let empty = shop.commit("Nothing at all");
        shop.write("cart.py", b"one\ntwo\nthree\nfour\nfive\n");
        let last = shop.commit("Last");
        let made = of_commits(&[last.clone(), empty.clone(), merge.clone(), side, first], &shop.root).unwrap();
        assert_eq!((made.count, made.left_out), (3, 2));
        let text = String::from_utf8_lossy(&made.data).into_owned();
        let subjects: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("Subject: ")).collect();
        assert_eq!(subjects, ["[PATCH 1/3] First", "[PATCH 2/3] Beside it", "[PATCH 3/3] Last"]);
        let patch = shop.patch(&made.data);
        sh(&by_mail, &["am", "-q", &patch]);
        assert_eq!(tree(&by_mail), tree(&shop.root));
        assert_eq!(sh(&by_mail, &["log", "--format=%s"]), "Last\nBeside it\nFirst\nStart the shop\n");
        sh(&by_diff, &["apply", "--index", &patch]);
        assert_eq!(sh(&by_diff, &["write-tree"]), tree(&shop.root));
        // One of them picked with others that have no patch, and those alone.
        let one = of_commits(&[last, merge.clone()], &shop.root).unwrap();
        assert_eq!((one.count, one.left_out), (1, 1));
        assert!(String::from_utf8_lossy(&one.data).contains("Subject: [PATCH] Last\n"));
        assert_eq!(of_commits(&[empty, merge], &shop.root).unwrap(), CommitPatch { left_out: 2, ..Default::default() });
    }

    #[test]
    fn the_first_commit_goes_into_an_empty_repository() {
        if !git::is_available() {
            return;
        }
        let shop = Fixture::new();
        let made = of_commits(&[shop.hash("HEAD")], &shop.root).unwrap();
        assert_eq!(made.count, 1);
        let to = shop.folder.path().join("empty");
        std::fs::create_dir(&to).unwrap();
        sh(&to, &["init", "-q"]);
        shop.configure(&to);
        sh(&to, &["am", "-q", "--keep-cr", &shop.patch(&made.data)]);
        assert_eq!(tree(&to), tree(&shop.root));
    }

    #[test]
    fn local_changes_go_into_a_clone_and_the_index_stays_as_it_is() {
        if !git::is_available() {
            return;
        }
        let shop = Fixture::new();
        let clone = shop.clone("clone");
        shop.change_everything();
        // Part of it staged, and one file further changed since: the patch has what is on disk.
        sh(&shop.root, &["add", "-A"]);
        sh(&shop.root, &["reset", "-q", "--", "fresh.txt"]);
        shop.write("cart.py", b"one\nTWO\nthree\nfour\nfive");
        let status = git::status(&shop.root, None).unwrap();
        assert!(status.changes.iter().any(|c| c.kind == ChangeKind::Untracked) && status.changes.iter().any(|c| c.kind == ChangeKind::Renamed));
        let index = shop.root.join(".git").join("index");
        let before = std::fs::read(&index).unwrap();
        let patch = shop.patch(&of_changes(&status.changes, &shop.root).unwrap());
        assert!(std::fs::read(&index).unwrap() == before, "the user's index was touched");
        sh(&clone, &["apply", "--index", &patch]);
        let applied = sh(&clone, &["write-tree"]);
        shop.commit("For its tree");
        assert_eq!(applied, tree(&shop.root));
    }

    #[test]
    fn local_changes_are_only_those_picked() {
        if !git::is_available() {
            return;
        }
        let shop = Fixture::new();
        let clone = shop.clone("clone");
        shop.change_everything();
        let changes = git::status(&shop.root, None).unwrap().changes;
        let picked: Vec<FileChange> = changes.into_iter().filter(|c| c.path == "fresh.txt" || c.path == "windows.txt").collect();
        assert_eq!(picked.len(), 2);
        sh(&clone, &["apply", &shop.patch(&of_changes(&picked, &shop.root).unwrap())]);
        assert_eq!(sh(&clone, &["status", "--porcelain"]), " M windows.txt\n?? fresh.txt\n");
        for name in ["fresh.txt", "windows.txt"] {
            assert_eq!(std::fs::read(clone.join(name)).unwrap(), std::fs::read(shop.root.join(name)).unwrap(), "{name}");
        }
        // A file with conflicts has nothing but its markers: it is left out.
        let clash = FileChange { kind: ChangeKind::Conflicted, ..picked[0].clone() };
        assert_eq!(of_changes(&[clash], &shop.root).unwrap(), b"");
    }

    #[test]
    fn before_the_first_commit_everything_is_new() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        sh(dir.path(), &["init", "-q"]);
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        let changes = git::status(dir.path(), None).unwrap().changes;
        let text = String::from_utf8(of_changes(&changes, dir.path()).unwrap()).unwrap();
        assert!(text.contains("new file mode 100644") && text.contains("+++ b/a.txt\n@@ -0,0 +1 @@\n+a\n"), "{text}");
    }

    /// A repository on another computer (#13), a local shell in the place of ssh: the same patches, to the byte.
    #[cfg(unix)]
    #[test]
    fn a_repository_there_gives_the_same_patches() {
        use crate::ssh::{Location, Target};
        if !git::is_available() {
            return;
        }
        crate::ssh::tests::stand_in();
        let shop = Fixture::new();
        let first = shop.hash("HEAD");
        shop.change_everything();
        let second = shop.commit("Change it all");
        shop.write("cart.py", b"again\r\n");
        shop.write("later.bin", &binary(7));
        let here = shop.root.canonicalize().unwrap();
        let there = Location { target: Target::parse("test@stand-in-patches").unwrap(), path: here.to_string_lossy().into_owned() }.to_path();
        let one = [second.clone()];
        assert_eq!(of_commits(&one, &there).unwrap(), of_commits(&one, &here).unwrap());
        let both = of_commits(&[second, first], &there).unwrap();
        assert_eq!(both.count, 2);
        let changes = git::status(&there, None).unwrap().changes;
        assert_eq!(changes.len(), 2);
        let data = of_changes(&changes, &there).unwrap();
        assert!(!data.is_empty() && data == of_changes(&changes, &here).unwrap());
    }

    #[test]
    fn a_patch_is_named_after_the_commit() {
        assert_eq!(file_name("Tidy the shop"), "Tidy-the-shop.patch");
        assert_eq!(file_name("fix(cart): add / remove  \"items\"?"), "fix(cart)-add-remove-items.patch");
        assert_eq!(file_name("\u{4fee}\u{590d}\u{8d2d}\u{7269}\u{8f66} \u{5408}\u{8ba1}"), "\u{4fee}\u{590d}\u{8d2d}\u{7269}\u{8f66}-\u{5408}\u{8ba1}.patch");
        assert_eq!(file_name("..."), "changes.patch");
        assert_eq!(file_name(&"long ".repeat(40)).chars().count(), 59 + ".patch".len());
    }
}
