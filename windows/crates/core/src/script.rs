//! What a terminal runs for a project's script, or for a script file beside whose first line ▶ was clicked (#121): the
//! command, and then a shell in its place, so the tab stays usable.

use crate::ai::sh_quote;
use crate::ssh;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Where a script runs, which decides what counts as one and how it is run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Linux, a WSL distro, a computer over SSH: `sh` is there.
    Unix,
    /// A folder of this Windows computer.
    Windows,
}

impl Place {
    pub fn of(directory: &std::path::Path) -> Place {
        if cfg!(windows) && crate::wsl::location(directory).is_none() && ssh::location(directory).is_none() {
            Place::Windows
        } else {
            Place::Unix
        }
    }
}

fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn program_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

const SHELLS: [&str; 8] = ["sh", "bash", "dash", "zsh", "ksh", "mksh", "ash", "fish"];

/// The program a script's first line names, with its arguments: `#!/usr/bin/env -S python3 -u`. None without one
/// (`#![allow(…)]` starts Rust code, not a script).
pub fn shebang(line: &str) -> Option<Vec<String>> {
    let words: Vec<String> = line.strip_prefix("#!")?.split_whitespace().map(str::to_string).collect();
    words.first()?.starts_with('/').then_some(words)
}

/// What runs the script when it is not a program itself, where there is `sh`: what its extension calls for; for a `.sh`
/// file the shell its first line names, if it names one; for a file with no such extension the program its first line
/// names. None for a file that is no script.
pub fn interpreter(path: &str, first_line: &str) -> Option<Vec<String>> {
    let named = shebang(first_line);
    let words = |w: &str| Some(vec![w.to_string()]);
    match extension(path).as_str() {
        "py" => words("python3"),
        "zsh" => words("zsh"),
        "bash" => words("bash"),
        "sh" => named.filter(|n| n.iter().any(|w| SHELLS.contains(&program_name(w)))).or_else(|| words("bash")),
        _ => named,
    }
}

/// Whether ▶ shows beside the first line of the file at `path`.
pub fn is_script(path: &str, first_line: &str, place: Place) -> bool {
    match place {
        Place::Unix => interpreter(path, first_line).is_some(),
        Place::Windows => windows_file(path, first_line).is_some(),
    }
}

/// The file as a shell in the project's folder names it: `./scripts/build.sh`.
pub fn file_word(path: &str) -> String {
    sh_quote(&format!("./{path}"))
}

/// What `sh` in the project's folder runs for the script at `path`: the file itself when it says what runs it and may be
/// run, else its interpreter with it. Whether it may is asked where it runs: from here a file over SSH or in WSL doesn't
/// tell. None for a file that is no script.
pub fn file_line(path: &str, first_line: &str) -> Option<String> {
    let file = file_word(path);
    let through = interpreter(path, first_line)?.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" ") + " " + &file;
    Some(match shebang(first_line) {
        Some(_) => format!("if [ -x {file} ]; then {file}; else {through}; fi"),
        None => through,
    })
}

/// The title a terminal is given once its script is over (#153): the way to know that works in WSL and over SSH too, where
/// the programs that run are out of sight from here.
pub const OVER_TITLE: &str = "DiffCode: the script is over";

/// Gives the terminal that title, for `sh`. The console of Windows passes on only the last of the titles that come close
/// together, and a shell may give one with its first prompt: `on_windows` it waits until this one is through.
fn over_sh(on_windows: bool) -> String {
    let pause = if on_windows { "sleep .1 2>/dev/null; " } else { "" };
    format!("printf '\\033]2;{OVER_TITLE}\\007'; {pause}")
}

