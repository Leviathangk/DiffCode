//! What of a diff an AI is not shown (#149): the lines of files that hold keys, those of lock files, and in every other
//! file the tokens, keys and passwords themselves. What reads the diff is told so by the notes left in their place.
//! The Mac's `Withheld` goes by the same rules, and both are tested on the same lines.

use std::ops::Range;

/// Stands for a secret inside a line.
pub const LEFT_OUT: &str = "[left out]";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileKind {
    /// Holds keys or passwords by its name: `.env`, `id_rsa`, `credentials.json`…
    Secret,
    /// Written by a package manager: long, and nothing to read in it.
    Lock,
    /// Values stand without quotes: YAML, properties, shell scripts, dotfiles.
    Settings,
    /// Prose, where only `NAME=value` is one.
    Text,
    Code,
}

/// `diff` (or `git show`'s output) without what an AI has no need to see.
pub fn from_diff(diff: &str) -> String {
    let mut out = String::with_capacity(diff.len());
    let mut kind = FileKind::Text;
    // In a hunk; before the first one of a file its lines are git's own.
    let mut in_hunk = false;
    let mut key = KeyBlock::default();
    // The lines of a file left out whole: how many were added and removed, once there are any.
    let mut whole: Option<(usize, usize)> = None;
    for line in diff.split_inclusive('\n') {
        let first = line.as_bytes().first().copied().unwrap_or(b'\n');
        let ends = line.starts_with("diff --") || (in_hunk && !matches!(first, b' ' | b'+' | b'-' | b'\\' | b'@'));
        if ends {
            close(&mut out, &mut whole, kind);
            key = KeyBlock::default();
            in_hunk = false;
            kind = if line.starts_with("diff --") { kind_of_header(line.trim_end()) } else { FileKind::Text };
            if line.starts_with("diff --") {
                out.push_str(line);
                continue;
            }
        } else if first == b'@' {
            in_hunk = true;
            key = KeyBlock::default();
        }
        if in_hunk && matches!(kind, FileKind::Secret | FileKind::Lock) {
            let counted = whole.get_or_insert((0, 0));
            match first {
                b'+' => counted.0 += 1,
                b'-' => counted.1 += 1,
                _ => {}
            }
            continue;
        }
        let header = !in_hunk && ["index ", "--- ", "+++ ", "similarity ", "rename ", "copy ", "new file ", "deleted file ", "old mode ", "new mode "]
            .iter()
            .any(|h| line.starts_with(h));
        if header {
            out.push_str(line);
        } else {
            push_line(&mut out, line, in_hunk && first != b'@', kind, &mut key);
        }
    }
    close(&mut out, &mut whole, kind);
    out
}

/// Whether anything was left out of a text made by `from_diff`.
pub fn is_marked(text: &str) -> bool {
    text.contains(LEFT_OUT) || text.contains(" left out: ")
}

fn close(out: &mut String, whole: &mut Option<(usize, usize)>, kind: FileKind) {
    let Some((added, removed)) = whole.take() else { return };
    let why = if kind == FileKind::Lock { "a lock file" } else { "the file may hold secrets" };
    out.push_str(&format!("[+{added} -{removed} lines left out: {why}]\n"));
}

// MARK: - Files

/// The kind of the file a `diff --git a/… b/…` (or `diff --cc …`) line is about; its old name counts as well.
fn kind_of_header(header: &str) -> FileKind {
    let rest = header.split_once(' ').and_then(|(_, r)| r.split_once(' ')).map_or("", |(_, r)| r);
    let plain = rest.replace('"', "");
    let names: Vec<&str> = match plain.rfind(" b/") {
        Some(at) => vec![plain[..at].trim_start_matches("a/"), &plain[at + 3..]],
        // Without the prefixes, the same name twice.
        None if plain.len() % 2 == 1 && plain.is_char_boundary(plain.len() / 2) && plain[..plain.len() / 2] == plain[plain.len() / 2 + 1..] => {
            vec![&plain[..plain.len() / 2]]
        }
        None => vec![&plain],
    };
    let kinds: Vec<FileKind> = names.iter().map(|n| kind_of(n)).collect();
    if kinds.contains(&FileKind::Secret) {
        return FileKind::Secret;
    }
    kinds.last().copied().unwrap_or(FileKind::Text)
}

