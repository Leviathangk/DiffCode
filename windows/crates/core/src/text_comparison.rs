//! Two texts typed, pasted or read in, compared with each other (#135), or two files (#174). Nothing of them is written
//! anywhere but the scratch files git compares, as for any other comparison: a file read in stays as it is.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::diff::{self, DiffDocument, Hunk, Side, SideFile, TextBuffer};
use crate::lang::l;
use crate::lf;
use crate::syntax::{self, LanguageSpec};
use crate::{text_codec, text_editing};

/// Two empty texts, each with the one line the caret stands on.
pub fn document() -> DiffDocument {
    let blank = || TextBuffer::new(vec![String::new()]);
    DiffDocument::new(blank(), blank(), Vec::new(), &syntax::PLAIN)
}

/// What a side is called until a file is read into it.
pub fn default_title(side: Side) -> String {
    match side {
        Side::Left => l("Original", "原文"),
        Side::Right => l("Changed", "修改后"),
    }
}

/// What the two files are called over the sides: each by its name, or, where both have the same (the settings of two
/// projects, #174), from the first folder that tells them apart.
pub fn titles(files: [Option<&Path>; 2]) -> [Option<String>; 2] {
    let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let [Some(left), Some(right)] = files else { return files.map(|file| file.map(name)) };
    if left == right || left.file_name() != right.file_name() {
        return [Some(name(left)), Some(name(right))];
    }
    let parts = |path: &Path| path.components().map(|c| c.as_os_str().to_owned()).collect::<Vec<_>>();
    let (left, right) = (parts(left), parts(right));
    let same = left.iter().zip(&right).take_while(|(a, b)| a == b).count();
    // One is right in the folder both are in: that folder is named too.
    let from = if same + 1 >= left.len().min(right.len()) { same.saturating_sub(1) } else { same };
    [left, right].map(|parts| Some(parts[from..].iter().collect::<PathBuf>().to_string_lossy().into_owned()))
}

/// The differences between two texts, and what to say when there are none; `None` when git could not compare them.
/// Lines are compared as they show: a line break at the end of one text alone is the empty line it makes there. With
/// one of them empty there is nothing to compare yet, unless both are files: an empty file is one.
pub fn compare(left: &[String], right: &[String], ignore_whitespace: bool, both_files: bool) -> Option<(Vec<Hunk>, Option<String>)> {
    let blank = |lines: &[String]| lines.iter().all(|l| l.is_empty()) && lines.len() <= 1;
    if !both_files && (blank(left) || blank(right)) {
        return Some((Vec::new(), None));
    }
    let (old, new) = (bytes(left), bytes(right));
    let mut hunks = diff::compute_hunks(Some(&old), Some(&new), ignore_whitespace, Path::new(""))?;
    diff::add_inline_highlights(&mut hunks, left, right, ignore_whitespace);
    let note = diff::note(&hunks, Some(&old), Some(&new), ignore_whitespace);
    Some((hunks, note))
}

/// The lines, every one of them ended: git would take a last line that is not for one that differs.
fn bytes(lines: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(lines.iter().map(|l| l.len() + 1).sum());
    for line in lines {
        out.extend_from_slice(line.as_bytes());
        out.push(b'\n');
    }
    out
}

/// A text file read to be put on a side.
#[derive(Clone, Debug)]
pub struct FileText {
    pub path: PathBuf,
    pub text: String,
    pub language: &'static LanguageSpec,
    /// How the file was on disk just before it was read.
    pub state: Option<FileState>,
    /// How its lines end, which the text does not show.
    pub file: SideFile,
    /// Of its bytes: two files whose text is the same can still differ in them.
    pub bytes: u64,
}

/// Enough of a file's state on disk to tell whether it was written since.
pub type FileState = (u64, SystemTime);

pub fn state(path: &Path) -> Option<FileState> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
}

