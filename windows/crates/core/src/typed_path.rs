//! What is typed or pasted into Find File… as a path (an idea of losca-lin's, PR #204): a whole one, one from the
//! project's folder, or a folder's name, with the line a compiler or a stack trace puts behind it.

use std::collections::HashSet;

use crate::fuzzy::{self, Ranked};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypedPath {
    /// Without the line, quotes, a "./" in front and a "/" at the end; with the home folder's path for "~". Its folders
    /// are parted by "/", on Windows too.
    pub text: String,
    pub line: Option<usize>,
    /// It starts at the computer's root, or a drive's, rather than at the project's folder.
    pub is_whole: bool,
    /// It ends with a slash: only a folder can be meant.
    pub wants_folder: bool,
}

/// Splits ":42" off, and ":42:7", whose second number is the column.
pub fn without_line(text: &str) -> (&str, Option<usize>) {
    fn split(text: &str) -> Option<(&str, usize)> {
        let (rest, number) = text.rsplit_once(':')?;
        number.parse().ok().filter(|n| *n > 0).map(|n| (rest, n))
    }
    match split(text) {
        None => (text, None),
        Some((rest, number)) => split(rest).map_or((rest, Some(number)), |(path, line)| (path, Some(line))),
    }
}

/// `C:/…`, or the start of a network path.
fn starts_at_drive(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() > 1 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')
}

impl TypedPath {
    pub fn new(raw: &str) -> TypedPath {
        TypedPath::with_home(raw, &crate::util::home_dir().to_string_lossy(), cfg!(windows))
    }

    fn with_home(raw: &str, home: &str, windows: bool) -> TypedPath {
        let mut text = raw.trim();
        for quote in ['"', '\'', '`'] {
            if text.len() > 1 && text.starts_with(quote) && text.ends_with(quote) {
                text = &text[1..text.len() - 1];
            }
        }
        let (text, line) = without_line(text);
        let slashed = |text: &str| if windows { text.replace('\\', "/") } else { text.to_string() };
        let mut text = slashed(text);
        if text == "~" || text.starts_with("~/") {
            text = slashed(home) + &text[1..];
        }
        while let Some(rest) = text.strip_prefix("./") {
            text = rest.to_string();
        }
        let is_whole = text.starts_with('/') || windows && starts_at_drive(&text);
        let mut wants_folder = false;
        while text.len() > 1 && text.ends_with('/') {
            wants_folder = true;
            text.pop();
        }
        TypedPath { text, line, is_whole, wants_folder }
    }
}

/// `path` without "." and "..", from the computer's root or a drive's.
pub fn plain(path: &str) -> String {
    let start = if path.starts_with("//") { "//" } else if path.starts_with('/') { "/" } else { "" };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if part != ".." {
            parts.push(part);
        } else if parts.len() > usize::from(start.is_empty()) {
            parts.pop();
        }
    }
    format!("{start}{}", parts.join("/"))
}

/// The path below `root` ("" for the root itself); None for one that is not in it. On Windows, whatever its case.
pub fn below(root: &str, path: &str) -> Option<String> {
    let root = root.trim_end_matches('/');
    let head = path.get(..root.len())?;
    let same = if cfg!(windows) { head.to_lowercase() == root.to_lowercase() } else { head == root };
    let rest = &path[root.len()..];
    if !same || !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    Some(rest.trim_start_matches('/').to_string())
}

// MARK: What is found

/// Something found in a project that Find File… lists.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// From the project's folder, "" for that itself.
    pub path: String,
    pub is_folder: bool,
    /// Left out by `.gitignore`.
    pub is_ignored: bool,
    /// The bytes of `path` that were typed.
    pub positions: Vec<usize>,
}

/// Every folder that holds one of the files, however deep.
pub fn folders(files: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut result = Vec::new();
    for file in files {
        let mut path = file.as_str();
        while let Some((folder, _)) = path.rsplit_once('/') {
            if !seen.insert(folder) {
                break;
            }
            result.push(folder.to_string());
            path = folder;
        }
    }
    result
}

/// Whether `path` is one of the ignored entries (`git::list_ignored`) or in an ignored folder.
pub fn is_ignored(path: &str, ignored: &[String]) -> bool {
    ignored.iter().any(|entry| match entry.strip_suffix('/') {
        Some(folder) => path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
        None => entry == path,
    })
}

/// What is searched for a typed path: a project's files, its folders, and what git ignores in it.
#[derive(Clone, Copy, Default)]
pub struct Listing<'a> {
    pub files: &'a [String],
    pub folders: &'a [String],
    pub ignored: &'a [String],
}