const LOCK_FILES: &[&str] = &[
    "package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml", "bun.lock", "bun.lockb", "deno.lock", "cargo.lock", "go.sum",
    "go.work.sum", "gemfile.lock", "composer.lock", "poetry.lock", "uv.lock", "pipfile.lock", "pdm.lock", "pixi.lock", "podfile.lock",
    "package.resolved", "cartfile.resolved", "pubspec.lock", "packages.lock.json", "gradle.lockfile", "flake.lock", "mix.lock", "conan.lock",
    ".terraform.lock.hcl",
];

const SECRET_NAMES: &[&str] =
    &[".env", ".netrc", "_netrc", ".pgpass", ".htpasswd", ".git-credentials", ".dockercfg", ".pypirc", "kubeconfig", "serviceaccountkey.json"];

const SECRET_ENDINGS: &[&str] = &[".env", ".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".ppk", ".tfstate"];

const SECRET_FOLDERS: &[&str] = &[".ssh", ".aws", ".gnupg", ".kube", ".azure", ".gcloud"];

const TEMPLATE_ENDINGS: &[&str] = &[".example", ".sample", ".template", ".tmpl", ".dist"];

/// Files that hold data, for the names that say what is in them: `credentials.json`, but not `credentials.ts`.
const DATA_ENDINGS: &[&str] = &["", "json", "yml", "yaml", "toml", "ini", "xml", "properties", "txt", "csv", "env", "conf", "cfg", "plist"];

const SETTINGS_ENDINGS: &[&str] = &[
    "yml", "yaml", "properties", "ini", "toml", "conf", "cfg", "cnf", "config", "env", "sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "tf",
    "tfvars", "hcl", "service",
];

fn kind_of(path: &str) -> FileKind {
    let path = path.to_lowercase();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    if LOCK_FILES.contains(&name) {
        return FileKind::Lock;
    }
    // A template shows which values there are, not what they are; what looks like one is still taken out line by line.
    if let Some(ending) = TEMPLATE_ENDINGS.iter().find(|e| name.ends_with(*e)) {
        return match kind_of(&name[..name.len() - ending.len()]) {
            FileKind::Secret => FileKind::Settings,
            other => other,
        };
    }
    let (stem, ending) = match name.rsplit_once('.') {
        Some((stem, ending)) if !stem.is_empty() => (stem, ending),
        _ => (name, ""),
    };
    let private_key = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|k| name.starts_with(k)) && ending != "pub";
    let data = DATA_ENDINGS.contains(&ending);
    let named = ["credentials", "secrets", "secret", "client_secret"].contains(&stem)
        || stem.starts_with("client_secret") && ending == "json"
        || stem.starts_with("service-account") && ending == "json";
    if SECRET_NAMES.contains(&name)
        || name.starts_with(".env.")
        || SECRET_ENDINGS.iter().any(|e| name.ends_with(e))
        || private_key
        || named && data
        || folder.split('/').any(|f| SECRET_FOLDERS.contains(&f))
        || folder.ends_with(".docker") && name == "config.json"
    {
        return FileKind::Secret;
    }
    match ending {
        "md" | "markdown" | "txt" | "rst" | "adoc" => FileKind::Text,
        // Dockerfile, Makefile, .npmrc.
        "" => FileKind::Settings,
        _ if SETTINGS_ENDINGS.contains(&ending) => FileKind::Settings,
        _ => FileKind::Code,
    }
}

// MARK: - Lines

/// Inside a private key: from its BEGIN line to its END line.
#[derive(Default)]
struct KeyBlock {
    open: bool,
    /// Where the lines of nothing but Base64 before this one start in the output: what comes before an END line whose
    /// BEGIN is not in the hunk.
    run: Option<usize>,
}

