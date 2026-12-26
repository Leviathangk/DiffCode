//! One change of a comparison written out as `git diff -U0` writes it (#115): what "Copy This Change" puts on the
//! clipboard, to paste into a chat with an AI or into a review. Only the change's own lines, no context around them.

use crate::diff::{Content, DiffDocument, DiffRequest, Hunk};

/// A side of the comparison.
pub struct Side<'a> {
    /// The file's path in the repository; None where there is no file (a new file's left side, a deleted one's
    /// right), which git calls `/dev/null`.
    pub path: Option<&'a str>,
    pub lines: &'a [String],
    /// The last line ends with a line break; without one git says so after it.
    pub final_newline: bool,
    /// The lines' numbers in the file, where only some of them are here (#206).
    pub numbers: Option<&'a [usize]>,
}

impl Side<'_> {
    /// How many lines of the file are above line `start`, which has `count` of a change's lines from there on.
    fn above(&self, start: usize, count: usize) -> usize {
        let Some(numbers) = self.numbers else { return start };
        let number = |line: Option<usize>| line.and_then(|line| numbers.get(line)).copied().filter(|number| *number > 0);
        if count > 0 {
            return number(Some(start)).map_or(start, |number| number - 1);
        }
        // Nothing of the change on this side: it comes after the line above, or before the one below.
        number(start.checked_sub(1)).or_else(|| number(Some(start)).map(|number| number - 1)).unwrap_or(0)
    }
}

/// `hunk` of `old` against `new`; None when it does not fit their lines.
pub fn patch(hunk: &Hunk, old: &Side, new: &Side) -> Option<String> {
    if hunk.left_count + hunk.right_count == 0
        || hunk.left_start + hunk.left_count > old.lines.len()
        || hunk.right_start + hunk.right_count > new.lines.len()
    {
        return None;
    }
    let mut out = format!("--- {}\n+++ {}\n", label("a/", old.path), label("b/", new.path));
    let place = |side: &Side, start, count| range(side.above(start, count), count);
    out.push_str(&format!("@@ -{} +{} @@", place(old, hunk.left_start, hunk.left_count), place(new, hunk.right_start, hunk.right_count)));
    // What the change is in may be among the lines that are not here.
    if let Some(function) = function_line(hunk.left_start, old.lines).filter(|_| old.numbers.is_none()) {
        out.push(' ');
        out.push_str(&function);
    }
    out.push('\n');
    for (side, start, count, sign) in [(old, hunk.left_start, hunk.left_count, '-'), (new, hunk.right_start, hunk.right_count, '+')] {
        if count == 0 {
            continue;
        }
        for line in &side.lines[start..start + count] {
            out.push(sign);
            out.push_str(line);
            out.push('\n');
        }
        if start + count == side.lines.len() && !side.final_newline {
            out.push_str("\\ No newline at end of file\n");
        }
    }
    Some(out)
}

/// `12,3` for three lines from line 12; one line is just `12`, and no lines are `11,0`: placed after line 11.
fn range(start: usize, count: usize) -> String {
    match count {
        0 => format!("{start},0"),
        1 => (start + 1).to_string(),
        _ => format!("{},{count}", start + 1),
    }
}

/// `a/path` as git writes it after `---`: in double quotes, C-style, when the path holds a control character, a
/// quote or a backslash; other characters as they are (git's `core.quotePath=false`, so names in Chinese stay
/// readable). A space has git end the line with a tab, which tells `patch` where the name ends.
pub fn label(prefix: &str, path: Option<&str>) -> String {
    let Some(path) = path else { return "/dev/null".to_string() };
    let name = format!("{prefix}{path}");
    let mut label = if name.chars().any(|c| c < ' ' || c == '\u{7f}' || c == '"' || c == '\\') {
        let mut quoted = String::from("\"");
        for c in name.chars() {
            match c {
                '\u{7}' => quoted.push_str("\\a"),
                '\u{8}' => quoted.push_str("\\b"),
                '\t' => quoted.push_str("\\t"),
                '\n' => quoted.push_str("\\n"),
                '\u{b}' => quoted.push_str("\\v"),
                '\u{c}' => quoted.push_str("\\f"),
                '\r' => quoted.push_str("\\r"),
                '"' => quoted.push_str("\\\""),
                '\\' => quoted.push_str("\\\\"),
                c if c < ' ' || c == '\u{7f}' => quoted.push_str(&format!("\\{:03o}", c as u32)),
                c => quoted.push(c),
            }
        }
        quoted.push('"');
        quoted
    } else {
        name
    };
    if label.contains(' ') {
        label.push('\t');
    }
    label
}

