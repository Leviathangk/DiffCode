//! The editor or IDE that F4 opens a file in, at a line: the command that does it, finding the editors installed,
//! and running one.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::lang::l;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalEditor {
    pub name: String,
    /// The program and its arguments, with `{file}`, `{line}` and `{column}` where the place to open goes.
    pub command: String,
}

/// What a command looks like, for the field's placeholder.
pub const EXAMPLE: &str = if cfg!(windows) {
    "goland64.exe --line {line} --column {column} {file}"
} else {
    "goland --line {line} --column {column} {file}"
};

/// Splits `template` into words and fills `{file}`, `{line}` and `{column}` into each, so a path with spaces stays
/// one argument. None when a quote is left open or there is no program.
pub fn arguments(template: &str, file: &str, line: usize, column: usize) -> Option<Vec<String>> {
    arguments_for(template, file, line, column, cfg!(windows))
}

fn arguments_for(template: &str, file: &str, line: usize, column: usize, windows: bool) -> Option<Vec<String>> {
    let words = split_for(template, windows)?;
    if words.first().is_none_or(|w| w.is_empty()) {
        return None;
    }
    Some(
        words
            .into_iter()
            .map(|w| w.replace("{file}", file).replace("{line}", &line.to_string()).replace("{column}", &column.to_string()))
            .collect(),
    )
}

/// `arguments` for a whole folder, to open a project rather than a file at a line: `{file}` becomes the folder, and
/// the place goes, with whatever asks for it. A word that is only `{line}` or `{column}` goes with the option before
/// it ("--line {line}"); one with more in it ("+{line}", "--line={line}") goes alone; the word with the file keeps
/// the file ("{file}:{line}:{column}"), and loses VS Code's "--goto" (or "-g") in front of it.
pub fn folder_arguments(template: &str, folder: &str) -> Option<Vec<String>> {
    folder_arguments_for(template, folder, cfg!(windows))
}

fn folder_arguments_for(template: &str, folder: &str, windows: bool) -> Option<Vec<String>> {
    let words = split_for(template, windows)?;
    let (program, rest) = words.split_first()?;
    if program.is_empty() {
        return None;
    }
    let mut out = vec![program.clone()];
    for word in rest {
        if word.contains("{file}") {
            if out.len() > 1 && out.last().is_some_and(|w| w == "--goto" || w == "-g") {
                out.pop();
            }
            out.push(without_place(word).replace("{file}", folder));
        } else if word == "{line}" || word == "{column}" {
            if out.len() > 1 && out.last().is_some_and(|w| w.starts_with('-')) {
                out.pop();
            }
        } else if !word.contains("{line}") && !word.contains("{column}") {
            out.push(word.clone());
        }
    }
    Some(out)
}

/// `word` without `{line}` and `{column}`, and without the mark before each (":" in "{file}:{line}:{column}").
fn without_place(word: &str) -> String {
    let mut text = word.to_string();
    for placeholder in ["{line}", "{column}"] {
        while let Some(at) = text.find(placeholder) {
            let start = match text[..at].chars().next_back() {
                Some(c) if ":+#,".contains(c) => at - c.len_utf8(),
                _ => at,
            };
            text.replace_range(start..at + placeholder.len(), "");
        }
    }
    text
}

/// Words as this system's shell reads them: on Windows "…" quotes and a backslash is part of a path; elsewhere, as a
/// POSIX shell, '…' and "…" quote and a backslash escapes the next character outside single quotes.
pub fn split(text: &str) -> Option<Vec<String>> {
    split_for(text, cfg!(windows))
}