/// `job`, then the shell `then` (words for `sh`) in its place. The job is a process group of its own (`set -m`), as a
/// command typed at a prompt is, so that ⌃C stops it and not what comes after. ⌃Z does nothing meanwhile, as the shell
/// that would bring a stopped job back isn't there yet; the terminal is then put as it was, whatever the job left it as,
/// and told that the job is over. `on_windows`: the terminal is on a Windows computer. Without a shell to follow, the line
/// ends with the job, and the tab closes (#226).
fn line(job: &str, then: Option<&str>, on_windows: bool) -> String {
    let after = then.map_or_else(|| "exit 0".to_string(), |then| format!("{}exec {then}", over_sh(on_windows)));
    format!("t=$(stty -g 2>/dev/null); stty susp undef 2>/dev/null; set -m; trap : INT; {job}; trap - INT; set +m; stty \"$t\" 2>/dev/null; {after}")
}

/// Prints `text` dimmed, for `sh`: what is about to run.
pub fn banner_sh(text: &str) -> String {
    format!("printf '\\033[2m%s\\033[0m\\n\\n' {}; ", sh_quote(text))
}

/// What runs: a command as typed in the script's editor, or a line for `sh`, as `file_line` made for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Command(String),
    File(String),
}

/// A program and its arguments for `sh`, each handed over as it is, whatever is in it (#226).
pub fn sh_words(words: &[String]) -> String {
    words.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" ")
}

impl Job {
    /// The job for `sh`, a command being read by the shell `shell` (a word for `sh`).
    fn read_by(&self, shell: &str) -> String {
        match self {
            Job::Command(command) => format!("{shell} -c {}", sh_quote(command)),
            Job::File(line) => line.clone(),
        }
    }
}

/// Whether the shell `program` takes a command with `-c`. Another program chosen as the terminal's shell (tmux, say) runs
/// nothing for us: `sh` reads the command then.
pub fn takes_commands(program: &str) -> bool {
    let name = program_name(program).to_ascii_lowercase();
    SHELLS.contains(&name.as_str()) || ["csh", "tcsh", "nu", "pwsh"].contains(&name.as_str())
}

/// `/bin/sh`'s line on Linux: a command is read by the shell terminals here use (#92, `shell` with its arguments), so that
/// what works at its prompt works here, with the login shell's `path` when it is known; the same shell comes after, unless
/// the terminal `closes` with the job.
pub fn local_line(job: &Job, shell: &[String], path: Option<&str>, banner: &str, closes: bool) -> String {
    let reader = shell.first().filter(|p| takes_commands(p)).map_or("/bin/sh", |p| p.as_str());
    let then = (!closes).then(|| sh_words(shell));
    format!("{}{}{}", banner_sh(banner), export_path(path), line(&job.read_by(&sh_quote(reader)), then.as_deref(), false))
}

/// `sh`'s line inside a WSL distro, with the login shell of its user.
pub fn wsl_line(job: &Job, path: Option<&str>, banner: &str, closes: bool) -> String {
    let then = (!closes).then_some("\"$s\" -l");
    format!("{}{}{}; {}", banner_sh(banner), export_path(path), crate::ai::LOGIN_SHELL, line(&job.read_by("\"$s\""), then, true))
}

fn export_path(path: Option<&str>) -> String {
    path.map(|p| format!("PATH={}; export PATH; ", sh_quote(p))).unwrap_or_default()
}

/// What ssh is given to run in `directory` there: the job, started by the login shell of that computer, which knows its
/// PATH, then that shell as its terminal would be. When the folder is gone nothing runs: the shell says so and stays.
pub fn remote_command(job: &Job, directory: &str, banner: &str) -> String {
    let job = match job {
        Job::Command(command) => format!("\"$s\" -l -c {}", remote_quote(command)),
        // The login shell only sets up the PATH: the line is for `sh`, whatever that shell is.
        Job::File(file) => format!("\"$s\" -l -c {}", remote_quote(&format!("exec sh -c {}", remote_quote(file)))),
    };
    let there = format!(
        "{}s=${{SHELL:-/bin/sh}}; cd -- {} || exec \"$s\" -l; {}",
        banner_sh(banner),
        remote_quote(directory),
        line(&job, Some("\"$s\" -l"), cfg!(windows))
    );
    format!("exec sh -c {}", remote_quote(&there))
}