/// What git writes after a change's `@@ … @@`: the nearest line above it in the old side that starts with a
/// letter, `_` or `$` (git's guess at the function it is in, without a diff driver of the file's own), cut to 80
/// bytes (a character the cut falls inside is left out) and with no trailing white space, as git's own `isspace`
/// sees it (a space, a tab, `\n` or `\r`; not `\v` or `\f`).
pub fn function_line(start: usize, lines: &[String]) -> Option<String> {
    let line = lines[..start.min(lines.len())]
        .iter()
        .rev()
        .find(|line| line.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$'))?;
    let mut end = line.len().min(80);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    Some(line[..end].trim_end_matches([' ', '\t', '\n', '\r']).to_string())
}

impl DiffDocument {
    /// Change `index` as "Copy This Change" puts it on the clipboard (#115): the comparison of `request`, with
    /// `right_final_newline` for a right side being edited (its last line break can change). None for anything but
    /// text.
    pub fn change_text(&self, index: usize, request: &DiffRequest, right_final_newline: Option<bool>) -> Option<String> {
        if !matches!(self.content, Content::Text) || self.is_plain_file {
            return None;
        }
        let hunk = self.hunks().get(index)?;
        let (mut lines, mut final_newline) = (self.right.lines(), right_final_newline.unwrap_or(self.right_file.final_newline));
        let mut right_count = hunk.right_count;
        // A line break typed at the end of a file that had none leaves an empty last line in the editor, which git
        // does not count: to git the file now ends with a line break.
        if !final_newline && lines.last().is_some_and(|l| l.is_empty()) {
            lines = &lines[..lines.len() - 1];
            final_newline = true;
            right_count = right_count.min(lines.len().saturating_sub(hunk.right_start));
        }
        let old = Side {
            path: self.left_file.exists.then(|| request.old_path.as_deref().unwrap_or(&request.path)),
            lines: self.left.lines(),
            final_newline: self.left_file.final_newline,
            numbers: self.left.numbers(),
        };
        let new = Side { path: self.right_file.exists.then_some(request.path.as_str()), lines, final_newline, numbers: self.right.numbers() };
        patch(&Hunk::lines(hunk.left_start, hunk.left_count, hunk.right_start, right_count), &old, &new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{load, Source};
    use crate::git::ChangeKind;
    use std::path::Path;
    use std::process::Command;

    fn side<'a>(path: Option<&'a str>, lines: &'a [String], final_newline: bool) -> Side<'a> {
        Side { path, lines, final_newline, numbers: None }
    }

    fn strings(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_change_is_written_as_git_writes_it() {
        let old = strings(&["package shop", "", "class Cart {", "    fun total() = 0", "    fun count() = 1", "}"]);
        let new = strings(&[
            "package shop",
            "",
            "class Cart {",
            "    fun total() = items.sumOf { it.price }",
            "    fun count() = 1",
            "    fun empty() = items.isEmpty()",
            "}",
        ]);
        let (o, n) = (side(Some("src/Cart.kt"), &old, true), side(Some("src/Cart.kt"), &new, true));
        // One line for one: no counts, and the class it is in after the `@@`.
        assert_eq!(
            patch(&Hunk::lines(3, 1, 3, 1), &o, &n).unwrap(),
            "--- a/src/Cart.kt\n+++ b/src/Cart.kt\n@@ -4 +4 @@ class Cart {\n-    fun total() = 0\n+    fun total() = items.sumOf { it.price }\n"
        );
        // Added after line 5: no lines on the left, placed after the line they follow.
        assert_eq!(
            patch(&Hunk::lines(5, 0, 5, 1), &o, &n).unwrap(),
            "--- a/src/Cart.kt\n+++ b/src/Cart.kt\n@@ -5,0 +6 @@ class Cart {\n+    fun empty() = items.isEmpty()\n"
        );
        // Nothing above starts a function: nothing after the `@@`.
        assert_eq!(
            patch(&Hunk::lines(0, 2, 0, 0), &o, &side(Some("x"), &[], true)).unwrap(),
            "--- a/src/Cart.kt\n+++ b/x\n@@ -1,2 +0,0 @@\n-package shop\n-\n"
        );
        // A change that does not fit the lines is none.
        assert_eq!(patch(&Hunk::lines(5, 3, 0, 1), &o, &n), None);
    }

    #[test]
    fn new_and_deleted_files_and_a_missing_last_line_break() {
        let (two, none) = (strings(&["fresh", "file"]), Vec::new());
        assert_eq!(
            patch(&Hunk::lines(0, 0, 0, 2), &side(None, &none, true), &side(Some("added.txt"), &two, false)).unwrap(),
            "--- /dev/null\n+++ b/added.txt\n@@ -0,0 +1,2 @@\n+fresh\n+file\n\\ No newline at end of file\n"
        );
        let gone = strings(&["alpha", "beta"]);
        assert_eq!(
            patch(&Hunk::lines(0, 2, 0, 0), &side(Some("gone.txt"), &gone, true), &side(None, &none, true)).unwrap(),
            "--- a/gone.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-alpha\n-beta\n"
        );
        // The old last line lost nothing but its missing line break: said after the `-` line, as git does.
        let three = strings(&["one", "two", "three"]);
        assert_eq!(
            patch(&Hunk::lines(2, 1, 2, 1), &side(Some("n.txt"), &three, false), &side(Some("n.txt"), &three, true)).unwrap(),
            "--- a/n.txt\n+++ b/n.txt\n@@ -3 +3 @@ two\n-three\n\\ No newline at end of file\n+three\n"
        );
        // Not the last line: nothing to say.
        let (a, b) = (strings(&["one", "two"]), strings(&["ONE", "two"]));
        assert_eq!(
            patch(&Hunk::lines(0, 1, 0, 1), &side(Some("n.txt"), &a, false), &side(Some("n.txt"), &b, false)).unwrap(),
            "--- a/n.txt\n+++ b/n.txt\n@@ -1 +1 @@\n-one\n+ONE\n"
        );
    }

    /// A line break typed at the end of a file that had none: the editor holds an empty last line, git does not.
    #[test]
    fn a_line_break_typed_at_the_end_is_copied_as_git_sees_it() {
        use crate::diff::{SideFile, TextBuffer};
        let request = |path: &str, kind| DiffRequest {
            root: std::path::PathBuf::from("/nowhere"),
            path: path.to_string(),
            old_path: None,
            kind: Some(kind),
            source: Source::Worktree { base: "HEAD".into() },
            ignore_whitespace: false,
            index_version: None,
        };
        // A new file: the app's own change covers every line of the editor's.
        let mut added = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(strings(&["a", "b", ""])), vec![Hunk::lines(0, 0, 0, 3)], &crate::syntax::PLAIN);
        added.right_file = SideFile { exists: true, ..SideFile::default() };
        assert_eq!(
            added.change_text(0, &request("new.txt", ChangeKind::Added), Some(false)).unwrap(),
            "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+a\n+b\n"
        );
        // A changed one: git's change, the old side still without its line break.
        let mut changed = DiffDocument::new(TextBuffer::new(strings(&["a", "b"])), TextBuffer::new(strings(&["x", "b", ""])), vec![Hunk::lines(0, 2, 0, 2)], &crate::syntax::PLAIN);
        changed.left_file = SideFile { exists: true, ..SideFile::default() };
        changed.right_file = SideFile { exists: true, ..SideFile::default() };
        assert_eq!(
            changed.change_text(0, &request("n.txt", ChangeKind::Modified), Some(false)).unwrap(),
            "--- a/n.txt\n+++ b/n.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n\\ No newline at end of file\n+x\n+b\n"
        );
    }

    #[test]
    fn paths_are_quoted_as_git_quotes_them() {
        assert_eq!(label("a/", Some("src/main.rs")), "a/src/main.rs");
        assert_eq!(label("b/", None), "/dev/null");
        // A space: git ends the line with a tab, so a patch tool knows where the name ends.
        assert_eq!(label("a/", Some("my file.txt")), "a/my file.txt\t");
        assert_eq!(label("a/", Some("we\"ird\\name.txt")), "\"a/we\\\"ird\\\\name.txt\"");
        assert_eq!(label("b/", Some("tab\tname\u{1}.txt")), "\"b/tab\\tname\\001.txt\"");
        assert_eq!(label("b/", Some("del\u{7f} x")), "\"b/del\\177 x\"\t");
        // Names in Chinese stay readable (git with core.quotePath=false).
        assert_eq!(label("a/", Some("文档/说明.md")), "a/文档/说明.md");
    }

    #[test]
    fn the_function_line_is_cut_at_80_bytes_and_trimmed() {
        let long = format!("function {}", "x".repeat(100));
        assert_eq!(function_line(1, std::slice::from_ref(&long)).unwrap(), &long[..80]);
        assert_eq!(function_line(2, &strings(&["fun main() {   ", "    body"])).unwrap(), "fun main() {");
        assert_eq!(function_line(2, &strings(&["_private", "$dollar"])).unwrap(), "$dollar");
        assert_eq!(function_line(2, &strings(&["    indented", "// comment"])), None);
        assert_eq!(function_line(0, &strings(&["fun main() {"])), None);
        // Git's own `isspace` leaves a vertical tab alone.
        assert_eq!(function_line(1, &strings(&["fun a() {\u{b}"])).unwrap(), "fun a() {\u{b}");
        // A character the 80th byte falls inside is left out rather than cut in two.
        let wide = format!("a{}", "中".repeat(30));
        assert_eq!(function_line(1, &[wide]).unwrap(), format!("a{}", "中".repeat(26)));
    }

    fn sh(root: &Path, args: &[&str]) -> String {
        let out = Command::new("git").args(args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn write(root: &Path, path: &str, text: &str) {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Git's patch for one file, as each of its changes would be copied: its `---`/`+++` lines, then one `@@` each.
    fn git_patches(output: &str) -> Vec<String> {
        let (mut header, mut hunks) = (String::new(), Vec::<String>::new());
        for line in output.split_inclusive('\n') {
            if line.starts_with("--- ") || line.starts_with("+++ ") {
                header.push_str(line);
            } else if line.starts_with("@@ ") {
                hunks.push(line.to_string());
            } else if let Some(last) = hunks.last_mut() {
                last.push_str(line);
            }
        }
        hunks.into_iter().map(|h| format!("{header}{h}")).collect()
    }

    /// Every change of every file, staged, committed and in the working tree, copied as git writes it.
    #[test]
    fn every_change_is_copied_as_git_diff_u0_writes_it() {
        let root = std::env::temp_dir().join(format!("diffcode-changetext-{}", crate::diff::unique_name()));
        std::fs::create_dir_all(&root).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Test Author"],
            &["config", "user.email", "test@example.com"],
            &["config", "commit.gpgsign", "false"],
            &["config", "core.autocrlf", "false"],
        ] {
            sh(&root, args);
        }
        let cart = "package shop\n\nclass Cart {\n    fun total() = 0\n    fun count() = 1\n}\n\nfun helper() {\n    println(\"a\")\n    println(\"b\")\n}\n";
        let long = "function_with_a_name_long_enough_to_be_cut_by_git_after_eighty_bytes_of_it_xxxxxxxxxx() {\n    one()\n}\n";
        write(&root, "src/Cart.kt", cart);
        write(&root, "nonl.txt", "one\ntwo\nthree");
        write(&root, "tail.txt", "a\nb");
        write(&root, "gone.txt", "alpha\nbeta\n");
        write(&root, "my file.txt", "x\n");
        write(&root, "文档/说明.md", "# 标题\n\n第一段\n");
        write(&root, "old-name.txt", "r1\nr2\nr3\nr4\n");
        write(&root, "long.js", long);
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-qm", "init"]);

        write(
            &root,
            "src/Cart.kt",
            "package shop\n\nclass Cart {\n    fun total() = items.sumOf { it.price }\n    fun count() = 1\n    fun empty() = items.isEmpty()\n}\n\nfun helper() {\n    println(\"b\")\n}\n",
        );
        write(&root, "nonl.txt", "one\ntwo\nthree\n");
        write(&root, "tail.txt", "a\nc");
        std::fs::remove_file(root.join("gone.txt")).unwrap();
        write(&root, "my file.txt", "x\ny\n");
        write(&root, "文档/说明.md", "# 标题\n\n第一段\n第二段\n");
        std::fs::rename(root.join("old-name.txt"), root.join("new-name.txt")).unwrap();
        write(&root, "new-name.txt", "r1\nR2\nr3\nr4\n");
        write(&root, "long.js", &long.replace("one()", "two()"));
        write(&root, "added.txt", "fresh\nfile");
        sh(&root, &["add", "-A"]);

        let files: [(&str, Option<&str>, ChangeKind); 9] = [
            ("src/Cart.kt", None, ChangeKind::Modified),
            ("nonl.txt", None, ChangeKind::Modified),
            ("tail.txt", None, ChangeKind::Modified),
            ("gone.txt", None, ChangeKind::Deleted),
            ("my file.txt", None, ChangeKind::Modified),
            ("文档/说明.md", None, ChangeKind::Modified),
            ("new-name.txt", Some("old-name.txt"), ChangeKind::Renamed),
            ("long.js", None, ChangeKind::Modified),
            ("added.txt", None, ChangeKind::Added),
        ];
        let check = |source: Source, diff: &[&str]| {
            for (path, old_path, kind) in &files {
                let request = DiffRequest {
                    root: root.clone(),
                    path: path.to_string(),
                    old_path: old_path.map(str::to_string),
                    kind: Some(*kind),
                    source: source.clone(),
                    ignore_whitespace: false,
                    index_version: None,
                };
                let doc = load(&request);
                let mut args = [&["-c", "core.quotePath=false"][..], diff, &["-U0", "--diff-algorithm=patience", "-M", "--"]].concat();
                args.extend(old_path.iter().chain([path]));
                let expected = git_patches(&sh(&root, &args));
                assert!(!expected.is_empty(), "{path}");
                assert_eq!(doc.hunks().len(), expected.len(), "{path}");
                for (index, patch) in expected.iter().enumerate() {
                    assert_eq!(doc.change_text(index, &request, None).as_deref(), Some(patch.as_str()), "{path} change {index}");
                }
            }
        };
        check(Source::Staged { base: "HEAD".into() }, &["diff", "--cached"]);
        check(Source::Worktree { base: "HEAD".into() }, &["diff", "HEAD"]);
        sh(&root, &["commit", "-qm", "changes"]);
        let hash = sh(&root, &["rev-parse", "HEAD"]).trim().to_string();
        let parent = sh(&root, &["rev-parse", "HEAD~1"]).trim().to_string();
        check(Source::Commit { hash: hash.clone(), parent: Some(parent.clone()) }, &["diff", &parent, &hash]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