fn split_for(text: &str, windows: bool) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in text.chars() {
        if escaped {
            word.push(c);
            escaped = false;
        } else if quote == Some('\'') {
            if c == '\'' {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '\\' && !windows {
            escaped = true;
            in_word = true;
        } else if quote == Some('"') {
            if c == '"' {
                quote = None;
            } else {
                word.push(c);
            }
        } else if c == '"' || (c == '\'' && !windows) {
            quote = Some(c);
            in_word = true;
        } else if c.is_whitespace() {
            if in_word {
                words.push(std::mem::take(&mut word));
            }
            in_word = false;
        } else {
            word.push(c);
            in_word = true;
        }
    }
    if quote.is_some() || escaped {
        return None;
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

/// Quotes `text` as one word of a command, the way `split` reads it back.
pub fn quote(text: &str) -> String {
    quote_for(text, cfg!(windows))
}

fn quote_for(text: &str, windows: bool) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_./-+@:,%={}".contains(c) || (windows && c == '\\');
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else if windows {
        // A Windows path cannot hold a double quote.
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// Why `template` cannot be used, for the field that edits it; None when it can.
pub fn problem(template: &str) -> Option<String> {
    let text = template.trim();
    if text.is_empty() {
        return Some(l("Type a command", "请输入命令"));
    }
    if split(text).is_none_or(|w| w.is_empty()) {
        return Some(l("A quote is not closed", "有引号没有闭合"));
    }
    if !text.contains("{file}") {
        return Some(l("Put {file} where the file goes", "在放文件路径的位置写上 {file}"));
    }
    None
}

/// A name for an editor the user typed the command of: the program it runs, without its extension.
pub fn name_of(command: &str) -> String {
    let Some(program) = split(command).and_then(|w| w.into_iter().next()) else { return command.to_string() };
    let stem = Path::new(&program).file_stem().map(|s| s.to_string_lossy().into_owned());
    stem.filter(|s| !s.is_empty()).unwrap_or(program)
}

/// Where the editor a command runs is installed, to tell editors apart in a list: its program.
pub fn location_of(command: &str) -> String {
    location_for(command, cfg!(windows))
}

fn location_for(command: &str, windows: bool) -> String {
    split_for(command, windows).and_then(|w| w.into_iter().next()).unwrap_or_default()
}

// MARK: - Finding the editors installed

/// Editors installed here, found by the files their installations hold rather than by their names, so every JetBrains IDE
/// and every editor built from VS Code is found, under the name it gives itself.
pub fn installed() -> Vec<ExternalEditor> {
    let mut found = Vec::new();
    for (base, depth) in search_folders() {
        for dir in folders(&base, depth) {
            if let Some(editor) = editor_in(&dir, cfg!(windows)) {
                found.push(editor);
            }
        }
    }
    found.extend(on_path());
    tidy(found, cfg!(windows))
}

/// One of each command; several installations of one editor keep the folder they are in, so they can be told apart.
fn tidy(found: Vec<ExternalEditor>, windows: bool) -> Vec<ExternalEditor> {
    let mut unique: Vec<ExternalEditor> = Vec::new();
    for editor in found {
        if !unique.iter().any(|e| e.command == editor.command) {
            unique.push(editor);
        }
    }
    let names: Vec<String> = unique.iter().map(|e| e.name.clone()).collect();
    let mut out: Vec<ExternalEditor> = unique
        .into_iter()
        .map(|mut e| {
            if names.iter().filter(|n| **n == e.name).count() > 1 {
                e.name = format!("{} ({})", e.name, install_folder(Path::new(&location_for(&e.command, windows))).display());
            }
            e
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// The folder an editor's program was installed into: the one that holds its product description.
fn install_folder(program: &Path) -> &Path {
    program
        .ancestors()
        .skip(1)
        .find(|d| d.join("product-info.json").is_file() || d.join("resources").join("app").join("product.json").is_file())
        .or(program.parent())
        .unwrap_or(program)
}

/// Where installations are looked for, and how many folders down.
fn search_folders() -> Vec<(PathBuf, usize)> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut out = Vec::new();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(p) = env(var) {
                out.push((p, 2));
            }
        }
        if let Some(local) = env("LOCALAPPDATA") {
            // Per-user installs (VS Code's user setup, Cursor, the Toolbox App's IDEs since version 2).
            out.push((local.join("Programs"), 2));
            // Where the Toolbox App kept its IDEs before version 2: apps\<IDE>\ch-0\<build>.
            out.push((local.join("JetBrains").join("Toolbox").join("apps"), 4));
        }
    } else if let Some(home) = env("HOME") {
        out.push((home.join(".local/share/JetBrains/Toolbox/apps"), 4));
        for dir in ["Applications", "apps", "opt", ".local/opt", ".local/share"] {
            out.push((home.join(dir), 2));
        }
        // An IDE unpacked straight into the home folder (~/goland-2024.1).
        out.push((home, 1));
        out.push((PathBuf::from("/opt"), 2));
        out.push((PathBuf::from("/usr/share"), 1));
        out.push((PathBuf::from("/usr/local"), 1));
        out.push((PathBuf::from("/snap"), 2));
    }
    out
}

/// The folders inside `base`, `depth` levels down.
fn folders(base: &Path, depth: usize) -> Vec<PathBuf> {
    if depth == 0 {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(base) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) {
            let path = entry.path();
            out.extend(folders(&path, depth - 1));
            out.push(path);
        }
    }
    out
}

/// How to open a file at a line with the editor installed in `dir`, if there is one DiffCode knows how to drive.
fn editor_in(dir: &Path, windows: bool) -> Option<ExternalEditor> {
    // A JetBrains IDE: its launcher hands `--line` and `--column` to the IDE that is already running.
    let info = dir.join("product-info.json");
    if let Ok(text) = std::fs::read_to_string(&info) {
        let launcher = json_string(&text, "launcherPath")?;
        let program = dir.join(launcher.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !program.is_file() {
            return None;
        }
        let name = json_string(&text, "name").unwrap_or_else(|| name_of(&program.to_string_lossy()));
        let command = format!("{} --line {{line}} --column {{column}} {{file}}", quote_for(&program.to_string_lossy(), windows));
        return Some(ExternalEditor { name, command });
    }
    // VS Code and the editors built from it carry its command-line tool, named after the application.
    let product = dir.join("resources").join("app").join("product.json");
    let text = std::fs::read_to_string(product).ok()?;
    let tool = json_string(&text, "applicationName")?;
    let file = if windows { format!("{tool}.cmd") } else { tool.clone() };
    let cli = [dir.join("bin").join(&file), dir.join("resources").join("app").join("bin").join(&file)]
        .into_iter()
        .find(|p| p.is_file())?;
    let name = json_string(&text, "nameLong").unwrap_or(tool);
    Some(ExternalEditor { name, command: format!("{} --goto {{file}}:{{line}}:{{column}}", quote_for(&cli.to_string_lossy(), windows)) })
}

/// Editors known by the command they put on the PATH, which is all a Linux package or an AppImage leaves to find.
fn on_path() -> Vec<ExternalEditor> {
    if cfg!(windows) {
        return Vec::new();
    }
    const KNOWN: [(&str, &str, &str); 8] = [
        ("code", "Visual Studio Code", "--goto {file}:{line}:{column}"),
        ("code-insiders", "Visual Studio Code - Insiders", "--goto {file}:{line}:{column}"),
        ("codium", "VSCodium", "--goto {file}:{line}:{column}"),
        ("cursor", "Cursor", "--goto {file}:{line}:{column}"),
        ("windsurf", "Windsurf", "--goto {file}:{line}:{column}"),
        ("zed", "Zed", "{file}:{line}:{column}"),
        ("zeditor", "Zed", "{file}:{line}:{column}"),
        ("subl", "Sublime Text", "{file}:{line}:{column}"),
    ];
    let mut out: Vec<ExternalEditor> = Vec::new();
    for (program, name, args) in KNOWN {
        if out.iter().any(|e| e.name == name) {
            continue;
        }
        if let Some(path) = locate(program) {
            out.push(ExternalEditor { name: name.into(), command: format!("{} {args}", quote(&path.to_string_lossy())) });
        }
    }
    out
}

/// The first string value of `key` in a JSON text; enough for the flat fields of product-info.json and product.json.
fn json_string(text: &str, key: &str) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return (!out.is_empty()).then_some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

// MARK: - Running one

/// Where `program` is: as written when it has a path, else on the PATH or in the places editors put their
/// command-line tools (on Windows also as `.exe`, `.cmd` or `.bat`). None when it is in none of them.
pub fn locate(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 || path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if cfg!(windows) {
        if let Some(local) = env("LOCALAPPDATA") {
            dirs.push(local.join("JetBrains").join("Toolbox").join("scripts"));
        }
    } else if let Some(home) = env("HOME") {
        for dir in [".local/share/JetBrains/Toolbox/scripts", ".local/bin", "bin", "Library/Application Support/JetBrains/Toolbox/scripts"] {
            dirs.push(home.join(dir));
        }
        dirs.extend(["/usr/local/bin", "/snap/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    }
    let names: Vec<String> = if cfg!(windows) && path.extension().is_none() {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        exts.split(';').filter(|e| !e.is_empty()).map(|e| format!("{program}{}", e.to_lowercase())).collect()
    } else {
        vec![program.to_string()]
    };
    dirs.iter().flat_map(|d| names.iter().map(move |n| d.join(n))).find(|p| is_program(p))
}

fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Starts `editor` on `file` at `line` and `column`, in `dir`. An error when it could not start; `failed` gets what
/// the editor said if it ends in failure later (an IDE that was not running may instead live on for hours).
pub fn open(
    editor: &ExternalEditor,
    file: &Path,
    line: usize,
    column: usize,
    dir: &Path,
    failed: impl FnOnce(String) + Send + 'static,
) -> Result<(), String> {
    run(editor, arguments(&editor.command, &file.to_string_lossy(), line, column), dir, failed)
}

/// Starts `editor` on a whole folder, a project's, as `open` does a file.
pub fn open_folder(editor: &ExternalEditor, folder: &Path, failed: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    run(editor, folder_arguments(&editor.command, &folder.to_string_lossy()), folder, failed)
}

fn run(editor: &ExternalEditor, words: Option<Vec<String>>, dir: &Path, failed: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
    let mut words = words.ok_or_else(|| editor.command.clone())?;
    let program = words.remove(0);
    let mut cmd = match locate(&program) {
        Some(path) => {
            let mut cmd = Command::new(path);
            cmd.args(&words);
            cmd
        }
        #[cfg(unix)]
        None if Path::new(&program).components().count() == 1 => {
            // Somewhere only the user's shell knows about, as `goland` is once the Toolbox App put it on the PATH.
            let shell = std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file()).unwrap_or_else(|| "/bin/sh".into());
            let mut cmd = Command::new(shell);
            cmd.args(["-l", "-i", "-c", "exec \"$0\" \"$@\"", &program]).args(&words);
            cmd
        }
        None => return Err(l(&format!("{program} was not found."), &format!("找不到 {program}。"))),
    };
    cmd.current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A command-line tool (code.cmd, the Toolbox App's scripts) would flash a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: Ctrl+C in the terminal DiffCode was started from does not reach the editor.
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{program}: {e}"))?;
    let mut errors = child.stderr.take();
    std::thread::Builder::new()
        .name("diffcode-editor".into())
        .spawn(move || {
            // Read what it says to the end, so the pipe never fills, and keep only the last of it.
            let mut tail: Vec<u8> = Vec::new();
            if let Some(err) = errors.as_mut() {
                let mut chunk = [0u8; 4096];
                while let Ok(n) = err.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    tail.extend_from_slice(&chunk[..n]);
                    if tail.len() > 8192 {
                        tail.drain(..tail.len() - 4096);
                    }
                }
            }
            let Ok(status) = child.wait() else { return };
            if !status.success() {
                let text = String::from_utf8_lossy(&tail).trim().to_string();
                let code = status.code().map_or_else(|| "-".to_string(), |c| c.to_string());
                failed(if text.is_empty() { l(&format!("{program} exited with status {code}."), &format!("{program} 退出，状态码 {code}。")) } else { text });
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Starts `program` on `file`, for a double-click in the file tree (#104). An error when it could not start.
pub fn open_with(program: &Path, file: &Path) -> Result<(), String> {
    let mut cmd = Command::new(program);
    cmd.arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(folder) = file.parent() {
        cmd.current_dir(folder);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // A command-line program would flash a console window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let name = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut child = cmd.spawn().map_err(|e| format!("{name}: {e}"))?;
    // Waited for, so that it leaves no zombie behind when it ends.
    let _ = std::thread::Builder::new().name("diffcode-open-with".into()).spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_split_as_a_shell_would_and_fill_each_word() {
        let args = arguments("goland --line {line} --column {column} {file}", "/home/me/My Project/main.go", 42, 7).unwrap();
        assert_eq!(args, ["goland", "--line", "42", "--column", "7", "/home/me/My Project/main.go"]);
        assert_eq!(
            split_for(r#"a\ b "c \"d\"" 'e\f' '' x"#, false).unwrap(),
            ["a b", r#"c "d""#, r"e\f", "", "x"]
        );
        assert_eq!(split_for("code 'open", false), None);
        assert_eq!(arguments("   ", "f", 1, 1), None);
    }

    /// A project opens as its folder: the place goes from each kind of command, with whatever asks for it.
    #[test]
    fn a_folder_opens_without_the_line_and_column() {
        let open = |template: &str| folder_arguments_for(template, "/home/me/My Project", false);
        let folder = "/home/me/My Project".to_string();
        assert_eq!(open("goland --line {line} --column {column} {file}"), Some(vec!["goland".into(), folder.clone()]));
        assert_eq!(
            open("/usr/bin/open -na '/Applications/GoLand.app' --args --line {line} --column {column} {file}"),
            Some(vec!["/usr/bin/open".into(), "-na".into(), "/Applications/GoLand.app".into(), "--args".into(), folder.clone()])
        );
        assert_eq!(open("'/usr/share/code/bin/code' --goto {file}:{line}:{column}"), Some(vec!["/usr/share/code/bin/code".into(), folder.clone()]));
        assert_eq!(open("code -r -g \"{file}:{line}\""), Some(vec!["code".into(), "-r".into(), folder.clone()]));
        assert_eq!(open("zed {file}:{line}:{column}"), Some(vec!["zed".into(), folder.clone()]));
        // A word that holds the place and more goes alone, and the option before it stays.
        assert_eq!(open("emacsclient -n +{line}:{column} {file}"), Some(vec!["emacsclient".into(), "-n".into(), folder.clone()]));
        assert_eq!(open("mate --line={line} {file}"), Some(vec!["mate".into(), folder.clone()]));
        // The program itself is never taken for an option.
        assert_eq!(open("edit {line} {file}"), Some(vec!["edit".into(), folder]));
        assert_eq!(open("code 'open"), None);
        // On Windows a JetBrains IDE is its .exe; a path in quotes stays one word with its backslashes.
        assert_eq!(
            folder_arguments_for(r#""C:\Program Files\JetBrains\GoLand\bin\goland64.exe" --line {line} --column {column} {file}"#, r"D:\work\api", true),
            Some(vec![r"C:\Program Files\JetBrains\GoLand\bin\goland64.exe".into(), r"D:\work\api".into()])
        );
    }

    #[test]
    fn windows_commands_keep_backslashes_and_apostrophes() {
        assert_eq!(
            split_for(r#""C:\Program Files\JetBrains\GoLand\bin\goland64.exe" --line {line} C:\Users\O'Neil\{file}"#, true).unwrap(),
            [r"C:\Program Files\JetBrains\GoLand\bin\goland64.exe", "--line", "{line}", r"C:\Users\O'Neil\{file}"]
        );
        assert_eq!(split_for(r#"code "{file}"#, true), None);
    }

    #[test]
    fn quoted_words_read_back_as_themselves() {
        for windows in [false, true] {
            for word in [r"C:\Program Files\Microsoft VS Code\bin\code.cmd", "/opt/My Editor/bin/editor.sh", "{file}", ""] {
                assert_eq!(split_for(&quote_for(word, windows), windows).unwrap(), [word]);
            }
        }
        assert_eq!(split_for(&quote_for("it's", false), false).unwrap(), ["it's"]);
    }

    #[test]
    fn a_typed_command_must_say_where_the_file_goes() {
        assert_eq!(problem("subl {file}:{line}"), None);
        assert!(problem("").is_some());
        assert!(problem("subl --wait").is_some());
    }

    #[test]
    fn editors_are_named_after_the_program_they_run() {
        assert_eq!(name_of("goland --line {line} {file}"), "goland");
        assert_eq!(name_of("/opt/goland/bin/goland.sh {file}"), "goland");
        assert_eq!(location_of("/opt/goland/bin/goland.sh {file}"), "/opt/goland/bin/goland.sh");
    }

    #[test]
    fn json_strings_are_read_with_their_escapes() {
        let text = r#"{ "name" : "GoLand", "launch": [{"os": "Linux", "launcherPath": "bin/goland.sh"}], "x": "a\"b\u00e9" }"#;
        assert_eq!(json_string(text, "name").as_deref(), Some("GoLand"));
        assert_eq!(json_string(text, "launcherPath").as_deref(), Some("bin/goland.sh"));
        assert_eq!(json_string(text, "x").as_deref(), Some("a\"bé"));
        assert_eq!(json_string(text, "missing"), None);
    }

    #[test]
    fn installed_editors_are_found_by_what_their_folders_hold() {
        let root = tempfile::tempdir().unwrap();
        let make = |path: &str, text: &str| {
            let p = root.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        // A JetBrains IDE, as the Toolbox App or a tarball leaves it, and two copies of another.
        make("goland/product-info.json", r#"{"name": "GoLand", "launch": [{"launcherPath": "bin/goland.sh"}]}"#);
        make("goland/bin/goland.sh", "");
        make("a/twin/product-info.json", r#"{"name": "Twin", "launch": [{"launcherPath": "bin/twin"}]}"#);
        make("a/twin/bin/twin", "");
        make("b/twin/product-info.json", r#"{"name": "Twin", "launch": [{"launcherPath": "bin/twin"}]}"#);
        make("b/twin/bin/twin", "");
        // An editor built from VS Code, with its tool where Windows and Linux installs put it.
        make("Microsoft VS Code/resources/app/product.json", r#"{"applicationName": "code", "nameLong": "Visual Studio Code"}"#);
        make("Microsoft VS Code/bin/code", "");
        make("cursor/resources/app/product.json", r#"{"applicationName": "cursor", "nameLong": "Cursor"}"#);
        make("cursor/resources/app/bin/cursor.cmd", "");
        // An IDE whose launcher is missing, and a folder that is no editor.
        make("broken/product-info.json", r#"{"name": "Broken", "launch": [{"launcherPath": "bin/gone"}]}"#);
        make("notes/readme.txt", "");

        // As a Linux machine finds them (POSIX quoting), whatever this machine is.
        let editors = tidy(folders(root.path(), 2).iter().filter_map(|d| editor_in(d, false)).collect(), false);
        let names: Vec<&str> = editors.iter().map(|e| e.name.as_str()).collect();
        let a = root.path().join("a").join("twin").display().to_string();
        let b = root.path().join("b").join("twin").display().to_string();
        assert_eq!(names, ["GoLand", &format!("Twin ({a})"), &format!("Twin ({b})"), "Visual Studio Code"]);
        let launcher = root.path().join("goland").join("bin").join("goland.sh").display().to_string();
        assert_eq!(arguments_for(&editors[0].command, "/f.go", 9, 2, false).unwrap(), [&launcher, "--line", "9", "--column", "2", "/f.go"]);
        let code = editors.iter().find(|e| e.name == "Visual Studio Code").unwrap();
        assert_eq!(arguments_for(&code.command, "/f.go", 9, 2, false).unwrap()[1..], ["--goto", "/f.go:9:2"]);
        // As Windows finds them: the tools are .cmd files, and paths are quoted with double quotes.
        let cursor = editor_in(&root.path().join("cursor"), true).unwrap();
        assert_eq!(cursor.name, "Cursor");
        let tool = root.path().join("cursor").join("resources").join("app").join("bin").join("cursor.cmd").display().to_string();
        assert_eq!(arguments_for(&cursor.command, r"C:\a b\f.go", 9, 2, true).unwrap(), [&tool, "--goto", r"C:\a b\f.go:9:2"]);
    }

    #[cfg(unix)]
    #[test]
    fn an_editor_gets_the_place_and_its_failure_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("args.txt");
        let script = dir.path().join("record.sh");
        std::fs::write(&script, format!("#!/bin/sh\nprintf '%s\\n' \"$*\" > '{}'\n", out.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let editor = ExternalEditor { name: "r".into(), command: format!("{} {{file}} {{line}} {{column}}", quote(&script.to_string_lossy())) };
        let (tx, rx) = std::sync::mpsc::channel();
        let tx2 = tx.clone();
        open(&editor, Path::new("/tmp/a b.go"), 12, 3, dir.path(), move |e| tx2.send(e).unwrap()).unwrap();
        drop(tx);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).is_err(), "a clean exit reports nothing");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "/tmp/a b.go 12 3\n");

        let failing = ExternalEditor { name: "f".into(), command: "/bin/sh -c 'echo boom >&2; exit 3' {file}".into() };
        let (tx, rx) = std::sync::mpsc::channel();
        open(&failing, Path::new("/tmp/x"), 1, 1, dir.path(), move |e| tx.send(e).unwrap()).unwrap();
        assert_eq!(rx.recv_timeout(crate::util::PATIENCE).unwrap(), "boom");

        let missing = ExternalEditor { name: "m".into(), command: "/no/such/editor {file}".into() };
        assert!(open(&missing, Path::new("/tmp/x"), 1, 1, dir.path(), |_| {}).is_err());
    }
}