fn push_line(out: &mut String, line: &str, has_mark: bool, kind: FileKind, key: &mut KeyBlock) {
    let (body, end) = match line.strip_suffix('\n') {
        Some(b) => (b.strip_suffix('\r').unwrap_or(b), &line[b.strip_suffix('\r').unwrap_or(b).len()..]),
        None => (line, ""),
    };
    // The column that says whether the line was added.
    let (mark, text) = if has_mark && !body.is_empty() { body.split_at(1) } else { ("", body) };
    let trimmed = text.trim();
    let leaves = |out: &mut String| {
        out.push_str(mark);
        out.push_str(LEFT_OUT);
        out.push_str(end);
    };
    let begins = text.find("-----BEGIN ").filter(|at| text[*at..].contains("PRIVATE KEY"));
    let ends = text.find("-----END ").filter(|at| text[*at..].contains("PRIVATE KEY"));
    if key.open {
        key.open = ends.is_none();
        if ends.is_none() {
            return leaves(out);
        }
        out.push_str(body);
        out.push_str(end);
        return;
    }
    if let (Some(_), None, Some(start)) = (ends, begins, key.run) {
        let lines = out[start..].matches('\n').count();
        out.truncate(start);
        for _ in 0..lines {
            out.push_str(mark);
            out.push_str(LEFT_OUT);
            out.push('\n');
        }
        key.run = None;
        out.push_str(body);
        out.push_str(end);
        return;
    }
    let base64 = trimmed.len() >= 4 && trimmed.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    if base64 {
        key.run = key.run.or(Some(out.len()));
        // A long line of nothing else is data whatever it is.
        if trimmed.len() >= 60 {
            return leaves(out);
        }
    } else {
        key.run = None;
    }
    if let Some(at) = begins {
        // From here on, or up to the END on the same line, as in a JSON string.
        let header_end = text[at + 11..].find("-----").map_or(text.len(), |e| at + 11 + e + 5);
        match ends.filter(|e| *e >= header_end) {
            Some(e) => {
                out.push_str(&format!("{mark}{}{LEFT_OUT}{}{end}", &text[..header_end], &text[e..]));
            }
            None => {
                key.open = true;
                let note = if text[header_end..].trim().is_empty() { "" } else { LEFT_OUT };
                out.push_str(&format!("{mark}{}{note}{end}", &text[..header_end]));
            }
        }
        return;
    }
    out.push_str(mark);
    let mut at = 0;
    for range in secrets(text, kind) {
        out.push_str(&text[at..range.start]);
        out.push_str(LEFT_OUT);
        at = range.end;
    }
    out.push_str(&text[at..]);
    out.push_str(end);
}

/// Where a line has secrets, in order and apart.
fn secrets(text: &str, kind: FileKind) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // The letter of an escape in a string (`\n`) is no part of the word after it.
        if b[i] == b'\\' {
            i += if matches!(b.get(i + 1), Some(b'n' | b't' | b'r')) { 2 } else { 1 };
            continue;
        }
        if is_word(b[i]) {
            let end = run(b, i, is_word);
            let long = run(b, i, |c| is_word(c) || c == b'.');
            if is_known_token(&text[i..end]) {
                found.push(i..end);
            } else if is_dotted_token(&text[i..long]) {
                found.push(i..long);
                i = long;
                continue;
            } else if text[i..end].eq_ignore_ascii_case("bearer") || text[i..end].eq_ignore_ascii_case("basic") {
                found.extend(authorization(text, end));
            }
            i = end;
            continue;
        }
        match b[i] {
            b':' if text[i..].starts_with("://") => found.extend(url_password(text, i + 3)),
            b':' | b'=' => found.extend(assigned(text, i, kind)),
            b'>' => found.extend(element(text, i)),
            _ => {}
        }
        i += 1;
    }
    found.sort_by_key(|r| (r.start, r.end));
    let mut apart: Vec<Range<usize>> = Vec::new();
    for range in found {
        match apart.last_mut() {
            Some(last) if range.start < last.end => last.end = last.end.max(range.end),
            _ => apart.push(range),
        }
    }
    apart
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// The end of the run of `of` that starts at `from`.
fn run(b: &[u8], from: usize, of: impl Fn(u8) -> bool) -> usize {
    b[from..].iter().position(|c| !of(*c)).map_or(b.len(), |n| from + n)
}

fn has_digit(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_digit())
}

