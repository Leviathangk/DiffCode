//! Two texts typed, pasted or read in, compared with each other (#135), or two files (#174). Nothing of them is written
//! anywhere but the scratch files git compares, as for any other comparison: a file read in stays as it is.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::diff::{self, DiffDocument, Hunk, Side, SideFile, TextBuffer};
use crate::lang::l;
use crate::lf;
use crate::syntax::{self, LanguageSpec};
use crate::ssh::{self, Target, Typed};
use crate::{compared_files, text_codec, text_editing};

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
    // On two computers (#197), the one it is on tells a file there from the other: the paths are often the same.
    let computers = files.map(|file| file.and_then(ssh::location).map(|at| at.target));
    if computers[0] != computers[1] {
        return [0, 1].map(|i| files[i].map(|file| if computers[i].is_some() { compared_files::label(file) } else { name(file) }));
    }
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    Here(u64, SystemTime),
    /// On another computer: what `cksum` says of it.
    There(String),
}

fn state(path: &Path) -> Option<FileState> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileState::Here(meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
}

/// Why a file can't be compared here, as the window says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: String,
    /// The computer it is on could not be reached.
    pub unreachable: Option<Target>,
}

impl From<String> for Refusal {
    fn from(reason: String) -> Self {
        Refusal { reason, unreachable: None }
    }
}

/// Reads a file, on this computer or on another (#197); or why it can't be compared here.
pub fn read(path: &Path) -> Result<FileText, Refusal> {
    match ssh::location(path) {
        Some(at) => read_there(path, &Typed::at(&at), "").and_then(|text| text.ok_or_else(|| could_not_be_read().into())),
        None => read_here(path).map_err(Refusal::from),
    }
}

/// The file as it is now, if it was written since `state`; `None` when it was not, or cannot be read any more.
pub fn read_if_written(path: &Path, since: Option<&FileState>) -> Option<FileText> {
    if let Some(at) = ssh::location(path) {
        let Some(FileState::There(sum)) = since else { return None };
        return read_there(path, &Typed::at(&at), sum).ok()?;
    }
    state(path).filter(|now| Some(now) != since)?;
    read_here(path).ok()
}

fn could_not_be_read() -> String {
    l("The file could not be read.", "无法读取这个文件。")
}