/// One word for any shell that may read it. A quote inside is written between double quotes rather than after a backslash,
/// which fish, the login shell of some computers, reads differently inside quotes.
fn remote_quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./-+@:,%=".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\"'\"'"))
    }
}

// MARK: - Windows

/// How a script file runs on Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowsFile {
    /// Git Bash with these arguments.
    Bash(Vec<String>),
    /// The Python launcher, or Python, with the file.
    Python(String),
    /// Windows PowerShell or PowerShell 7 with the file. `RemoteSigned`: the scripts of a repository run, which Windows
    /// refuses unless told otherwise, and one downloaded and not signed still doesn't.
    PowerShell(String),
    /// The command prompt's own.
    Batch(String),
}

/// How the script at `path` runs on Windows: by its extension, or with none of those through Git Bash, which starts what
/// its `#!` line names. None for a file that is no script there.
pub fn windows_file(path: &str, first_line: &str) -> Option<WindowsFile> {
    let native = format!(".\\{}", path.replace('/', "\\"));
    match extension(path).as_str() {
        "ps1" => Some(WindowsFile::PowerShell(native)),
        "bat" | "cmd" => Some(WindowsFile::Batch(native)),
        "py" => Some(WindowsFile::Python(native)),
        "sh" | "bash" => Some(WindowsFile::Bash(vec![format!("./{path}")])),
        _ => shebang(first_line).map(|named| {
            if named.iter().any(|w| program_name(w).starts_with("python")) {
                WindowsFile::Python(native)
            } else {
                WindowsFile::Bash(vec!["-c".into(), file_word(path)])
            }
        }),
    }
}

/// `text` as one word of PowerShell, to which the curly quotes are quotes too.
pub fn powershell_quote(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201B}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// `text` as one argument on the command prompt's line. No quote can be inside: Windows has none in names.
pub fn cmd_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('"', ""))
}

/// A program and its arguments on the command prompt's line, each reaching the program as it is (#226). A quote inside is
/// written `\"`, which every program reads the same way, and the command prompt is kept from seeing any quote or sign (`^`).
/// Unless it `is_exe`, it may be a batch file, which has its arguments read a second time as it hands them on: there quotes
/// are doubled, so that nothing in a word is ever outside of them. (Git and programs made with Go end the argument at such a
/// quote.) `%` is kept from naming a variable by one that is empty. The line ends at a line end, so a space stands for that.
pub fn cmd_words(words: &[String], is_exe: bool) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_-./\\:@+".contains(c);
    let word = |(at, text): (usize, &String)| {
        if !text.is_empty() && text.chars().all(safe) {
            return text.clone();
        }
        // The program's own name has no quotes in it, and with a space in it has to be seen in quotes.
        let is_escaped = is_exe && at > 0;
        let edge = if is_escaped { "^\"" } else { "\"" };
        let (mut out, mut backslashes) = (String::from(edge), 0);
        for c in text.chars() {
            match c {
                // A backslash counts for itself but before a quote.
                '"' => out.push_str(&"\\".repeat(backslashes)),
                '&' | '|' | '<' | '>' | '(' | ')' | '^' if is_escaped => out.push('^'),
                '%' => out.push_str("%%cd:~,"),
                _ => {}
            }
            backslashes = if c == '\\' { backslashes + 1 } else { 0 };
            match c {
                '"' => out.push_str(if is_escaped { "\\^\"" } else { "\"\"" }),
                '\r' | '\n' => out.push(' '),
                c => out.push(c),
            }
        }
        out.push_str(&"\\".repeat(backslashes));
        out.push_str(edge);
        out
    };
    let mut words = words.to_vec();
    if let Some(program) = words.first_mut() {
        // To the command prompt, what follows a slash in a program's name is an option.
        *program = program.replace('/', "\\");
    }
    words.iter().enumerate().map(word).collect::<Vec<_>>().join(" ")
}