/// The keys of services that mark theirs with how they start, and how much follows at the least.
const PREFIXES: &[(&str, usize)] = &[
    ("ghp_", 36), ("gho_", 36), ("ghu_", 36), ("ghs_", 36), ("ghr_", 36), ("github_pat_", 22), ("glpat-", 20), ("sk-", 20), ("sk_live_", 10),
    ("sk_test_", 10), ("rk_live_", 10), ("rk_test_", 10), ("whsec_", 20), ("xoxa-", 10), ("xoxb-", 10), ("xoxo-", 10), ("xoxp-", 10),
    ("xoxr-", 10), ("xoxs-", 10), ("xapp-", 10), ("AIza", 35), ("GOCSPX-", 20), ("npm_", 36), ("pypi-", 50), ("hf_", 30), ("dop_v1_", 60),
    ("shpat_", 32),
];

fn is_known_token(word: &str) -> bool {
    let upper = |s: &str| s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    let plain = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric());
    // Amazon, Alibaba Cloud and Tencent Cloud.
    if word.len() == 20 && upper(word) && ["AKIA", "ASIA", "AGPA", "AIDA", "AROA", "ANPA"].iter().any(|p| word.starts_with(p)) {
        return true;
    }
    if ["LTAI", "AKID"].iter().any(|p| word.strip_prefix(p).is_some_and(|rest| rest.len() >= 12 && plain(rest))) {
        return true;
    }
    PREFIXES.iter().any(|(prefix, least)| word.strip_prefix(prefix).is_some_and(|rest| rest.len() >= *least && has_digit(rest)))
}

/// A JSON Web Token, or a SendGrid or Google access token: words with dots between.
fn is_dotted_token(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    match parts[0] {
        "SG" => parts.len() >= 3 && parts[1].len() >= 16 && parts[2].len() >= 20,
        "ya29" => parts.len() >= 2 && parts[1].len() >= 20,
        first => first.starts_with("eyJ") && first.len() >= 10 && parts.len() >= 2 && parts[1].len() >= 10,
    }
}

/// What follows `Bearer` or `Basic`, which end at `from`.
fn authorization(text: &str, from: usize) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let start = run(b, from, |c| c == b' ');
    let end = run(b, start, |c| is_word(c) || matches!(c, b'.' | b'~' | b'+' | b'/' | b'='));
    let value = &text[start..end];
    let sure = has_digit(value) || text[..from].to_ascii_lowercase().contains("authorization");
    (start > from && value.len() >= 16 && sure && !is_placeholder(value)).then_some(start..end)
}

/// The password of `user:password@host` after a `://`, which ends at `from`.
fn url_password(text: &str, from: usize) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let end = run(b, from, |c| !c.is_ascii_whitespace() && !matches!(c, b'/' | b'"' | b'\'' | b'`' | b'<' | b'>'));
    let at = from + text[from..end].rfind('@')?;
    let start = from + text[from..at].find(':')? + 1;
    (start < at && !is_placeholder(&text[start..at])).then_some(start..at)
}

/// Names of what is secret, as the end of a name without its `_`, `-` and `.`.
const SECRET_WORDS: &[&str] = &[
    "password", "passwd", "pwd", "passphrase", "secret", "token", "apikey", "accesskey", "secretkey", "privatekey", "authkey", "encryptionkey",
    "signingkey", "sessionkey", "masterkey", "accountkey", "sharedkey", "appkey", "secretaccesskey",
];

fn bare_name(name: &str) -> String {
    let plain: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    plain.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase()
}

fn names_a_secret(name: &str) -> bool {
    let bare = bare_name(name);
    SECRET_WORDS.iter().any(|w| bare.ends_with(w))
}

/// Something in the place of a secret: `your-api-key`, `xxxx`, `${TOKEN}`, `<password>`, or the word itself.
fn is_placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let first = value.bytes().next();
    if first.is_some_and(|f| matches!(f, b'$' | b'%' | b'<' | b'{' | b'*')) || value.bytes().all(|b| Some(b) == first) {
        return true;
    }
    if ["xxx", "***", "...", "example", "placeholder", "changeme", "change-me", "change_me", "dummy", "${", "{{", "#{", "$(", "your-", "your_"]
        .iter()
        .any(|p| lower.contains(p))
    {
        return true;
    }
    if ["op://", "vault:", "env:", "file:"].iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    let bare = bare_name(value);
    SECRET_WORDS.contains(&bare.as_str()) || bare.starts_with("your") && names_a_secret(&bare)
}

