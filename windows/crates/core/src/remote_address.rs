//! A remote's address written the other way (#205): an https one for SSH and an SSH one for https, on the hosts that take
//! both with the same path. An address this cannot be said of (a folder, a server of one's own reached by its path, a port
//! of its own) has no other.

use std::path::Path;

use crate::git;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Other {
    pub url: String,
    pub is_ssh: bool,
}

struct Parts {
    host: String,
    path: String,
    is_ssh: bool,
    /// The user git logs in as; None when the address names none.
    user: Option<String>,
}

const AZURE: &str = "dev.azure.com";
const AZURE_SSH: &str = "ssh.dev.azure.com";
const PUBLIC_HOSTS: [&str; 6] = ["github.com", "gitlab.com", "bitbucket.org", "gitee.com", "codeberg.org", AZURE_SSH];

/// The host behind another name of it, which takes SSH where a firewall lets only https through.
fn behind_side_door(host: &str) -> Option<&'static str> {
    match host {
        "ssh.github.com" => Some("github.com"),
        "altssh.gitlab.com" => Some("gitlab.com"),
        "altssh.bitbucket.org" => Some("bitbucket.org"),
        _ => None,
    }
}

/// `resolving`: what the SSH configuration calls a host by its real name (`Host github-work`), asked only where an SSH
/// address becomes an https one.
pub fn other(url: &str, resolving: impl Fn(&str) -> String) -> Option<Other> {
    let parts = parse(url)?;
    let path = &parts.path;
    let names: Vec<&str> = path.split('/').collect();
    let (url, is_ssh) = if parts.is_ssh {
        let host = web_host(&parts.host, resolving);
        if parts.user.as_deref() != Some("git") && !PUBLIC_HOSTS.contains(&host.as_str()) {
            return None;
        }
        let url = match names[..] {
            ["v3", owner, project, repository] if host == AZURE_SSH => format!("https://{AZURE}/{owner}/{project}/_git/{repository}"),
            _ if host == AZURE_SSH => return None,
            _ => format!("https://{host}/{path}"),
        };
        (url, false)
    } else {
        let host = &parts.host;
        let url = match names[..] {
            [owner, project, "_git", repository] if host == AZURE => format!("git@{AZURE_SSH}:v3/{owner}/{project}/{repository}"),
            // A project's first repository goes by the project's name, which its address leaves out.
            [owner, "_git", repository] if host == AZURE => format!("git@{AZURE_SSH}:v3/{owner}/{repository}/{repository}"),
            _ if host == AZURE => return None,
            _ => format!("git@{host}:{path}"),
        };
        (url, true)
    };
    Some(Other { url, is_ssh })
}

/// The host an SSH address names, to be looked up in the SSH configuration; None for any other address.
pub fn ssh_host(url: &str) -> Option<String> {
    parse(url).filter(|p| p.is_ssh).map(|p| p.host)
}

fn web_host(host: &str, resolving: impl Fn(&str) -> String) -> String {
    let named = behind_side_door(host).unwrap_or(host);
    if PUBLIC_HOSTS.contains(&named) {
        return named.to_string();
    }
    let found = resolving(host).to_ascii_lowercase();
    let real = behind_side_door(&found).unwrap_or(&found);
    // `Host github.com-work` is a name for this computer only. One that reads as a real name is kept: what is configured
    // for it may be an address no certificate is made out to.
    let is_alias = !host.contains('.') || host.rsplit('.').next().is_none_or(|last| last.contains('-') && !last.starts_with("xn--"));
    if is_host(real) && (PUBLIC_HOSTS.contains(&real) || is_alias) { real.to_string() } else { host.to_string() }
}

fn parse(url: &str) -> Option<Parts> {
    let text = url.trim();
    let (authority, path, is_ssh) = if let Some((scheme, rest)) = text.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if !["http", "https", "ssh", "git+ssh"].contains(&scheme.as_str()) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        (authority, path, scheme.ends_with("ssh"))
    } else {
        // As scp writes it: [user@]host:path, the path from where the server puts git. One from its root is a server's own.
        let (authority, path) = text.split_once(':')?;
        if authority.contains('/') || path.starts_with('/') {
            return None;
        }
        (authority, path, true)
    };
    let (user, authority) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user.to_string()), host),
        None => (None, authority),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    let host = host.to_lowercase();
    // Another port says nothing of the one the other way in is at.
    let usual = match port {
        None => true,
        Some("22") => is_ssh,
        Some("443") => !is_ssh || behind_side_door(&host).is_some(),
        Some(port) => !is_ssh && port == "80",
    };
    let path = path.trim_end_matches('/').to_string();
    let names: Vec<&str> = path.split('/').collect();
    let refused = names.len() < 2
        || names.iter().any(|n| n.is_empty() || *n == ".." || n.starts_with('~'))
        || path.contains(|c: char| c.is_whitespace() || "?#\\".contains(c));
    // Hosts with other paths for SSH, or none: Bitbucket's own server, Azure's old name, AWS, Google.
    let differs = names[0] == "scm"
        || host.ends_with("visualstudio.com")
        || host.starts_with("git-codecommit.")
        || host == "source.developers.google.com";
    if !usual || !is_host(&host) || refused || differs {
        return None;
    }
    Some(Parts { host, path, is_ssh, user })
}