/// One command there: what `cksum` says of the file, then the file. `None` when that is `sum` still.
fn read_there(path: &Path, typed: &Typed, sum: &str) -> Result<Option<FileText>, Refusal> {
    let (file, sum, most) = (typed.shell_word(), ssh::quote(sum), text_editing::MAX_EDITABLE_BYTES);
    // What cannot be seen is told from what is not there: the nearest folder in sight lets nobody in.
    let script = format!(
        r#"f={file}
if [ ! -e "$f" ]; then
  d=$f; while d=$(dirname -- "$d"); [ ! -d "$d" ] && [ "$d" != / ] && [ "$d" != . ]; do :; done
  [ -x "$d" ] || exit 5
  exit 3
fi
[ -d "$f" ] && exit 4
[ -f "$f" ] || exit 7
[ -r "$f" ] || exit 5
[ "$(wc -c <"$f" | tr -d ' ')" -le {most} ] || exit 6
c=$(cksum <"$f") || exit 5
[ "$c" = {sum} ] && exit 9
printf '%s\n' "$c"
cat -- "$f""#
    );
    let reply = ssh::run(&typed.target, &script, None).map_err(|e| Refusal { reason: e.message(), unreachable: Some(e.target) })?;
    let (name, computer) = (file_name(path), typed.target.label());
    let refused = |reason: String| Err(Refusal::from(reason));
    match reply.status {
        0 => {}
        9 => return Ok(None),
        3 => return refused(lf!("There is no such file on {computer}.", "{computer} 上没有这个文件。")),
        4 => return refused(l("It is a folder. Folders can only be compared on this computer.", "这是文件夹。只有本机上的文件夹能比较。")),
        5 => return refused(lf!("No permission to read it on {computer}.", "在 {computer} 上没有权限读取这个文件。")),
        6 => return refused(too_large(&name)),
        7 => return refused(no_text(&name)),
        _ => return refused(Some(reply.error_text().trim().to_string()).filter(|said| !said.is_empty()).unwrap_or_else(could_not_be_read)),
    }
    let Some(end) = reply.output.iter().position(|b| *b == b'\n') else { return refused(could_not_be_read()) };
    let said = String::from_utf8_lossy(&reply.output[..end]).into_owned();
    file_text(path, &reply.output[end + 1..], Some(FileState::There(said))).map(Some).map_err(Refusal::from)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn too_large(name: &str) -> String {
    lf!("“{name}” is larger than 4 MB, too large to compare here", "“{name}”超过 4 MB，太大了，无法在这里比较")
}

fn no_text(name: &str) -> String {
    lf!("“{name}” is not a text file", "“{name}”不是文本文件")
}

fn read_here(path: &Path) -> Result<FileText, String> {
    let name = file_name(path);
    if path.is_dir() {
        return Err(l("Drop a text file here, not a folder", "这里请拖入文本文件，不能是文件夹"));
    }
    let unreadable = |_| lf!("“{name}” could not be read", "“{name}”无法读取");
    let size = std::fs::metadata(path).map_err(unreadable)?.len();
    let state = state(path);
    if size > text_editing::MAX_EDITABLE_BYTES as u64 {
        return Err(too_large(&name));
    }
    let data = std::fs::read(path).map_err(unreadable)?;
    file_text(path, &data, state)
}

fn file_text(path: &Path, data: &[u8], state: Option<FileState>) -> Result<FileText, String> {
    let name = file_name(path);
    if text_codec::looks_binary(data) {
        return Err(no_text(&name));
    }
    let text = text_codec::decode(data).replace("\r\n", "\n");
    let mut hasher = std::hash::DefaultHasher::new();
    data.hash(&mut hasher);
    Ok(FileText { path: path.to_path_buf(), language: syntax::detect(&name), text, state, file: SideFile::of(Some(data)), bytes: hasher.finish() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::ssh::Location;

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
        assert!(read(&dir.path().join("a.bin")).unwrap_err().reason.contains("a.bin"));
        std::fs::write(dir.path().join("big.txt"), vec![b'x'; text_editing::MAX_EDITABLE_BYTES + 1]).unwrap();
        assert!(read(&dir.path().join("big.txt")).is_err());
        assert!(read(dir.path()).is_err() && read(&dir.path().join("none.txt")).is_err());
    }

    #[test]
    fn files_on_two_computers_are_told_apart_by_the_computer() {
        let named = |left: &str, right: &str| titles([left, right].map(|t| Some(Path::new(t)))).map(Option::unwrap);
        assert_eq!(named("ssh://web1/etc/hosts", "ssh://me@web2/etc/hosts"), ["web1:/etc/hosts", "me@web2:/etc/hosts"]);
        assert_eq!(named("work/hosts", "ssh://web1/~/hosts"), ["hosts", "web1:~/hosts"]);
        assert_eq!(titles([None, Some(Path::new("ssh://web1/etc/hosts"))]), [None, Some("web1:/etc/hosts".into())]);
        // On one computer as on this one.
        let [left, right] = named("ssh://web1/srv/a/app.yml", "ssh://web1/srv/b/app.yml");
        assert_eq!([left.replace('\\', "/"), right.replace('\\', "/")], ["a/app.yml", "b/app.yml"]);
    }

    #[cfg(unix)]
    #[test]
    fn why_a_servers_file_cannot_be_read_is_said() {
        use std::os::unix::fs::PermissionsExt;
        crate::ssh::tests::stand_in();
        let dir = tempfile::tempdir().unwrap();
        let there = |path: &Path| Location { target: Target::parse("me@stand-in-reasons").unwrap(), path: path.to_string_lossy().into_owned() }.to_path();
        let at = |name: &str| dir.path().join(name);
        std::fs::create_dir_all(at("shut/deep")).unwrap();
        std::fs::write(at("shut/deep/app.yml"), "a\n").unwrap();
        std::fs::write(at("big.txt"), vec![b'a'; text_editing::MAX_EDITABLE_BYTES + 1]).unwrap();
        std::fs::write(at("app.bin"), [0, 1, 2, 0]).unwrap();
        std::fs::write(at("empty.txt"), "").unwrap();
        let shut = |mode: u32| std::fs::set_permissions(at("shut"), std::fs::Permissions::from_mode(mode)).unwrap();
        shut(0o000);
        // By root, everything can be read.
        let is_root = std::fs::read(at("shut/deep/app.yml")).is_ok();
        let said: Vec<_> = [at("gone.txt"), dir.path().to_path_buf(), at("big.txt"), at("app.bin"), "/dev/null".into(), at("shut/deep/app.yml")]
            .iter()
            .map(|p| read(&there(p)))
            .collect();
        shut(0o755);
        let reasons: std::collections::HashSet<_> = said.iter().filter_map(|r| r.as_ref().err()).map(|r| r.reason.clone()).collect();
        assert_eq!(reasons.len(), if is_root { 5 } else { 6 }, "each its own words: {said:?}");
        assert!(is_root || said[5].as_ref().unwrap_err().reason.contains("permission"), "not that there is no such file");
        let empty = read(&there(&at("empty.txt"))).unwrap();
        assert_eq!((empty.text.as_str(), read_if_written(&empty.path, empty.state.as_ref()).is_none()), ("", true));
        std::fs::write(at("empty.txt"), "now\n").unwrap();
        assert_eq!(read_if_written(&empty.path, empty.state.as_ref()).unwrap().text, "now\n");
    }
}