/// The name that ends right before `at` (spaces and a closing quote between), and where it starts.
fn name_before(text: &str, at: usize) -> Range<usize> {
    let b = text.as_bytes();
    let mut end = at;
    while end > 0 && b[end - 1] == b' ' {
        end -= 1;
    }
    if end > 0 && matches!(b[end - 1], b'"' | b'\'' | b'`') {
        end -= 1;
        if end > 0 && b[end - 1] == b'\\' {
            end -= 1;
        }
    }
    let mut start = end;
    while start > 0 && (is_word(b[start - 1]) || b[start - 1] == b'.') {
        start -= 1;
    }
    start..end
}

/// The value given to a name of a secret by the `:` or `=` at `at`.
fn assigned(text: &str, at: usize, kind: FileKind) -> Option<Range<usize>> {
    let b = text.as_bytes();
    // `==`, `=>`, `:=`: looked at once, from the first.
    if at > 0 && matches!(b[at - 1], b'=' | b':' | b'!') {
        return None;
    }
    let mut name = name_before(text, at);
    if !names_a_secret(&text[name.clone()]) {
        name = other_name(text, at, name)?;
    }
    let from = run(b, at, |c| matches!(c, b':' | b'=' | b'>'));
    let mut start = run(b, from, |c| c == b' ');
    // r"…", b"…", @"…"
    if start + 1 < b.len() && matches!(b[start], b'r' | b'b' | b'f' | b'u' | b'@') && matches!(b[start + 1], b'"' | b'\'') {
        start += 1;
    }
    if b.get(start) == Some(&b'\\') {
        start += 1;
    }
    match b.get(start) {
        Some(&quote @ (b'"' | b'\'' | b'`')) => {
            let start = start + 1;
            let mut end = start;
            while end < b.len() && b[end] != quote {
                end += if b[end] == b'\\' && b.get(end + 1) != Some(&quote) { 2 } else { 1 };
            }
            let mut end = end.min(b.len());
            // The quote of a string in a string.
            if end > start && end < b.len() && b[end - 1] == b'\\' {
                end -= 1;
            }
            let value = text.get(start..end)?;
            let is_word = value.bytes().all(|c| c.is_ascii_graphic());
            (value.len() >= 4 && is_word && !is_placeholder(value)).then_some(start..end)
        }
        Some(_) => {
            // In code a value without quotes is an expression, but for `;Password=…;` and `?token=…` inside a string.
            let before = name.start.checked_sub(1).map(|i| b[i]);
            let inside = matches!(before, Some(b';' | b'?' | b'&'));
            let stands = match kind {
                FileKind::Settings => true,
                FileKind::Text => b[at] == b'=',
                _ => false,
            };
            (inside || stands).then(|| bare_value(text, start, &text[name])).flatten()
        }
        None => None,
    }
}

/// Where the name is not right before the `=`: `password: String = `, `password string = `, `name="password" value=`.
fn other_name(text: &str, at: usize, near: Range<usize>) -> Option<Range<usize>> {
    let b = text.as_bytes();
    if b[at] != b'=' || near.is_empty() {
        return None;
    }
    if text[near.clone()].eq_ignore_ascii_case("value") {
        let mut from = near.start.saturating_sub(200);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        let before = &text[from..near.start];
        let named = before.rfind("name=").max(before.rfind("key="))?;
        let quoted = before[named..].split(['"', '\'']).nth(1)?;
        return names_a_secret(quoted).then_some(near);
    }
    // Over a type, with `&`, `?` or `[]` on it.
    let mut end = near.start;
    while end > 0 && matches!(b[end - 1], b'&' | b'?' | b'[' | b']' | b'<' | b'>' | b'*') {
        end -= 1;
    }
    let spaced = end > 0 && b[end - 1] == b' ';
    while end > 0 && b[end - 1] == b' ' {
        end -= 1;
    }
    if end > 0 && b[end - 1] == b':' {
        end -= 1;
    } else if !spaced {
        return None;
    }
    let name = name_before(text, end);
    names_a_secret(&text[name.clone()]).then_some(name)
}