/// Whether the command prompt in `dir` finds a program of its own by this name, not a batch file: first there, then in the
/// folders of `path`, in each by the endings `exts` (PATHEXT) in their order.
pub fn is_exe(program: &str, dir: &Path, path: &OsStr, exts: &str) -> bool {
    let is_place = program.contains(['/', '\\']);
    let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(path).filter(|_| !is_place));
    let as_it_is = Path::new(program).extension().map(|_| program.to_string());
    let names: Vec<String> = as_it_is.into_iter().chain(exts.split(';').filter(|e| !e.is_empty()).map(|e| format!("{program}{e}"))).collect();
    // Asked about the file itself: one of the Microsoft Store is a link no one can follow.
    let is_there = |file: &PathBuf| std::fs::symlink_metadata(file).is_ok_and(|m| !m.is_dir());
    let found = dirs.flat_map(|d| names.iter().map(move |n| d.join(n)).collect::<Vec<_>>()).find(is_there);
    found.and_then(|f| f.extension().map(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com"))).unwrap_or(false)
}

/// What PowerShell runs after `-NoExit -Command`: `banner` dimmed, then the command as typed, and on a line of its own, in
/// case the command ends in a comment, the word that it is over, which a prompt with a title of its own waits for (see
/// `over_sh`). Ctrl+C ends all of it at once, without that word. Where the terminal `closes` with it there is no such word.
pub fn powershell_line(command: &str, banner: &str, closes: bool) -> String {
    let banner = powershell_quote(banner);
    let over = format!("$Host.UI.RawUI.WindowTitle = {}; Start-Sleep -Milliseconds 100", powershell_quote(OVER_TITLE));
    format!("Write-Host -ForegroundColor DarkGray {banner}; Write-Host; {command}\n{}", if closes { "" } else { &over })
}

/// What `cmd.exe /d /s /k` runs: `banner` dimmed, the command as typed, the word that it is over, then the shell `then`
/// (already quoted) when it is not cmd itself. Where the terminal `closes` with it (`/c`), the command alone.
pub fn cmd_line(command: &str, then: Option<&str>, banner: &str, closes: bool) -> String {
    let then = then.map(|t| format!(" & {t}")).unwrap_or_default();
    let over = if closes { String::new() } else { format!(" & title {OVER_TITLE}{then}") };
    format!("\"{}{command}{over}\"", crate::ai::banner_cmd(banner))
}

/// What a bash on Windows runs after `--login -c`: `banner` dimmed, the command as typed, in a shell of its own so that an
/// `exit` in it ends only that, the word that it is over, then the bash again (its words) as a terminal has it; or nothing
/// more where the terminal closes with it.
pub fn bash_line(command: &str, then: Option<&[String]>, banner: &str) -> String {
    let after = then.map(|then| format!("{}exec {}", over_sh(true), sh_words(then))).unwrap_or_default();
    format!("{}trap : INT; (eval {}); trap - INT; {after}", banner_sh(banner), sh_quote(command))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_for_the_command_prompt() {
        let line = |words: &[&str]| cmd_words(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), false);
        assert_eq!(line(&["npm", "run", "dev", "--port=1"]), "npm run dev \"--port=1\"");
        assert_eq!(line(&["./tools/my build.cmd", "a/b"]), "\".\\tools\\my build.cmd\" a/b", "a slash begins an option in a program's name");
        assert_eq!(line(&["x", "", "a & b", "say \"hi\"", "c:\\d e\\", "1\\\"2", "100%", "a\r\nb"]), "x \"\" \"a & b\" \"say \"\"hi\"\"\" \"c:\\d e\\\\\" \"1\\\\\"\"2\" \"100%%cd:~,%\" \"a  b\"");
    }

    /// What a program makes of its command line. Of two quotes in a row inside of quotes both rules there are make one; by
    /// the `old` one, which Git and programs made with Go follow, the quotes end there too.
    fn arguments(line: &str, old: bool) -> Vec<String> {
        let (mut all, mut word, mut is_quoted, mut backslashes) = (Vec::new(), None::<String>, false, 0);
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' {
                backslashes += 1;
                word.get_or_insert_with(String::new);
                continue;
            }
            let before = std::mem::take(&mut backslashes);
            let add = |word: &mut Option<String>, text: &str| word.get_or_insert_with(String::new).push_str(text);
            match c {
                '"' => {
                    add(&mut word, &"\\".repeat(before / 2));
                    if before % 2 == 1 {
                        add(&mut word, "\"");
                    } else if is_quoted && chars.peek() == Some(&'"') {
                        chars.next();
                        add(&mut word, "\"");
                        is_quoted = !old;
                    } else {
                        is_quoted = !is_quoted;
                    }
                }
                ' ' if !is_quoted => all.extend(word.take().map(|w| w + &"\\".repeat(before))),
                c => add(&mut word, &format!("{}{c}", "\\".repeat(before))),
            }
        }
        if let Some(word) = word {
            all.push(word + &"\\".repeat(backslashes));
        }
        all
    }

    /// What is left of a line once the command prompt has read it, which must not have met a sign of its own.
    fn read_by_cmd(line: &str) -> String {
        let (mut out, mut is_quoted) = (String::new(), false);
        let line = line.replace("%%cd:~,%", "%");
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '^' if !is_quoted => out.extend(chars.next()),
                '"' => {
                    is_quoted = !is_quoted;
                    out.push(c);
                }
                '&' | '|' | '<' | '>' if !is_quoted => panic!("{c} counts in {line}"),
                c => out.push(c),
            }
        }
        assert!(!is_quoted, "the quotes do not end in {line}");
        out
    }

    #[test]
    fn a_quote_inside_an_argument_ends_it_for_no_program() {
        let given = ["git", "", "say \"hi\" now", "5\" & 6", "\"", "\\\"", "a ^ b|c>d (e) <f", "c:\\d e\\", "100% %PATH%", "x\"y", "--n=\"1 2\"", "last"];
        let words: Vec<String> = given.iter().map(|w| w.to_string()).collect();
        let line = cmd_words(&words, true);
        for old in [true, false] {
            assert_eq!(arguments(&read_by_cmd(&line), old), given, "old: {old}, {line}");
        }
        let doubled = cmd_words(&words, false);
        assert_eq!(arguments(&read_by_cmd(&doubled), false), given, "{doubled}");
        assert_ne!(arguments(&read_by_cmd(&doubled), true), given, "why there are two ways");
        let spaced = cmd_words(&["C:/My Tools/x.exe".to_string(), "a b".into()], true);
        assert_eq!(spaced, "\"C:\\My Tools\\x.exe\" ^\"a b^\"");
    }

    #[test]
    fn whether_a_name_is_a_program_or_a_batch_file() {
        let dir = tempfile::tempdir().unwrap();
        let (here, one, two) = (dir.path().join("here"), dir.path().join("one"), dir.path().join("two"));
        for (folder, files) in [(&here, ["run.cmd", "here.exe"]), (&one, ["npm.cmd", "both.exe"]), (&two, ["git.exe", "both.cmd"])] {
            std::fs::create_dir_all(folder.join("tools.exe")).unwrap();
            for file in files {
                std::fs::write(folder.join(file), "").unwrap();
            }
        }
        std::fs::write(two.join("x.com"), "").unwrap();
        let path = std::env::join_paths([&one, &two]).unwrap();
        let is = |name: &str| is_exe(name, &here, &path, ".com;.exe;.bat;.cmd");
        for name in ["here", "here.exe", "git", "git.exe", "both", "x", "./here", "../two/git"] {
            assert!(is(name), "{name}");
        }
        for name in ["run", "run.cmd", "npm", "npm.cmd", "both.cmd", "tools", "tools.exe", "echo", "./git", "../one/npm", ""] {
            assert!(!is(name), "{name}");
        }
    }

    /// The same for real: by the command prompt, and by a batch file that hands its arguments on, as those of npm do.
    #[cfg(windows)]
    #[test]
    fn a_program_gets_its_words_through_the_command_prompt() {
        use std::os::windows::process::CommandExt;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("say words.exe");
        std::fs::write(dir.path().join("say.rs"), "fn main() { print!(\"{:?}\", std::env::args().skip(1).collect::<Vec<_>>()) }").unwrap();
        let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
        assert!(std::process::Command::new(rustc).arg(dir.path().join("say.rs")).arg("-o").arg(&program).status().unwrap().success());
        std::fs::write(dir.path().join("hand on.cmd"), "@\"%~dp0say words.exe\" %*\r\n").unwrap();
        let given = ["Fix it & echo made > made", "\"quoted\" & x", "", "%PATH% 100%", "a^b|c>d", "c:\\d e\\", "\\\"", "!x!", "中文 (1)", "-n"];
        let given = given.into_iter().chain(["5\" & 6", "say \"q\" now"]).collect::<Vec<_>>();
        for (program, is_exe) in [("./say words.exe", true), ("./say words.exe", false), (".\\hand on.cmd", false)] {
            let words: Vec<String> = std::iter::once(program).chain(given.iter().copied()).map(str::to_string).collect();
            for closes in [true, false] {
                let line = cmd_line(&cmd_words(&words, is_exe), closes.then_some(()).map_or(Some("exit 0"), |_| None), "$ 100% \"a & b\" & \" x", closes);
                let said = std::process::Command::new("cmd.exe").args(["/d", "/s", "/c"]).raw_arg(&line).current_dir(dir.path()).output().unwrap();
                let said = String::from_utf8_lossy(&said.stdout).into_owned();
                assert!(said.contains(&format!("{given:?}")), "{program}: {said}\n{line}");
                assert!(said.contains("$ 100% \"a & b\" & \" x"), "{said}");
            }
        }
        assert!(!dir.path().join("made").exists());
    }

    fn words(w: &[&str]) -> Option<Vec<String>> {
        Some(w.iter().map(|w| w.to_string()).collect())
    }

    #[test]
    fn what_runs_a_file_where_there_is_sh() {
        assert_eq!(interpreter("build.sh", "echo hi"), words(&["bash"]));
        assert_eq!(interpreter("build.sh", "#!/bin/sh -e"), words(&["/bin/sh", "-e"]), "a .sh file names its shell");
        assert_eq!(interpreter("build.sh", "#!/usr/bin/env zsh"), words(&["/usr/bin/env", "zsh"]));
        assert_eq!(interpreter("build.sh", "#!/usr/bin/make -f"), words(&["bash"]));
        assert_eq!(interpreter("a/b.BASH", ""), words(&["bash"]));
        assert_eq!(interpreter("b.zsh", "#!/bin/bash"), words(&["zsh"]));
        assert_eq!(interpreter("tool.py", "#!/usr/bin/python"), words(&["python3"]));
        assert_eq!(interpreter("bin/deploy", "#!/usr/bin/env -S node --no-warnings\r"), words(&["/usr/bin/env", "-S", "node", "--no-warnings"]));
        assert_eq!(interpreter("bin/deploy", "deploy"), None);
        assert_eq!(interpreter("main.rs", "#![allow(dead_code)]"), None, "Rust, not a script");
        assert!(!is_script("build.ps1", "Write-Host hi", Place::Unix), "Windows' own scripts run only there");
        assert!(!is_script("build.bat", "@echo off", Place::Unix));
        assert!(!is_script(".sh", "", Place::Unix), "a file called .sh has no extension");
    }

    #[test]
    fn the_line_for_a_file() {
        assert_eq!(file_line("scripts/build.sh", "").unwrap(), "bash ./scripts/build.sh");
        assert_eq!(file_line("my tools/it's 报告.py", "").unwrap(), "python3 './my tools/it'\\''s 报告.py'");
        assert_eq!(file_line("-x.sh", "#!/bin/sh").unwrap(), "if [ -x ./-x.sh ]; then ./-x.sh; else /bin/sh ./-x.sh; fi");
        assert_eq!(file_line("a.txt", "hi"), None);
    }

    #[test]
    fn what_runs_a_file_on_windows() {
        use WindowsFile::*;
        assert_eq!(windows_file("tools/my build.ps1", ""), Some(PowerShell(".\\tools\\my build.ps1".into())));
        assert_eq!(windows_file("build.BAT", "@echo off"), Some(Batch(".\\build.BAT".into())));
        assert_eq!(windows_file("run.cmd", ""), Some(Batch(".\\run.cmd".into())));
        assert_eq!(windows_file("报告.py", "#!/usr/bin/env python3"), Some(Python(".\\报告.py".into())));
        assert_eq!(windows_file("a/b c.sh", "#!/bin/sh"), Some(Bash(vec!["./a/b c.sh".into()])));
        assert_eq!(windows_file("bin/it's", "#!/usr/bin/env node"), Some(Bash(vec!["-c".into(), "'./bin/it'\\''s'".into()])));
        assert_eq!(windows_file("bin/report", "#!/usr/bin/env python3"), Some(Python(".\\bin\\report".into())));
        assert_eq!(windows_file("main.rs", "#![no_std]"), None);
        assert!(!is_script("a.zsh", "echo", Place::Windows), "no zsh there");
    }

    #[test]
    fn lines_for_windows_shells() {
        assert_eq!(powershell_line("npm run dev # it", "$ it's", false), "Write-Host -ForegroundColor DarkGray '$ it''s'; Write-Host; npm run dev # it\n$Host.UI.RawUI.WindowTitle = 'DiffCode: the script is over'; Start-Sleep -Milliseconds 100");
        assert_eq!(
            cmd_line("npm run dev", Some("\"C:\\a b\\nu.exe\""), "$ a & b", false),
            "\"echo \x1b[2m$ a ^& b\x1b[0m& echo.& npm run dev & title DiffCode: the script is over & \"C:\\a b\\nu.exe\"\""
        );
        assert!(cmd_line("call \".\\my build.bat\"", None, "x", false).ends_with("& echo.& call \".\\my build.bat\" & title DiffCode: the script is over\""));
        let bash = ["C:\\Program Files\\Git\\bin\\bash.exe".to_string(), "--login".into(), "-i".into()];
        assert!(bash_line("echo 'a b'", Some(&bash), "x")
            .ends_with("trap : INT; (eval 'echo '\\''a b'\\'''); trap - INT; printf '\\033]2;DiffCode: the script is over\\007'; sleep .1 2>/dev/null; exec 'C:\\Program Files\\Git\\bin\\bash.exe' --login -i"));
    }

    /// The lines, run for real by the `sh` here.
    #[cfg(unix)]
    mod run {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use std::path::Path;
        use std::process::{Command, Stdio};

        fn sh(line: &str, dir: &Path, shell: Option<&Path>) -> String {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", line]).current_dir(dir).stdin(Stdio::null()).stderr(Stdio::null());
            if let Some(shell) = shell {
                c.env("SHELL", shell);
            }
            let said = String::from_utf8_lossy(&c.output().unwrap().stdout).replace("\x1b[2m$ x\x1b[0m\n\n", "");
            said.replace(&format!("\x1b]2;{OVER_TITLE}\x07"), "<over>")
        }

        fn program(path: &Path, text: &str) {
            std::fs::write(path, text).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// A program gets its words as they are, whatever is in them; one word is a line to read (#226).
        #[test]
        fn words_are_handed_over_as_they_are() {
            let dir = tempfile::tempdir().unwrap();
            let task = "Fix it; touch made $(touch made) `touch made` && touch made\n'\"x\"' *";
            let words = ["printf", "[%s]", task, "", "-n"].map(str::to_string);
            let line = |closes| local_line(&Job::File(sh_words(&words)), &after(), None, "$ x", closes);
            assert_eq!(sh(&line(true), dir.path(), None), format!("[{task}][][-n]"));
            assert_eq!(sh(&line(false), dir.path(), None), format!("[{task}][][-n]<over>then a shell\n"));
            assert!(!dir.path().join("made").exists());
            // Closed with its command, the terminal ends well however that did.
            let line = local_line(&Job::File("sh -c 'exit 3'".into()), &after(), None, "$ x", true);
            assert_eq!(Command::new("/bin/sh").args(["-c", &line]).stdin(Stdio::null()).output().unwrap().status.code(), Some(0));
        }

        /// In place of the shell that comes after: it says that its turn came.
        fn after() -> Vec<String> {
            vec!["/bin/echo".into(), "then".into(), "a shell".into()]
        }

        #[test]
        fn a_file_runs_with_any_name_and_a_shell_comes_after() {
            let dir = tempfile::tempdir().unwrap();
            let name = "it's \"报告\" $HOME `x`;.sh";
            let file = dir.path().join(name);
            std::fs::write(&file, "#!/bin/sh\nprintf '%s|' \"$0\" ran; exit 3\n").unwrap();
            let job = Job::File(file_line(name, "#!/bin/sh").unwrap());
            let line = local_line(&job, &after(), None, "$ x", false);
            let said = format!("./{name}|ran|<over>then a shell\n");
            assert_eq!(sh(&line, dir.path(), None), said, "not a program itself: through its interpreter");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(sh(&line, dir.path(), None), said);
        }

        #[test]
        fn a_command_is_read_by_the_terminals_shell_with_the_login_shells_path() {
            let dir = tempfile::tempdir().unwrap();
            let job = Job::Command("printf '%s,' \"it's\" '$HOME' \"$PATH\"; false".into());
            let line = local_line(&job, &after(), Some("/a b:/usr/bin:/bin"), "$ x", false);
            assert_eq!(sh(&line, dir.path(), None), "it's,$HOME,/a b:/usr/bin:/bin,<over>then a shell\n");
            let line = local_line(&job, &["/usr/bin/fish".into(), "-l".into()], None, "$ x", false);
            assert!(line.contains("; /usr/bin/fish -c 'printf ") && line.ends_with("; exec /usr/bin/fish -l"), "{line}");
        }

        #[test]
        fn over_ssh_and_in_wsl_it_runs_by_the_login_shell_there() {
            let dir = tempfile::tempdir().unwrap();
            let there = dir.path().join("it's there");
            std::fs::create_dir(&there).unwrap();
            // Its login shell: runs what follows `-l -c` or `-c`, or says that it is there.
            let login = dir.path().join("login");
            program(&login, "#!/bin/sh\n[ \"$1\" = -c ] && exec /bin/sh -c \"$2\"\n[ \"$2\" = -c ] && exec /bin/sh -c \"$3\"\necho \"login $*\"\n");
            let run = |job: &Job, at: &Path| sh(&remote_command(job, &at.to_string_lossy(), "$ x"), dir.path(), Some(&login));

            let command = Job::Command("basename \"$PWD\"; echo 'it'\\''s'".into());
            assert_eq!(run(&command, &there), "it's there\nit's\n<over>login -l\n");
            std::fs::write(there.join("my build.sh"), "basename \"$0\"\n").unwrap();
            let file = Job::File(file_line("my build.sh", "").unwrap());
            assert_eq!(run(&file, &there), "my build.sh\n<over>login -l\n");
            // The folder is gone: nothing runs, the shell comes all the same.
            assert_eq!(run(&command, &there.join("gone")), "login -l\n");

            let known = |line: String| line.replace(crate::ai::LOGIN_SHELL, "s=$SHELL");
            assert_eq!(sh(&known(wsl_line(&command, None, "$ x", false)), &there, Some(&login)), "it's there\nit's\n<over>login -l\n");
            assert_eq!(sh(&known(wsl_line(&file, None, "$ x", false)), &there, Some(&login)), "my build.sh\n<over>login -l\n");
        }
    }
}
