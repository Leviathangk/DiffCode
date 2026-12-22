//! What a terminal runs for a project's script, or for a script file beside whose first line ▶ was clicked (#121): the
//! command, and then a shell in its place, so the tab stays usable.

use crate::ai::sh_quote;
use crate::ssh;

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
/// and told that the job is over. `on_windows`: the terminal is on a Windows computer.
fn line(job: &str, then: &str, on_windows: bool) -> String {
    let over = over_sh(on_windows);
    format!("t=$(stty -g 2>/dev/null); stty susp undef 2>/dev/null; set -m; trap : INT; {job}; trap - INT; set +m; stty \"$t\" 2>/dev/null; {over}exec {then}")
}

/// Prints `text` dimmed, for `sh`: what is about to run.
pub fn banner_sh(text: &str) -> String {
    format!("printf '\\033[2m%s\\033[0m\\n\\n' {}; ", sh_quote(text))
}

/// What runs: a command as typed in the script's editor, or the line `file_line` made for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Command(String),
    File(String),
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
/// what works at its prompt works here, with the login shell's `path` when it is known; the same shell comes after.
pub fn local_line(job: &Job, shell: &[String], path: Option<&str>, banner: &str) -> String {
    let reader = shell.first().filter(|p| takes_commands(p)).map_or("/bin/sh", |p| p.as_str());
    let then = shell.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" ");
    format!("{}{}{}", banner_sh(banner), export_path(path), line(&job.read_by(&sh_quote(reader)), &then, false))
}

/// `sh`'s line inside a WSL distro, with the login shell of its user.
pub fn wsl_line(job: &Job, path: Option<&str>, banner: &str) -> String {
    format!("{}{}{}; {}", banner_sh(banner), export_path(path), crate::ai::LOGIN_SHELL, line(&job.read_by("\"$s\""), "\"$s\" -l", true))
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
        line(&job, "\"$s\" -l", cfg!(windows))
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

/// `text` as one word of PowerShell.
pub fn powershell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// `text` as one argument on the command prompt's line. No quote can be inside: Windows has none in names.
pub fn cmd_quote(text: &str) -> String {
    format!("\"{}\"", text.replace('"', ""))
}

/// What PowerShell runs after `-NoExit -Command`: `banner` dimmed, then the command as typed, and on a line of its own, in
/// case the command ends in a comment, the word that it is over, which a prompt with a title of its own waits for (see
/// `over_sh`). Ctrl+C ends all of it at once, without that word.
pub fn powershell_line(command: &str, banner: &str) -> String {
    let banner = powershell_quote(banner);
    format!("Write-Host -ForegroundColor DarkGray {banner}; Write-Host; {command}\n$Host.UI.RawUI.WindowTitle = {}; Start-Sleep -Milliseconds 100", powershell_quote(OVER_TITLE))
}

/// What `cmd.exe /d /s /k` runs: `banner` dimmed, the command as typed, the word that it is over, then the shell `then`
/// (already quoted) when it is not cmd itself.
pub fn cmd_line(command: &str, then: Option<&str>, banner: &str) -> String {
    let then = then.map(|t| format!(" & {t}")).unwrap_or_default();
    format!("\"{}{command} & title {OVER_TITLE}{then}\"", crate::ai::banner_cmd(banner))
}

/// What a bash on Windows runs after `--login -c`: `banner` dimmed, the command as typed, in a shell of its own so that an
/// `exit` in it ends only that, the word that it is over, then the bash again (its words) as a terminal has it.
pub fn bash_line(command: &str, then: &[String], banner: &str) -> String {
    let then = then.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" ");
    format!("{}trap : INT; (eval {}); trap - INT; {}exec {then}", banner_sh(banner), sh_quote(command), over_sh(true))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(powershell_line("npm run dev # it", "$ it's"), "Write-Host -ForegroundColor DarkGray '$ it''s'; Write-Host; npm run dev # it\n$Host.UI.RawUI.WindowTitle = 'DiffCode: the script is over'; Start-Sleep -Milliseconds 100");
        assert_eq!(
            cmd_line("npm run dev", Some("\"C:\\a b\\nu.exe\""), "$ a & b"),
            "\"echo \x1b[2m$ a ^& b\x1b[0m& echo.& npm run dev & title DiffCode: the script is over & \"C:\\a b\\nu.exe\"\""
        );
        assert!(cmd_line("call \".\\my build.bat\"", None, "x").ends_with("& echo.& call \".\\my build.bat\" & title DiffCode: the script is over\""));
        let bash = ["C:\\Program Files\\Git\\bin\\bash.exe".to_string(), "--login".into(), "-i".into()];
        assert!(bash_line("echo 'a b'", &bash, "x")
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
            let line = local_line(&job, &after(), None, "$ x");
            let said = format!("./{name}|ran|<over>then a shell\n");
            assert_eq!(sh(&line, dir.path(), None), said, "not a program itself: through its interpreter");
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(sh(&line, dir.path(), None), said);
        }

        #[test]
        fn a_command_is_read_by_the_terminals_shell_with_the_login_shells_path() {
            let dir = tempfile::tempdir().unwrap();
            let job = Job::Command("printf '%s,' \"it's\" '$HOME' \"$PATH\"; false".into());
            let line = local_line(&job, &after(), Some("/a b:/usr/bin:/bin"), "$ x");
            assert_eq!(sh(&line, dir.path(), None), "it's,$HOME,/a b:/usr/bin:/bin,<over>then a shell\n");
            let line = local_line(&job, &["/usr/bin/fish".into(), "-l".into()], None, "$ x");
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
            assert_eq!(sh(&known(wsl_line(&command, None, "$ x")), &there, Some(&login)), "it's there\nit's\n<over>login -l\n");
            assert_eq!(sh(&known(wsl_line(&file, None, "$ x")), &there, Some(&login)), "my build.sh\n<over>login -l\n");
        }
    }
}
