//! Fetching a page from the web, for the update check: through curl or wget, whichever the system has (desktop
//! distributions ship at least one), so DiffCode carries no TLS stack of its own.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use diffcode_ui::core::lang::l;

/// The program that fetches, when the system has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebTool {
    program: PathBuf,
    wget: bool,
}

impl WebTool {
    /// curl, else wget, from the PATH.
    pub fn find() -> Option<WebTool> {
        let path = std::env::var_os("PATH")?;
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        ["curl", "wget"].into_iter().find_map(|name| {
            let program = dirs.iter().map(|d| d.join(name)).find(|p| is_program(p))?;
            Some(WebTool { program, wget: name == "wget" })
        })
    }

    /// The body of `url`, which must answer 200 with text.
    pub fn get(&self, url: &str) -> Result<String, String> {
        let output = Command::new(&self.program)
            .args(self.arguments(url))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(self.failure(output.status.code(), &String::from_utf8_lossy(&output.stderr)));
        }
        if output.stdout.len() > 4 << 20 {
            return Err("reply too large".into());
        }
        String::from_utf8(output.stdout).map_err(|_| "reply is not text".into())
    }

    fn arguments(&self, url: &str) -> Vec<String> {
        let agent = format!("DiffCode/{}", env!("CARGO_PKG_VERSION"));
        let accept = "Accept: application/vnd.github+json";
        if self.wget {
            ["--quiet", "--tries=1", "--timeout=20", "--max-redirect=5"]
                .map(String::from)
                .into_iter()
                .chain([format!("--header={accept}"), format!("--user-agent={agent}"), "--output-document=-".into(), url.into()])
                .collect()
        } else {
            ["--silent", "--show-error", "--fail", "--location", "--max-time", "20", "--max-filesize", "4194304", "--header", accept, "--user-agent"]
                .map(String::from)
                .into_iter()
                .chain([agent, url.into()])
                .collect()
        }
    }

    /// Why the fetch failed, in a few words: curl says it itself; wget, quiet, only has its exit status.
    fn failure(&self, code: Option<i32>, errors: &str) -> String {
        if !self.wget {
            let text = errors.trim().trim_start_matches("curl: ").trim();
            if !text.is_empty() {
                return text.lines().next().unwrap_or(text).to_string();
            }
        }
        match (self.wget, code) {
            (true, Some(4)) => l("could not connect to the server", "无法连接到服务器"),
            (true, Some(5)) => l("the secure connection failed", "安全连接失败"),
            (true, Some(8)) => l("the server answered with an error", "服务器返回了错误"),
            (_, code) => {
                let name = self.program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let code = code.map_or_else(|| "-".to_string(), |c| c.to_string());
                l(&format!("{name} exited with status {code}"), &format!("{name} 退出，状态码 {code}"))
            }
        }
    }
}

fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_each_tool_for_the_page_alone() {
        let curl = WebTool { program: "/usr/bin/curl".into(), wget: false };
        let args = curl.arguments("https://api.github.com/x");
        assert!(args.contains(&"--fail".to_string()) && args.contains(&"--location".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("https://api.github.com/x"));
        let wget = WebTool { program: "/usr/bin/wget".into(), wget: true };
        let args = wget.arguments("https://api.github.com/x");
        assert!(args.contains(&"--output-document=-".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("https://api.github.com/x"));
    }

    #[test]
    fn failures_read_as_a_short_reason() {
        let curl = WebTool { program: "/usr/bin/curl".into(), wget: false };
        assert_eq!(curl.failure(Some(6), "curl: (6) Could not resolve host: api.github.com\n"), "(6) Could not resolve host: api.github.com");
        assert!(curl.failure(Some(7), "").contains("curl"));
        let wget = WebTool { program: "/usr/bin/wget".into(), wget: true };
        assert_eq!(wget.failure(Some(5), ""), l("the secure connection failed", "安全连接失败"));
        assert!(wget.failure(Some(1), "").contains("wget"));
    }

    #[test]
    fn a_page_comes_back_through_the_tool() {
        // A stand-in for curl that prints a fixed reply, and one that fails.
        let dir = std::env::temp_dir().join(format!("diffcode-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, script: &str| {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.join(name);
            std::fs::write(&p, script).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ok = WebTool { program: make("ok", "#!/bin/sh\nprintf '{\"tag_name\":\"v9.9.9\"}'\n"), wget: false };
        assert_eq!(ok.get("https://example.com").unwrap(), r#"{"tag_name":"v9.9.9"}"#);
        let bad = WebTool { program: make("bad", "#!/bin/sh\necho 'curl: (22) The requested URL returned error: 403' >&2\nexit 22\n"), wget: false };
        assert_eq!(bad.get("https://example.com").unwrap_err(), "(22) The requested URL returned error: 403");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