/// A name (longer than a drive's letter), and nothing a command could take for an option.
fn is_host(text: &str) -> bool {
    text.len() > 1
        && !text.starts_with(['-', '.'])
        && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_'))
}

/// The real name of a host the SSH configuration may have another one for: asked of the `ssh` git itself uses, where the
/// repository is. The name given when there is none, or no telling.
pub fn ssh_host_name(host: &str, dir: &Path) -> String {
    let alias = format!("alias.diffcode-ssh-host=!ssh -G {host}");
    let out = git::run_string(dir, ["-c", alias.as_str(), "diffcode-ssh-host"]).unwrap_or_default();
    configured_host_name(&out).unwrap_or_else(|| host.to_string())
}

/// The `hostname` line of what `ssh -G` prints.
fn configured_host_name(text: &str) -> Option<String> {
    text.lines().find_map(|line| line.strip_prefix("hostname ")).map(|name| name.trim().to_string()).filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(https: &str, ssh: &str) {
        let as_is = |host: &str| host.to_string();
        assert_eq!(other(https, as_is), Some(Other { url: ssh.into(), is_ssh: true }), "{https}");
        assert_eq!(other(ssh, as_is), Some(Other { url: https.into(), is_ssh: false }), "{ssh}");
    }

    /// The same cases as in the Mac app's `RemoteAddressTests`.
    #[test]
    fn an_address_is_written_the_other_way_and_back() {
        there_and_back("https://github.com/owner/repo.git", "git@github.com:owner/repo.git");
        there_and_back("https://gitee.com/owner/repo", "git@gitee.com:owner/repo");
        there_and_back("https://gitlab.example.com/group/sub/repo.git", "git@gitlab.example.com:group/sub/repo.git");
        there_and_back("https://dev.azure.com/owner/My%20Project/_git/repo", "git@ssh.dev.azure.com:v3/owner/My%20Project/repo");

        let to = |url: &str| other(url, |host| host.to_string()).map(|o| o.url);
        // What only one way in needs is left behind: a password, a port, a way around a firewall.
        assert_eq!(to("https://me:secret@GitHub.com:443/owner/repo.git/").as_deref(), Some("git@github.com:owner/repo.git"));
        assert_eq!(to("http://git.example.com/owner/repo.git").as_deref(), Some("git@git.example.com:owner/repo.git"));
        assert_eq!(to("ssh://git@github.com:22/owner/repo.git").as_deref(), Some("https://github.com/owner/repo.git"));
        assert_eq!(to("ssh://git@ssh.github.com:443/owner/repo.git").as_deref(), Some("https://github.com/owner/repo.git"));
        assert_eq!(to("org-12@github.com:owner/repo.git").as_deref(), Some("https://github.com/owner/repo.git"));
        assert_eq!(to("https://dev.azure.com/owner/_git/repo").as_deref(), Some("git@ssh.dev.azure.com:v3/owner/repo/repo"));
    }

    #[test]
    fn an_address_that_may_not_be_the_same_the_other_way_has_none() {
        for url in [
            "", "origin", "/srv/git/repo.git", "../repo.git", "file:///srv/git/repo.git", "C:\\work\\repo", "C:/work/repo", "git://github.com/owner/repo.git",
            "me@server:projects/repo.git", "git@server:/srv/git/repo.git", "git@server:~/git/repo.git", "ssh://git@server/~me/repo.git", "git@github.com:repo.git",
            "https://git.example.com:8443/owner/repo.git", "ssh://git@git.example.com:7999/owner/repo.git", "https://git.example.com/scm/owner/repo.git",
            "https://owner.visualstudio.com/project/_git/repo", "https://git-codecommit.us-east-1.amazonaws.com/v1/repos/repo", "https://dev.azure.com/owner/repo",
            "git@-oProxyCommand=x:owner/repo.git", "git@a b:owner/repo.git", "https://github.com/owner/../repo.git", "https://github.com/owner/repo?x=1",
        ] {
            assert_eq!(other(url, |host| host.to_string()), None, "{url}");
        }
    }

    #[test]
    fn a_name_of_the_ssh_configuration_gives_way_to_the_real_one() {
        let configured = |host: &str| match host {
            "github-work" | "github.com-work" | "work.example" => "github.com".to_string(),
            "proxied" => "ssh.github.com".to_string(),
            "git.example.com" => "10.0.0.5".to_string(),
            host => host.to_string(),
        };
        let to = |url: &str| other(url, configured).unwrap().url;
        for host in ["github-work", "github.com-work", "work.example", "proxied"] {
            assert_eq!(to(&format!("git@{host}:owner/repo.git")), "https://github.com/owner/repo.git", "{host}");
        }
        assert_eq!(to("git@git.example.com:owner/repo.git"), "https://git.example.com/owner/repo.git", "no certificate is for the number");
        assert_eq!(to("git@gitserver:owner/repo.git"), "https://gitserver/owner/repo.git");
        assert_eq!(ssh_host("git@github-work:owner/repo.git").as_deref(), Some("github-work"));
        assert_eq!(ssh_host("https://github.com/owner/repo.git"), None);
        assert_eq!(configured_host_name("user git\nhostname github.com\nport 22\n").as_deref(), Some("github.com"));
        assert_eq!(configured_host_name("ssh: unknown option\n"), None);
    }
}