/// A value without quotes, unless it is a reference, a switch, a permission or a small number.
fn bare_value(text: &str, start: usize, name: &str) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let end = run(b, start, |c| c.is_ascii_graphic() && !matches!(c, b'"' | b'\'' | b'`' | b',' | b';' | b'&' | b'#' | b')' | b'}' | b']' | b'<' | b'\\'));
    let value = &text[start..end];
    let lower = value.to_ascii_lowercase();
    if value.len() < 4 || is_placeholder(value) || matches!(value.as_bytes()[0], b'!' | b'|' | b'>' | b'(' | b'[' | b'@') {
        return None;
    }
    if ["true", "false", "null", "none", "read", "write"].contains(&lower.as_str()) || value.len() < 6 && value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // The shell's own folder, and files that hold a secret.
    if value.starts_with("./") || value.starts_with("~/") || value.starts_with('/') && value[1..].contains('/') && bare_name(name).ends_with("pwd") {
        return None;
    }
    // A call or a property, where a script is code.
    if value.contains('(') {
        return None;
    }
    Some(start..end)
}

/// What an element of a secret's name holds, `<password>…</password>`; its first tag ends at `at`.
fn element(text: &str, at: usize) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let name = name_before(text, at);
    if name.is_empty() || name.end != at || name.start == 0 || b[name.start - 1] != b'<' || !names_a_secret(&text[name.clone()]) {
        return None;
    }
    let close = at + 1 + text[at + 1..].find("</")?;
    bare_value(text, at + 1, &text[name]).filter(|r| r.end == close)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put together here, so that no line of this file looks like a key to what scans the repository.
    fn key(prefix: &str, rest: &str) -> String {
        format!("{prefix}{rest}")
    }

    fn line(file: &str, text: &str) -> String {
        let diff = format!("diff --git a/{file} b/{file}\nindex 1111111..2222222 100644\n--- a/{file}\n+++ b/{file}\n@@ -1 +1,2 @@\n+{text}\n");
        let out = from_diff(&diff);
        out.strip_prefix(&diff[..diff.len() - text.len() - 1]).unwrap_or(&out).trim_end_matches('\n').to_string()
    }

    /// `<…>` around what is left out.
    fn check(file: &str, marked: &str) {
        let given = marked.replace(['«', '»'], "");
        let mut wanted = String::new();
        let mut rest = marked;
        while let Some(at) = rest.find('«') {
            wanted.push_str(&rest[..at]);
            wanted.push_str(LEFT_OUT);
            rest = &rest[rest.find('»').unwrap() + '»'.len_utf8()..];
        }
        wanted.push_str(rest);
        assert_eq!(line(file, &given), wanted, "{file}: {given}");
    }

    const RANDOM: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8s9T0";

    #[test]
    fn tokens_are_known_by_how_they_start() {
        for (prefix, rest) in [
            ("ghp_", RANDOM), ("github_pat_", RANDOM), ("glpat-", RANDOM), ("sk-", RANDOM), ("sk-ant-api03-", RANDOM), ("sk_live_", RANDOM),
            ("xoxb-", "123456789012-abcdefABCDEF"), ("AIza", RANDOM), ("GOCSPX-", RANDOM), ("npm_", RANDOM), ("hf_", RANDOM),
            ("AKIA", "ABCDEFGH23456789"), ("LTAI", "5tAbCdEfGhIjKlMn"), ("AKID", "z8krbsJ5yKBZQpn74WFkmLPx3"),
        ] {
            let token = key(prefix, rest);
            check("src/app.js", &format!("call(\"«{token}»\")"));
            check("notes.md", &format!("use «{token}», then"));
        }
        let jwt = format!("eyJhbGciOiJIUzI1NiJ9.{}.{}", "eyJzdWIiOiIxMjM0In0", RANDOM);
        check("src/app.js", &format!("send(\"«{jwt}»\")"));
        check("src/app.js", &format!("send(\"line\\n«{}»\")", key("ghp_", RANDOM)));
        // Words that only start alike.
        for plain in ["task-list-item-with-a-long-name-2", "npm_config_registry", "sk-loading-indicator-wrapper", "AKIA", "ghp_short1", "eyJust.a.name"] {
            check("src/app.js", &format!("call(\"{plain}\")"));
        }
    }

    #[test]
    fn headers_and_addresses_lose_their_password() {
        check("a.go", "req.Header.Set(\"Authorization\", \"Bearer «abcdefghijklmnop123»\")");
        check("a.go", "\"Authorization: Basic «dXNlcjpwYXNzd29yZA==»\"");
        check("a.md", "Basic understanding-of-everything is enough");
        check("a.py", "db = connect(\"postgres://admin:«hunter22»@db.example.com/shop\")");
        check("a.py", "db = connect(\"postgres://admin:${PASSWORD}@db.example.com/shop\")");
        check("a.md", "See https://example.com:8080/a@b and git@github.com:me/repo.git");
        check("a.js", "get(`https://api.example.com/v1?token=«9f8e7d6c5b»&page=2`)");
        check("a.cs", "\"Server=db;User Id=sa;Password=«Str0ngPass»;\"");
    }

    #[test]
    fn values_given_to_a_secrets_name_are_left_out() {
        for text in [
            "const apiKey = \"«9f8e7d6c5b4a»\";", "password: '«hunter22»',", "\"client_secret\": \"«9f8e7d6c5b4a»\",", "DB_PASSWORD := \"«hunter22»\"",
            "let password: String = \"«hunter22»\"", "const token string = \"«9f8e7d6c5b4a»\"", "let secret: &str = \"«9f8e7d6c5b4a»\";",
            "body = \"{\\\"password\\\":\\\"«hunter22»\\\"}\"", "<password>«hunter22»</password>", "<add key=\"ApiKey\" value=\"«9f8e7d6c5b4a»\" />",
            "if (token == \"«9f8e7d6c5b4a»\") {", "password1 = b\"«hunter22»\"",
        ] {
            check("src/app.ts", text);
        }
        // Code, labels, names and stand-ins stay: they say what the change is.
        for text in [
            "const token = getToken(user1);", "password = os.Getenv(\"DB_PASSWORD\")", "token: string;", "\"password\": \"密码\",",
            "placeholder: \"password\"", "password: \"Enter your password\"", "apiKey: \"your-api-key\"", "secret = \"xxxxxxxx\"",
            "token = \"${TOKEN}\"", "password = \"<password>\"", "max_tokens = \"4096\"", "credentials: \"include\"", "tokenizer = \"cl100k\"",
            "password = process.env.PASSWORD1", "secretName: \"tls-cert1\"", "Label(\"Password:\")", "password = \"\"",
        ] {
            check("src/app.ts", text);
        }
    }

    #[test]
    fn settings_have_values_without_quotes() {
        for file in ["config/app.yml", "app.properties", "deploy.sh", "Dockerfile", ".npmrc", ".env.example"] {
            check(file, "DB_PASSWORD=«hunter22»");
            check(file, "api.token: «9f8e7d6c5b4a»");
            for text in ["password: ${DB_PASSWORD}", "password: {{ .Values.password }}", "token: true", "id-token: write", "PASSWORD=", "PWD=/home/me/work", "token_ttl: 3600"] {
                check(file, text);
            }
        }
        check(".npmrc", "//registry.npmjs.org/:_authToken=«9f8e7d6c5b4a»");
        check("readme.md", "Run with API_KEY=«9f8e7d6c5b4a» set");
        check("readme.md", "The token: required to sign in");
    }

    #[test]
    fn private_keys_are_left_out_line_by_line() {
        let begin = key("-----BEGIN RSA PRIVATE", " KEY-----");
        let end = key("-----END RSA PRIVATE", " KEY-----");
        let long = "MIIEowIBAAKCAQEA".repeat(4);
        let diff = |lines: &[&str]| format!("diff --git a/a.txt b/a.txt\n@@ -1 +1,9 @@\n{}\n", lines.join("\n"));
        let given = diff(&["+before", &format!("+{begin}"), &format!("+{long}"), "+c2hvcnQ=", &format!("+{end}"), "+after1"]);
        assert_eq!(from_diff(&given), diff(&["+before", &format!("+{begin}"), "+[left out]", "+[left out]", &format!("+{end}"), "+after1"]));
        // Only the end of one in the hunk.
        let given = diff(&[" c2hvcnQ1", "-c2hvcnQ=", &format!(" {end}"), "+after"]);
        assert_eq!(from_diff(&given), diff(&[" [left out]", " [left out]", &format!(" {end}"), "+after"]));
        // A key that starts in one hunk does not swallow the next.
        let given = diff(&[&format!("+{begin}"), "+c2hvcnQ=", "@@ -9 +9 @@", "+after"]);
        assert_eq!(from_diff(&given), diff(&[&format!("+{begin}"), "+[left out]", "@@ -9 +9 @@", "+after"]));
        check("a.json", &format!("\"key\": \"{begin}«\\nMIIE\\n»{end}\\n\""));
    }

    #[test]
    fn files_that_hold_secrets_and_lock_files_keep_only_their_names() {
        for (path, kind) in [
            (".env", FileKind::Secret), ("app/.env.production", FileKind::Secret), ("certs/server.pem", FileKind::Secret), ("deploy/id_rsa", FileKind::Secret),
            ("id_ed25519.pub", FileKind::Code), ("home/.ssh/config", FileKind::Secret), (".aws/credentials", FileKind::Secret),
            ("config/credentials.json", FileKind::Secret), ("src/credentials.ts", FileKind::Code), ("secrets.yaml", FileKind::Secret),
            (".env.example", FileKind::Settings), ("secrets.yaml.sample", FileKind::Settings), ("package-lock.json", FileKind::Lock),
            ("a/Cargo.lock", FileKind::Lock), ("src/main.rs", FileKind::Code), ("README.md", FileKind::Text), ("Makefile", FileKind::Settings),
        ] {
            assert_eq!(kind_of(path), kind, "{path}");
        }
        let section = |a: &str, b: &str, body: &str| format!("diff --git a/{a} b/{b}\nindex 1111111..2222222 100644\n--- a/{a}\n+++ b/{b}\n{body}");
        let body = "@@ -1,2 +1,3 @@\n context\n-old=1\n+new=2\n+more=3\n";
        let diff = section(".env", ".env", body) + &section("a.txt", "a.txt", "@@ -1 +1 @@\n-x\n+y\n") + &section("go.sum", "go.sum", body);
        let secret = "[+2 -1 lines left out: the file may hold secrets]\n";
        let wanted = section(".env", ".env", secret)
            + &section("a.txt", "a.txt", "@@ -1 +1 @@\n-x\n+y\n")
            + &section("go.sum", "go.sum", "[+2 -1 lines left out: a lock file]\n");
        assert_eq!(from_diff(&diff), wanted);
        assert!(is_marked(&wanted) && !is_marked(&section("a.txt", "a.txt", body)));
        // Renamed away from such a name: its lines are still the old file's.
        assert_eq!(from_diff(&section(".env", "settings.txt", body)), section(".env", "settings.txt", secret));
        // A name git quotes, and one with a space.
        let quoted = "diff --git \"a/\\346\\226\\207/.env\" \"b/\\346\\226\\207/.env\"\n@@ -1 +1 @@\n-a\n+b\n";
        assert!(from_diff(quoted).ends_with("[+1 -1 lines left out: the file may hold secrets]\n"));
        assert!(from_diff(&section("my app/.env", "my app/.env", body)).ends_with(secret));
    }

    /// `git show` of a commit, and the diffs of several repositories one after the other.
    #[test]
    fn what_is_around_the_files_stays() {
        let token = key("ghp_", RANDOM);
        let shown = format!("commit 1234567\nAuthor: Test Author <test@example.com>\n\n    Rotate {token}\n\n .env | 2 +-\n\ndiff --git a/.env b/.env\n@@ -1 +1 @@\n-A=1\n+A=2\n");
        assert_eq!(
            from_diff(&shown),
            "commit 1234567\nAuthor: Test Author <test@example.com>\n\n    Rotate [left out]\n\n .env | 2 +-\n\ndiff --git a/.env b/.env\n[+1 -1 lines left out: the file may hold secrets]\n"
        );
        let two = "Repository api:\n\ndiff --git a/.env b/.env\n@@ -1 +1 @@\n-A=1\n+A=2\n\nRepository web:\n\ndiff --git a/a.js b/a.js\n@@ -1 +1 @@\n-x\n+y\n";
        assert_eq!(from_diff(two), two.replace("@@ -1 +1 @@\n-A=1\n+A=2\n", "[+1 -1 lines left out: the file may hold secrets]\n"));
        assert_eq!(from_diff(""), "");
    }
}