fn name_of(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

fn is_named(m: &Ranked) -> bool {
    m.positions.first().copied().unwrap_or(0) >= m.path.len() - name_of(&m.path).len()
}

/// Finds `typed` in a project, best first. Enter opens what it always did, the best file, unless a path was typed or a
/// folder's whole name. `on_disk`: what is at the typed path though git lists nothing there.
pub fn find(typed: &TypedPath, listing: Listing, on_disk: Option<Place>, limit: usize) -> Vec<Place> {
    let text = typed.text.as_str();
    if text.is_empty() {
        return vec![Place { is_folder: true, ..Default::default() }];
    }
    let wants_folder = typed.wants_folder;
    let lower = text.to_lowercase();
    let whole_name = format!("/{lower}");
    let ranked = fuzzy::rank(text, listing.files, limit, || false);
    let named = ranked.iter().take_while(|m| is_named(m)).count();
    // A file whose name begins with what was typed stays before a folder of that very name.
    let begins = ranked.first().is_some_and(|m| name_of(&m.path).to_lowercase().starts_with(&lower));
    let mut found: Vec<Place> = ranked.into_iter().map(|m| Place { path: m.path, positions: m.positions, ..Default::default() }).collect();

    // Folders and ignored files go by their names, or by a piece of their path when one is typed.
    let most = if wants_folder { 20 } else { 5 };
    let others = |paths: &[String], is_folder: bool, is_ignored: bool| -> (Vec<Place>, Vec<Place>) {
        let hits = fuzzy::rank(text, paths, 200, || false).into_iter();
        let hits = hits.filter(|m| if text.contains('/') { m.path.to_lowercase().contains(&lower) } else { is_named(m) });
        let (mut whole, mut part): (Vec<Place>, Vec<Place>) = hits
            .map(|m| Place { path: m.path, is_folder, is_ignored, positions: m.positions })
            .partition(|place| format!("/{}", place.path).to_lowercase().ends_with(&whole_name));
        whole.truncate(most);
        part.truncate(most);
        (whole, part)
    };
    let (ignored_folders, ignored_files): (Vec<String>, Vec<String>) = listing.ignored.iter().cloned().partition(|entry| entry.ends_with('/'));
    let ignored_folders: Vec<String> = ignored_folders.iter().map(|folder| folder.trim_end_matches('/').to_string()).collect();
    let (whole, part) = others(listing.folders, true, false);
    let (hidden_whole, hidden_part) = others(&ignored_folders, true, true);
    let (files_whole, files_part) = others(&ignored_files, false, true);
    found.extend(files_part);
    let at = if wants_folder { 0 } else { named.clamp(1, 8).min(found.len()) };
    found.splice(at..at, part.into_iter().chain(hidden_part));
    let at = usize::from(begins && !wants_folder);
    found.splice(at..at, files_whole.into_iter().chain(whole).chain(hidden_whole));

    // The very path that was typed is what is meant.
    let is_path = text.contains('/') || typed.is_whole || wants_folder;
    let is = |list: &[String]| list.iter().any(|path| path == text);
    let exactly = |is_folder, is_ignored| Some(Place { path: text.to_string(), is_folder, is_ignored, positions: (0..text.len()).collect() });
    let exact = if !wants_folder && is(listing.files) {
        exactly(false, false)
    } else if is_path && is(listing.folders) {
        exactly(true, false)
    } else if is_path && is(&ignored_folders) {
        exactly(true, true)
    } else if !wants_folder && is(&ignored_files) {
        exactly(false, true)
    } else {
        on_disk
    };
    if let Some(exact) = exact {
        found.insert(0, exact);
    }
    let mut seen = HashSet::new();
    found.retain(|place| seen.insert(place.path.clone()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(raw: &str) -> TypedPath {
        TypedPath::with_home(raw, "/home/me", false)
    }

    fn path(text: &str, line: Option<usize>, is_whole: bool, wants_folder: bool) -> TypedPath {
        TypedPath { text: text.into(), line, is_whole, wants_folder }
    }

    /// The same cases as in the Mac app's `TypedPathTests`.
    #[test]
    fn what_is_pasted_is_read_as_a_path() {
        assert_eq!(typed("mavm"), path("mavm", None, false, false));
        assert_eq!(typed(" src/a.rs:42 "), path("src/a.rs", Some(42), false, false));
        assert_eq!(typed("/work/shop/src/a.rs:42:7"), path("/work/shop/src/a.rs", Some(42), true, false));
        assert_eq!(typed("'./src/My File.txt'"), path("src/My File.txt", None, false, false));
        assert_eq!(typed("~/shop/src/"), path("/home/me/shop/src", None, true, true));
        assert_eq!(typed("~"), path("/home/me", None, true, false));
        assert_eq!(typed("/"), path("/", None, true, false));
        assert_eq!(typed("a:0"), path("a:0", None, false, false));
        assert_eq!(typed("back\\slash"), path("back\\slash", None, false, false));
    }

    #[test]
    fn a_path_of_windows_is_read_with_its_drive_and_its_backslashes() {
        let typed = |raw: &str| TypedPath::with_home(raw, "C:\\Users\\me", true);
        assert_eq!(typed("\"C:\\work\\shop\\src\\a.rs:42:7\""), path("C:/work/shop/src/a.rs", Some(42), true, false));
        assert_eq!(typed("src\\pay\\"), path("src/pay", None, false, true));
        assert_eq!(typed("~\\shop"), path("C:/Users/me/shop", None, true, false));
        assert_eq!(typed("\\\\server\\share\\shop"), path("//server/share/shop", None, true, false));
        assert_eq!(plain("C:/work/shop/../other/./a"), "C:/work/other/a");
        assert_eq!(plain("C:/../.."), "C:");
        assert_eq!(plain("//server/share/../a"), "//server/a");
    }

    #[test]
    fn a_whole_path_is_found_below_its_project() {
        assert_eq!(plain("/work/shop/./src/../docs//a.md"), "/work/shop/docs/a.md");
        assert_eq!(plain("/../.."), "/");
        assert_eq!(below("/work/shop", "/work/shop/src/a.rs").as_deref(), Some("src/a.rs"));
        assert_eq!(below("/work/shop", "/work/shop").as_deref(), Some(""));
        assert_eq!(below("/", "/work").as_deref(), Some("work"));
        assert_eq!(below("/work/shop", "/work/shop-two/a.rs"), None);
        assert_eq!(below("/work/shop", "/work"), None);
        assert_eq!(below("/work/shö", "/work/sh"), None);
        #[cfg(windows)]
        assert_eq!(below("C:/Work/Shop", "c:/work/shop/Src/a.rs").as_deref(), Some("Src/a.rs"));
    }

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// What is found, folders with a slash behind them and what git ignores in brackets.
    fn found(raw: &str, on_disk: Option<Place>) -> Vec<String> {
        let files = strings(&["README.md", "docs/guide.md", "src/pay/Card.kt", "src/pay/ui/Form.kt", "src/payment.kt", "src/Main.kt", "src/old/pay/Coin.kt"]);
        let ignored = strings(&[".env", "build/", "src/pay/out/", "src/local.properties"]);
        let all = folders(&files);
        let listing = Listing { files: &files, folders: &all, ignored: &ignored };
        let show = |p: Place| {
            let path = p.path + if p.is_folder { "/" } else { "" };
            if p.is_ignored { format!("[{path}]") } else { path }
        };
        find(&typed(raw), listing, on_disk, 80).into_iter().map(show).collect()
    }

    #[test]
    fn folders_are_every_one_that_holds_a_file() {
        assert_eq!(folders(&strings(&["a.txt", "x/y/z/a.txt", "x/y/z/b.txt", "x/c.txt", "w/d.txt"])), ["x/y/z", "x/y", "x", "w"]);
    }

    #[test]
    fn a_file_stays_first_and_folders_come_behind_it() {
        assert_eq!(found("form", None), ["src/pay/ui/Form.kt"]);
        // The whole name of two folders: right behind the best file, whose name begins so.
        assert_eq!(found("pay", None)[..3], ["src/payment.kt", "src/pay/", "src/old/pay/"]);
        assert_eq!(found("pa", None)[..3], ["src/payment.kt", "src/pay/", "src/old/pay/"]);
        // No file is named so: the folder is what is meant.
        assert_eq!(found("ui", None)[0], "src/pay/ui/");
        // Only a piece of a folder's name: a file that has it in its path stays what Enter opens.
        assert_eq!(found("ol", None)[..2], ["src/old/pay/Coin.kt", "src/old/"]);
    }

    #[test]
    fn a_path_typed_whole_comes_first() {
        assert_eq!(found("src/pay", None)[0], "src/pay/");
        assert_eq!(found("pay/", None)[..2], ["src/pay/", "src/old/pay/"]);
        assert_eq!(found("src/pay/Card.kt", None), ["src/pay/Card.kt"]);
        assert_eq!(found("old/pay", None)[..1], ["src/old/pay/"]);
        assert_eq!(found("src/nothing/here", None), Vec::<String>::new());
    }

    #[test]
    fn what_git_ignores_is_found_too() {
        assert_eq!(found(".env", None), ["[.env]"]);
        assert_eq!(found("build", None)[0], "[build/]");
        assert_eq!(found("local", None), ["[src/local.properties]"]);
        assert_eq!(found("src/pay/out", None)[0], "[src/pay/out/]");
        let on_disk = Place { path: "build/app/a.jar".into(), is_ignored: true, ..Default::default() };
        assert_eq!(found("build/app/a.jar", Some(on_disk)), ["[build/app/a.jar]"]);
        let ignored = strings(&["build/", ".env"]);
        assert!(is_ignored("build", &ignored) && is_ignored("build/app/a.jar", &ignored) && is_ignored(".env", &ignored));
        assert!(!is_ignored("builder", &ignored) && !is_ignored("src/.env", &ignored));
    }
}