/// Reads a file dropped on a side; or why it can't be compared here.
pub fn read(path: &Path) -> Result<FileText, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if path.is_dir() {
        return Err(l("Drop a text file here, not a folder", "这里请拖入文本文件，不能是文件夹"));
    }
    let unreadable = |_| lf!("“{name}” could not be read", "“{name}”无法读取");
    let size = std::fs::metadata(path).map_err(unreadable)?.len();
    let state = state(path);
    if size > text_editing::MAX_EDITABLE_BYTES as u64 {
        return Err(lf!("“{name}” is larger than 4 MB, too large to compare here", "“{name}”超过 4 MB，太大了，无法在这里比较"));
    }
    let data = std::fs::read(path).map_err(unreadable)?;
    if text_codec::looks_binary(&data) {
        return Err(lf!("“{name}” is not a text file", "“{name}”不是文本文件"));
    }
    let text = text_codec::decode(&data).replace("\r\n", "\n");
    let mut hasher = std::hash::DefaultHasher::new();
    data.hash(&mut hasher);
    Ok(FileText { path: path.to_path_buf(), language: syntax::detect(&name), text, state, file: SideFile::of(Some(&data)), bytes: hasher.finish() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text_editing::lines_of(text).into_iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn two_texts_are_compared_line_by_line_with_the_words_that_differ() {
        let (hunks, note) = compare(&lines("one\ntwo cats\nthree"), &lines("one\ntwo dogs\nthree\nfour"), false, false).unwrap();
        assert_eq!(note, None);
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].left_start, hunks[0].left_count, hunks[0].right_start, hunks[0].right_count), (1, 1, 1, 1));
        assert_eq!((&hunks[0].left_inline, &hunks[0].right_inline), (&vec![vec![4..8]], &vec![vec![4..8]]), "the word, not the line");
        assert_eq!((hunks[1].left_count, hunks[1].right_start, hunks[1].right_count), (0, 3, 1), "the last line is only added");
    }

    #[test]
    fn a_line_break_at_the_end_is_the_empty_line_it_shows_as() {
        let (hunks, _) = compare(&lines("a\nb"), &lines("a\nb\n"), false, false).unwrap();
        assert_eq!(hunks, vec![Hunk::lines(2, 0, 2, 1)], "`b` itself is the same");
    }

    #[test]
    fn with_a_side_empty_there_is_nothing_to_compare() {
        for (a, b) in [("", ""), ("", "x\ny"), ("x\ny", "")] {
            assert_eq!(compare(&lines(a), &lines(b), false, false), Some((Vec::new(), None)), "{a:?} {b:?}");
        }
        assert!(document().has_blank_side());
        // An empty file is compared: what the other one has is all new.
        let (hunks, _) = compare(&lines(""), &lines("x\ny\n"), false, true).unwrap();
        assert_eq!(hunks, vec![Hunk::lines(0, 0, 0, 2)]);
        assert!(compare(&lines(""), &lines(""), false, true).unwrap().1.is_some(), "both empty: the same");
    }

    #[test]
    fn files_of_the_same_name_are_told_apart_by_their_folders() {
        let at = |parts: &[&str]| parts.iter().collect::<PathBuf>();
        let shown = |a: &[&str], b: &[&str]| {
            let (a, b) = (at(a), at(b));
            titles([Some(&a), Some(&b)]).map(Option::unwrap)
        };
        let path = |parts: &[&str]| at(parts).to_string_lossy().into_owned();
        assert_eq!(shown(&["work", "a.yml"], &["other", "b.yml"]), ["a.yml", "b.yml"]);
        assert_eq!(
            shown(&["work", "harbor", "config", "app.yml"], &["work", "lantern", "config", "app.yml"]),
            [path(&["harbor", "config", "app.yml"]), path(&["lantern", "config", "app.yml"])]
        );
        // One in a folder beside the other: the folder both are in is named as well.
        assert_eq!(shown(&["work", "app.yml"], &["work", "test", "app.yml"]), [path(&["work", "app.yml"]), path(&["work", "test", "app.yml"])]);
        assert_eq!(shown(&["app.yml"], &["test", "app.yml"]), ["app.yml".to_string(), path(&["test", "app.yml"])]);
        assert_eq!(shown(&["work", "app.yml"], &["work", "app.yml"]), ["app.yml", "app.yml"], "the same file");
        assert_eq!(titles([None, Some(&at(&["work", "app.yml"]))]), [None, Some("app.yml".into())]);
    }

    #[test]
    fn whitespace_counts_unless_it_is_ignored() {
        let (a, b) = (lines("let x = 1;"), lines("let  x = 1;"));
        assert_eq!(compare(&a, &b, false, false).unwrap().0.len(), 1);
        let (hunks, note) = compare(&a, &b, true, false).unwrap();
        assert!(hunks.is_empty() && note.is_some(), "{note:?}");
        assert!(compare(&a, &a, false, false).unwrap().1.is_some(), "the same text is said to be");
    }

    #[test]
    fn a_file_is_read_as_text_or_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Cart.kt");
        std::fs::write(&file, "\u{feff}fun a() {\r\n}\r\n").unwrap();
        let read_in = read(&file).unwrap();
        assert_eq!((read_in.path.as_path(), read_in.text.as_str()), (file.as_path(), "fun a() {\n}\n"));
        assert!(std::ptr::eq(read_in.language, syntax::detect("x.kt")));
        assert_eq!(read_in.file.line_break, Some(text_codec::LineBreak::Crlf));
        assert_eq!(read_in.state, state(&file));
        std::fs::write(&file, "\u{feff}fun a() {\n}\n").unwrap();
        let again = read(&file).unwrap();
        assert!(again.text == read_in.text && again.bytes != read_in.bytes && again.state != read_in.state);
        std::fs::write(dir.path().join("a.bin"), [0u8, 1, 2, 0, 255]).unwrap();
        assert!(read(&dir.path().join("a.bin")).unwrap_err().contains("a.bin"));
        std::fs::write(dir.path().join("big.txt"), vec![b'x'; text_editing::MAX_EDITABLE_BYTES + 1]).unwrap();
        assert!(read(&dir.path().join("big.txt")).is_err());
        assert!(read(dir.path()).is_err() && read(&dir.path().join("none.txt")).is_err());
    }
}
