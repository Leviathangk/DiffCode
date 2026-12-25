//! The two sides of Compare Files as typed, or named after `DiffCode` in a terminal (#198): each a file on this computer,
//! or one on another (#197), written as scp takes it: `me@server:/etc/nginx/nginx.conf`, `server:~/app.conf`,
//! `ssh://me@server:2222/etc/hosts`.

use std::path::{Path, PathBuf};

use crate::lang::l;
use crate::ssh::{self, Location, Typed};
use crate::util::home_dir;

/// The file `text` names; `None` when it is neither a whole path nor an address. A computer alone (`server:`) is one with
/// no path yet, which `complete` takes from the other side.
pub fn parse(text: &str) -> Option<PathBuf> {
    let mut text = text.trim();
    // As Explorer's "Copy as path" and some terminals write it.
    for quote in ['"', '\''] {
        text = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)).unwrap_or(text);
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\").filter(|_| cfg!(windows))) {
        return Some(home_dir().join(rest));
    }
    if Path::new(text).is_absolute() {
        return Some(PathBuf::from(text));
    }
    // `C:notes.txt` is a file of a drive here, not one of a computer named C.
    let drive = cfg!(windows) && text.as_bytes().get(1) == Some(&b':');
    if drive || (text.contains("://") && !text.to_ascii_lowercase().starts_with("ssh://")) {
        return None;
    }
    Typed::parse(text).map(|typed| typed.to_path())
}

/// Both sides. A computer alone stands for the file of the other side's path there: `web1:/etc/hosts` and `web2:`.
pub fn complete([left, right]: [PathBuf; 2]) -> Option<[PathBuf; 2]> {
    let named = |path: &Path| ssh::location(path).is_none_or(|at| !matches!(Typed::at(&at), Typed { from_home: true, path, .. } if path.is_empty()));
    let same_path = |file: &Path, computer: &Path| Some(Location { target: ssh::location(computer)?.target, ..ssh::location(file)? }.to_path());
    match (named(&left), named(&right)) {
        (true, true) => Some([left, right]),
        (false, true) => Some([same_path(&right, &left)?, right]),
        (true, false) => Some([left.clone(), same_path(&left, &right)?]),
        (false, false) => None,
    }
}

pub fn pair(left: &str, right: &str) -> Option<[PathBuf; 2]> {
    complete([parse(left)?, parse(right)?])
}

/// Why a side cannot be compared, as far as this computer knows without asking another.
pub fn problem(text: &str) -> Option<String> {
    let Some(path) = parse(text) else {
        return Some(l("Type a whole path, or a server's file: me@server:/etc/hosts", "请填写完整路径，或服务器上的文件：me@server:/etc/hosts"));
    };
    if ssh::is_remote(&path) {
        return None;
    }
    if path.is_dir() {
        return Some(l("That is a folder: use Compare Folders…", "这是文件夹，请用「比较文件夹…」"));
    }
    (!path.exists()).then(|| l("There is no such file", "没有这个文件"))
}

/// The file as it is typed and read by a person.
pub fn label(path: &Path) -> String {
    let Some(at) = ssh::location(path) else { return path.display().to_string() };
    match Typed::at(&at) {
        typed if typed.from_home && at.target.port.is_none() => typed.label(),
        _ => at.display(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(path: Option<PathBuf>) -> Option<String> {
        path.map(|p| p.to_string_lossy().into_owned())
    }

    #[test]
    fn a_side_is_a_path_or_a_servers_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a b.yml").to_string_lossy().into_owned();
        assert_eq!(text(parse(&format!(" {file} "))).as_ref(), Some(&file));
        assert_eq!(text(parse(&format!("\"{file}\""))).as_ref(), Some(&file));
        assert_eq!(parse("~/app.yml"), Some(home_dir().join("app.yml")));
        let asked = |t: &str| text(parse(t));
        assert_eq!(asked("me@web1:/etc/nginx/nginx.conf").unwrap(), "ssh://me@web1/etc/nginx/nginx.conf");
        assert_eq!(asked("ssh://me@web1:2222/etc/hosts").unwrap(), "ssh://me@web1:2222/etc/hosts");
        assert_eq!(asked("me@pc:d:\\conf\\app.ini").unwrap(), "ssh://me@pc/D:/conf/app.ini");
        assert_eq!(asked("web1:~/app.yml"), asked("web1:app.yml"));
        for wrong in ["", "app.yml", "./app.yml", "https://example.com/a.yml", "ftp://web1/a", "me@web1"] {
            assert_eq!(asked(wrong), None, "{wrong}");
        }
        if cfg!(windows) {
            assert_eq!(asked("C:notes.txt"), None);
            assert_eq!(asked("C:\\conf\\app.ini").unwrap(), "C:\\conf\\app.ini");
        }
        // Shown as it is typed.
        for typed in ["me@web1:/etc/hosts", "web1:~/conf/app.yml", "me@pc:D:/conf/app.ini", "ssh://me@web1:2222/etc/hosts", "ssh://web1:2222/~/app.yml"] {
            let path = parse(typed).unwrap();
            assert_eq!(label(&path), typed);
            assert_eq!(parse(&label(&path)), Some(path));
        }
        assert_eq!(label(Path::new(&file)), file);
    }

    #[test]
    fn a_servers_name_alone_takes_the_others_path() {
        let labels = |left: &str, right: &str| pair(left, right).map(|p| p.map(|p| label(&p)));
        assert_eq!(labels("web1:/etc/hosts", "me@web2:").unwrap(), ["web1:/etc/hosts", "me@web2:/etc/hosts"]);
        assert_eq!(labels("web2:", "web1:~/app.yml").unwrap(), ["web2:~/app.yml", "web1:~/app.yml"]);
        assert_eq!(labels("web1:", "web2:"), None);
        // The paths of two kinds of computer are seldom the same.
        assert_eq!(labels(&std::env::temp_dir().join("hosts").to_string_lossy(), "web2:"), None);
    }

    #[test]
    fn what_is_wrong_with_a_side_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.yml");
        std::fs::write(&file, "a: 1\n").unwrap();
        assert_eq!(problem(&file.to_string_lossy()), None);
        assert_eq!(problem("web1:/etc/hosts"), None, "only the server knows");
        for wrong in ["app.yml".to_string(), dir.path().to_string_lossy().into_owned(), format!("{}.gone", file.display())] {
            assert!(problem(&wrong).is_some(), "{wrong}");
        }
    }
}
