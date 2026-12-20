//! A service with an OpenAI-compatible API writing commit messages (#123): DeepSeek, Kimi, Qwen, OpenRouter, Ollama on
//! this computer… The user gives its address, a model and a key; a click on ✨ sends it the prompt the AI command would
//! get, and nothing else is ever sent. The key is kept by the system (see `KeyStore`), never in settings.ini.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use crate::core::ai::RunError;
use crate::core::git::CancelToken;
use crate::core::lang::l;
use crate::core::lf;
use crate::theme_file::{json_string, Json};

/// The service the user set up: its base address, as its documentation gives it, and the model to ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: String,
    pub model: String,
}

impl Endpoint {
    /// The service's host, for the interface: "api.deepseek.com".
    pub fn host(&self) -> String {
        chat_url(&self.address).map_or_else(|_| self.address.clone(), |u| u.host)
    }

    /// Which service a saved key belongs to: a key is only ever sent to the address it was typed for.
    pub fn account(&self) -> Result<String, String> {
        chat_url(&self.address).map(|u| u.origin())
    }
}

/// A key as the user typed it. It does not print: `{:?}` shows dots.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// None for an empty one.
    pub fn new(text: &str) -> Option<ApiKey> {
        let text = text.trim();
        (!text.is_empty()).then(|| ApiKey(text.to_string()))
    }

    /// The key itself, for the request and the system's store only.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Why `text` cannot be a key: it goes on one line of the request, so it is visible ASCII without spaces.
    pub fn problem(text: &str) -> Option<String> {
        let fine = text.trim().chars().all(|c| c.is_ascii_graphic());
        (!fine).then(|| l("A key has no spaces and only plain letters, digits and signs", "密钥里不能有空格或中文等字符"))
    }
}

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(•••)")
    }
}

/// Where the key was put.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPlace {
    /// Windows' Credential Manager, or the desktop's keyring on Linux.
    System,
    /// A file only the user can read, where Linux has no keyring.
    File,
}

/// Keeps the key, in the system's own store. Keys are told apart by `Endpoint::account`. Any of these can wait for the
/// user (a keyring to unlock), so they run off the interface's thread.
pub trait KeyStore: Send + Sync {
    fn read(&self, account: &str) -> Result<Option<ApiKey>, String>;
    fn save(&self, account: &str, key: &ApiKey) -> Result<KeyPlace, String>;
    /// Nothing to delete is fine.
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// Keys kept for as long as the app runs: for tests, and where a platform has no store.
#[derive(Default)]
pub struct MemoryKeys(std::sync::Mutex<std::collections::HashMap<String, ApiKey>>);

impl KeyStore for MemoryKeys {
    fn read(&self, account: &str) -> Result<Option<ApiKey>, String> {
        Ok(self.0.lock().unwrap_or_else(|e| e.into_inner()).get(account).cloned())
    }
    fn save(&self, account: &str, key: &ApiKey) -> Result<KeyPlace, String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).insert(account.to_string(), key.clone());
        Ok(KeyPlace::System)
    }
    fn delete(&self, account: &str) -> Result<(), String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(account);
        Ok(())
    }
}

/// An address taken apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatUrl {
    pub secure: bool,
    /// Without the brackets of an IPv6 address.
    pub host: String,
    pub port: Option<u16>,
    /// Ends in `/chat/completions`.
    pub path: String,
}

impl ChatUrl {
    /// `https://api.deepseek.com`, with the port when it is not the usual one.
    pub fn origin(&self) -> String {
        let scheme = if self.secure { "https" } else { "http" };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        match self.port {
            Some(port) if port != self.usual_port() => format!("{scheme}://{host}:{port}"),
            _ => format!("{scheme}://{host}"),
        }
    }

    fn usual_port(&self) -> u16 {
        if self.secure {
            443
        } else {
            80
        }
    }

    pub fn port(&self) -> u16 {
        self.port.unwrap_or(self.usual_port())
    }

    pub fn text(&self) -> String {
        self.origin() + &self.path
    }

    /// A service on this computer, reached without any proxy.
    pub fn is_loopback(&self) -> bool {
        self.host == "localhost"
            || self.host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
            || self.host.parse::<Ipv6Addr>().is_ok_and(|ip| ip.is_loopback())
    }
}

/// Whether `host` is this computer or one on the local network, where a connection may go unencrypted.
fn is_local(host: &str) -> bool {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return ip.is_loopback() || ip.is_private() || ip.is_link_local();
    }
    if let Ok(ip) = host.parse::<Ipv6Addr>() {
        // fc00::/7 and fe80::/10: the private and the link-local ones.
        return ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80;
    }
    host.ends_with(".local") || (!host.contains('.') && host.chars().any(|c| c.is_ascii_alphabetic()))
}

/// The address a request goes to, from the base address a provider documents (`https://api.deepseek.com`,
/// `https://api.moonshot.cn/v1`, `http://localhost:11434/v1/`) or the whole one, ending in `/chat/completions`. Without
/// a scheme it is https, or http on the local network; http anywhere else is refused, for the key and the code would
/// travel in the open.
pub fn chat_url(address: &str) -> Result<ChatUrl, String> {
    let invalid = || l("This is not a web address", "这不是一个网址");
    let address = address.trim();
    let (scheme, rest) = match address.split_once("://") {
        Some((scheme, rest)) => (Some(scheme.to_ascii_lowercase()), rest),
        None => (None, address),
    };
    if !address.chars().all(|c| c.is_ascii_graphic() && !"\"'<>\\`{}|^".contains(c)) {
        return Err(invalid());
    }
    if rest.contains(['?', '#', '@']) {
        // Settings keep the address as it is, so a key must not hide in it.
        return Err(l("Leave out the part from ?, # or @: the key has a field of its own", "去掉 ?、#、@ 这类部分，密钥填在下面单独的一栏里"));
    }
    let (authority, path) = rest.find('/').map_or((rest, ""), |slash| rest.split_at(slash));
    let (host, port) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (host, after) = inner.split_once(']').ok_or_else(invalid)?;
            host.parse::<Ipv6Addr>().map_err(|_| invalid())?;
            let port = if after.is_empty() { None } else { Some(after.strip_prefix(':').ok_or_else(invalid)?) };
            (host, port)
        }
        None => {
            let (host, port) = authority.split_once(':').map_or((authority, None), |(host, port)| (host, Some(port)));
            let label = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            if !host.split('.').all(label) {
                return Err(invalid());
            }
            (host, port)
        }
    };
    let port = match port {
        Some(text) if text.chars().all(|c| c.is_ascii_digit()) => Some(text.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(invalid)?),
        Some(_) => return Err(invalid()),
        None => None,
    };
    let host = host.to_ascii_lowercase();
    let local = is_local(&host);
    let secure = match scheme.as_deref() {
        Some("https") => true,
        Some("http") if local => false,
        Some("http") => {
            return Err(l("Use https://: http is only for this computer and the local network", "请用 https://：http 只能用于本机和局域网"));
        }
        Some(_) => return Err(invalid()),
        None => !local,
    };
    let base = path.trim_end_matches('/');
    let path = if base.ends_with("/chat/completions") { base.to_string() } else { format!("{base}/chat/completions") };
    Ok(ChatUrl { secure, host, port, path })
}

/// The request's body: the prompt as the one message, answered in one piece. Nothing else is asked for, since some
/// services refuse what they do not know.
pub fn body(model: &str, prompt: &str) -> Vec<u8> {
    format!(
        "{{\"model\":{},\"messages\":[{{\"role\":\"user\",\"content\":{}}}],\"stream\":false}}",
        json_string(model),
        json_string(prompt)
    )
    .into_bytes()
}

/// How long an answer may take: a model that thinks first, or one on this computer, can need minutes.
pub const ANSWER_SECONDS: u32 = 300;
pub const CONNECT_SECONDS: u32 = 20;
/// The most of an answer that is read.
pub const ANSWER_LIMIT: usize = 4 << 20;

/// What a platform sends for us.
pub struct PostRequest {
    pub url: ChatUrl,
    /// For the `Authorization` header.
    pub key: Option<ApiKey>,
    /// JSON.
    pub body: Vec<u8>,
}

/// Why no answer came.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PostError {
    Cancelled,
    /// No such host.
    Host,
    /// Nothing answers there, or there is no network.
    Connect,
    Timeout,
    /// The secure connection failed: a wrong certificate, or no TLS there.
    Secure,
    /// In the platform's words.
    Other(String),
}

/// Sends a POST and returns the answer's status and body, whatever the status. It goes through the system's proxy
/// (straight there for this computer), does not follow a redirect, which could take the key elsewhere, keeps the key
/// out of other programs' sight (no argument of a program, no file), and stops soon after the token is cancelled.
pub type HttpPost = Arc<dyn Fn(&PostRequest, &CancelToken) -> Result<(u16, Vec<u8>), PostError> + Send + Sync>;

/// Asks the service to answer `prompt`, and returns its text.
pub fn ask(endpoint: &Endpoint, key: Option<ApiKey>, prompt: &str, post: &HttpPost, cancel: &CancelToken) -> Result<String, RunError> {
    let url = chat_url(&endpoint.address).map_err(|message| RunError::Failed { message, output: String::new() })?;
    let host = url.host.clone();
    let request = PostRequest { url, key, body: body(&endpoint.model, prompt) };
    let result = post(&request, cancel);
    if cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    match result {
        Ok((status, body)) => read_answer(endpoint, request.key.as_ref(), status, &body),
        Err(error) => Err(not_reached(&host, request.url.is_loopback(), request.key.as_ref(), error)),
    }
}

/// `text` without the key, should a service or a program repeat it.
fn without_key(text: &str, key: Option<&ApiKey>) -> String {
    key.map_or_else(|| text.to_string(), |k| text.replace(k.expose(), "•••"))
}

fn not_reached(host: &str, loopback: bool, key: Option<&ApiKey>, error: PostError) -> RunError {
    let mut output = String::new();
    let message = match error {
        PostError::Cancelled => return RunError::Cancelled,
        PostError::Host => lf!("“{host}” could not be found. Check the address and the network.", "找不到“{host}”。请检查地址和网络。"),
        PostError::Connect if loopback => {
            lf!("Nothing answers at “{host}”. Is the service running?", "“{host}”上没有服务在响应。它启动了吗？")
        }
        PostError::Connect => lf!("Could not connect to “{host}”. Check the address and the network.", "连接不上“{host}”。请检查地址和网络。"),
        PostError::Timeout => lf!("“{host}” took too long to answer.", "“{host}”太久没有回答。"),
        PostError::Secure => lf!("The secure connection to “{host}” failed.", "与“{host}”的安全连接失败。"),
        PostError::Other(words) => {
            output = without_key(&words, key);
            lf!("The request to “{host}” failed.", "向“{host}”发送请求失败。")
        }
    };
    RunError::Failed { message, output }
}

/// The text of an answer with `status`, or what went wrong, with the service's own words.
pub fn read_answer(endpoint: &Endpoint, key: Option<&ApiKey>, status: u16, body: &[u8]) -> Result<String, RunError> {
    let host = endpoint.host();
    let model = &endpoint.model;
    let text = String::from_utf8_lossy(body);
    let json = Json::parse(&text);
    let (words, code) = json.as_ref().map(service_error).unwrap_or_default();
    if (200..300).contains(&status) {
        let choice = json.as_ref().and_then(|j| j.get("choices")).and_then(|c| match c {
            Json::Array(list) => list.first(),
            _ => None,
        });
        if let Some(content) = choice.and_then(|c| c.get("message")).and_then(|m| m.get("content")) {
            let answer = without_thinking(&content_text(content)).trim().to_string();
            if !answer.is_empty() {
                return Ok(answer);
            }
            let cut = choice.and_then(|c| c.get("finish_reason")).and_then(Json::as_str) == Some("length");
            let message = if cut {
                lf!("“{model}” reached its length limit before it answered. Send less, or use another model.", "“{model}”还没答完就到了长度上限。可以少发一些改动，或换一个模型。")
            } else {
                lf!("“{model}” answered with nothing.", "“{model}”的回答是空的。")
            };
            return Err(RunError::Failed { message, output: String::new() });
        }
        if words.is_empty() {
            return Err(RunError::Failed {
                message: lf!(
                    "“{host}” did not answer as an OpenAI-compatible API does. Check the address: many end in /v1.",
                    "“{host}”的回答不符合 OpenAI 兼容接口的格式。请检查地址，很多服务的地址以 /v1 结尾。"
                ),
                output: String::new(),
            });
        }
    }
    let mut output = without_key(&words, key);
    let message = match status {
        // Not the service's words here: some repeat part of the key in them.
        401 => {
            output = String::new();
            if key.is_some() {
                lf!("“{host}” did not accept the key. Check it in the API settings.", "“{host}”不接受这个密钥。请在接口设置里检查密钥。")
            } else {
                lf!("“{host}” needs a key, and none is set.", "“{host}”需要密钥，还没有填写。")
            }
        }
        _ if names_unknown_model(&words, &code) => lf!("“{host}” has no model “{model}”.", "“{host}”没有“{model}”这个模型。"),
        402 => lf!("The account at “{host}” has run out of credit.", "“{host}”的账户余额不足。"),
        403 => lf!("“{host}” refused the request.", "“{host}”拒绝了这次请求。"),
        404 | 405 => lf!(
            "There is no chat API at this address of “{host}”. Check the address: many end in /v1.",
            "“{host}”的这个地址上没有对话接口。请检查地址，很多服务的地址以 /v1 结尾。"
        ),
        408 | 504 => lf!("“{host}” took too long to answer.", "“{host}”太久没有回答。"),
        413 => lf!("The changes are too large for “{host}”.", "改动太大，“{host}”不接受。"),
        429 => lf!("“{host}” is limiting requests, or the quota is used up.", "“{host}”限制了请求频率，或额度已用完。"),
        300..=399 => lf!("“{host}” sends requests on to another address. Enter that one instead.", "“{host}”把请求转到了另一个地址。请直接填那个地址。"),
        500..=599 => lf!("“{host}” has a problem of its own (HTTP {status}).", "“{host}”自己出了问题（HTTP {status}）。"),
        200..=299 => lf!("“{host}” answered with an error.", "“{host}”返回了错误。"),
        _ => lf!("“{host}” refused the request (HTTP {status}).", "“{host}”拒绝了这次请求（HTTP {status}）。"),
    };
    Err(RunError::Failed { message, output })
}

/// A message's content: a string, or on some services a list of parts with text.
fn content_text(content: &Json) -> String {
    match content {
        Json::String(s) => s.clone(),
        Json::Array(parts) => parts.iter().filter_map(|p| p.get("text").and_then(Json::as_str)).collect(),
        _ => String::new(),
    }
}

/// The answer after what some models on Ollama and the like put before it, between `<think>` and `</think>`.
fn without_thinking(text: &str) -> &str {
    let start = text.trim_start();
    if !start.starts_with("<think>") {
        return text;
    }
    start.split_once("</think>").map_or("", |(_, answer)| answer)
}

/// What a service says went wrong, and its code for it: `{"error": {"message": …, "code": …}}`, or one of the plainer
/// shapes some use.
fn service_error(json: &Json) -> (String, String) {
    let plain = |value: Option<&Json>| match value {
        Some(Json::String(s)) => s.trim().to_string(),
        Some(Json::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let error = json.get("error");
    let inside = |key: &str| plain(error.and_then(|e| e.get(key)));
    let words = [inside("message"), plain(error), plain(json.get("message")), plain(json.get("detail"))];
    let words = words.into_iter().find(|w| !w.is_empty()).unwrap_or_default();
    let code = [inside("code"), inside("type"), plain(json.get("code"))];
    (words.chars().take(2000).collect(), code.join(" "))
}

/// Whether the error is about the model's name, for which services use 400 and 404 alike.
fn names_unknown_model(words: &str, code: &str) -> bool {
    let (words, code) = (words.to_lowercase(), code.to_lowercase());
    let unknown = ["not found", "not exist", "not a valid model", "invalid model", "unknown model", "no such model", "not supported",
        "supported api model names"];
    code.contains("model_not_found")
        || code.contains("model_not_exist")
        || (words.contains("model") && unknown.iter().any(|u| words.contains(u)))
        || words.contains("模型不存在")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(address: &str) -> String {
        chat_url(address).map_or_else(|e| format!("error: {e}"), |u| u.text())
    }

    #[test]
    fn the_address_is_the_base_the_providers_document_or_the_whole_one() {
        for (address, expected) in [
            ("https://api.deepseek.com", "https://api.deepseek.com/chat/completions"),
            ("https://api.moonshot.cn/v1", "https://api.moonshot.cn/v1/chat/completions"),
            (
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            ),
            ("https://openrouter.ai/api/v1", "https://openrouter.ai/api/v1/chat/completions"),
            ("https://open.bigmodel.cn/api/paas/v4/", "https://open.bigmodel.cn/api/paas/v4/chat/completions"),
            ("http://localhost:11434/v1/", "http://localhost:11434/v1/chat/completions"),
            (" https://example.com/v1/chat/completions ", "https://example.com/v1/chat/completions"),
            ("https://example.com/v1/chat/completions/", "https://example.com/v1/chat/completions"),
            ("HTTPS://API.Example.com:443/V1", "https://api.example.com/V1/chat/completions"),
            ("https://example.com:8443/v1", "https://example.com:8443/v1/chat/completions"),
            // Without a scheme: https, or http on the local network.
            ("api.deepseek.com", "https://api.deepseek.com/chat/completions"),
            ("localhost:11434/v1", "http://localhost:11434/v1/chat/completions"),
        ] {
            assert_eq!(url(address), expected, "{address}");
        }
    }

    #[test]
    fn plain_http_only_goes_to_this_computer_and_the_local_network() {
        for host in ["localhost", "127.0.0.1", "[::1]", "192.168.1.20", "10.0.0.5", "172.16.3.4", "169.254.1.1", "gpu-box", "studio.local", "[fd00::5]", "[fe80::1]"] {
            assert_eq!(url(&format!("http://{host}:8000/v1")), format!("http://{host}:8000/v1/chat/completions"));
        }
        for host in ["api.deepseek.com", "8.8.8.8", "172.32.0.1", "192.169.1.1", "2130706433", "127.0.0.1.example.com", "localhost.example.com", "[2001:db8::1]"] {
            assert!(chat_url(&format!("http://{host}/v1")).is_err(), "{host}");
            assert!(chat_url(&format!("https://{host}/v1")).is_ok(), "{host}");
        }
    }

    #[test]
    fn what_is_not_an_address_is_refused() {
        for address in [
            "", "https://", "ftp://example.com", "file:///etc/passwd", "https://exa mple.com", "https://example.com:0", "https://example.com:99999",
            "https://example.com:x", "https://.com", "https://[::1", "https://example.com/v1\r\nX: y", "https://例子.com",
            // Where a key could hide.
            "https://user:secret@example.com/v1", "https://example.com/v1?key=secret", "https://example.com/v1#secret",
        ] {
            assert!(chat_url(address).is_err(), "{address}");
        }
    }

    #[test]
    fn a_key_belongs_to_one_address_and_never_prints() {
        let at = |address: &str| Endpoint { address: address.into(), model: "m".into() }.account().unwrap();
        assert_eq!(at("https://api.example.com/v1"), at("https://API.example.com:443/v2/chat/completions"));
        assert_ne!(at("https://api.example.com/v1"), at("https://api.example.org/v1"));
        assert_ne!(at("http://localhost:11434/v1"), at("http://localhost:8000/v1"));
        let key = ApiKey::new("  sk-test-123\n").unwrap();
        assert_eq!(key.expose(), "sk-test-123");
        assert!(!format!("{key:?}").contains("sk-test"));
        assert_eq!(ApiKey::new(" "), None);
        assert_eq!(ApiKey::problem("sk-test_1.2/3+4="), None);
        assert!(ApiKey::problem("sk-test\r\nX-Other: 1").is_some() && ApiKey::problem("密钥").is_some());
        let keys = MemoryKeys::default();
        assert_eq!(keys.read("a"), Ok(None));
        assert_eq!(keys.save("a", &key), Ok(KeyPlace::System));
        assert_eq!(keys.read("a"), Ok(Some(key)));
        assert_eq!(keys.read("b"), Ok(None));
        keys.delete("a").unwrap();
        assert_eq!(keys.read("a"), Ok(None));
    }

    #[test]
    fn the_request_holds_the_model_and_the_prompt_and_nothing_else() {
        let prompt = "Write \"a\" message.\n\t\\ 提交 \u{1}";
        let sent = String::from_utf8(body("deepseek-flash", prompt)).unwrap();
        assert_eq!(
            sent,
            "{\"model\":\"deepseek-flash\",\"messages\":[{\"role\":\"user\",\"content\":\"Write \\\"a\\\" message.\\n\\t\\\\ 提交 \\u0001\"}],\"stream\":false}"
        );
        let json = Json::parse(&sent).unwrap();
        let Some(Json::Array(messages)) = json.get("messages") else { panic!("{sent}") };
        assert_eq!(messages[0].get("content").and_then(Json::as_str), Some(prompt));
    }

    fn endpoint() -> Endpoint {
        Endpoint { address: "https://api.example.com/v1".into(), model: "small-1".into() }
    }

    fn failure(status: u16, body: &str, key: Option<&str>) -> (String, String) {
        match read_answer(&endpoint(), key.and_then(ApiKey::new).as_ref(), status, body.as_bytes()) {
            Err(RunError::Failed { message, output }) => (message, output),
            other => panic!("{status} {body}: {other:?}"),
        }
    }

    #[test]
    fn the_answers_text_is_read() {
        let read = |body: &str| read_answer(&endpoint(), None, 200, body.as_bytes()).unwrap();
        assert_eq!(
            read(r#"{"id":"1","choices":[{"index":0,"message":{"role":"assistant","content":"Fix \u2713 login\n\nBody"},"finish_reason":"stop"}],"usage":{}}"#),
            "Fix ✓ login\n\nBody"
        );
        assert_eq!(read(r#"{"choices":[{"message":{"content":[{"type":"text","text":"Add "},{"type":"text","text":"search"}]}}]}"#), "Add search");
        // What a model thought first is not the message.
        assert_eq!(read(r#"{"choices":[{"message":{"content":"<think>\nWhat changed?\n</think>\n\nAdd search"}}]}"#), "Add search");
        assert_eq!(read(r#"{"choices":[{"message":{"reasoning_content":"Hm.","content":"Add search"}}]}"#), "Add search");
    }

    #[test]
    fn errors_read_as_what_to_do_about_them() {
        let has = |(message, output): (String, String), words: &str, said: &str| {
            assert!(message.contains(words), "{message}");
            assert_eq!(output, said, "{message}");
        };
        let chinese = crate::core::lang::is_chinese();
        let pick = |en: &'static str, zh: &'static str| if chinese { zh } else { en };
        // The wrong key: never the service's words, which may hold part of it.
        has(failure(401, r#"{"error":{"message":"Incorrect API key provided: sk-te***123."}}"#, Some("sk-test-123")), pick("did not accept the key", "不接受这个密钥"), "");
        has(failure(401, "{}", None), pick("needs a key", "需要密钥"), "");
        for (status, body, said) in [
            (404, r#"{"error":{"message":"model 'small-1' not found","type":"not_found_error","param":null,"code":null}}"#, "model 'small-1' not found"),
            (400, r#"{"error":{"message":"Model Not Exist","type":"invalid_request_error","param":null,"code":"invalid_request_error"}}"#, "Model Not Exist"),
            (400, r#"{"error":{"message":"The supported API model names are deepseek-flash, deepseek-v4-pro, but you passed m.","type":"invalid_request_error","param":null,"code":"invalid_request_error"}}"#,
                "The supported API model names are deepseek-flash, deepseek-v4-pro, but you passed m."),
            (400, r#"{"error":{"message":"small-1 is not a valid model ID","code":400}}"#, "small-1 is not a valid model ID"),
            (404, r#"{"error":{"message":"No access.","code":"model_not_found"}}"#, "No access."),
            (400, r#"{"error":{"code":"1211","message":"模型不存在，请检查模型代码。"}}"#, "模型不存在，请检查模型代码。"),
        ] {
            has(failure(status, body, None), pick("has no model “small-1”", "没有“small-1”这个模型"), said);
        }
        // About the model, but not its name.
        let long = r#"{"error":{"message":"This model's maximum context length is 8192 tokens."}}"#;
        has(failure(400, long, None), "HTTP 400", "This model's maximum context length is 8192 tokens.");
        has(failure(404, "<html>404</html>", None), "/v1", "");
        has(failure(200, "<html>Sign in</html>", None), "/v1", "");
        has(failure(200, r#"{"object":"list"}"#, None), "/v1", "");
        has(failure(200, r#"{"error":{"message":"Overloaded"}}"#, None), pick("answered with an error", "返回了错误"), "Overloaded");
        has(failure(200, r#"{"choices":[{"message":{"content":""},"finish_reason":"stop"}]}"#, None), pick("nothing", "空的"), "");
        has(failure(200, r#"{"choices":[{"message":{"content":"<think>So"},"finish_reason":"length"}]}"#, None), pick("length limit", "长度上限"), "");
        has(failure(402, r#"{"error":{"message":"Insufficient Balance"}}"#, None), pick("credit", "余额"), "Insufficient Balance");
        has(failure(429, r#"{"error":"slow down"}"#, None), pick("limiting", "限制"), "slow down");
        has(failure(307, "", None), pick("another address", "另一个地址"), "");
        has(failure(503, r#"{"message":"busy"}"#, None), "HTTP 503", "busy");
        // A service that repeats the key.
        has(failure(403, r#"{"detail":"key sk-test-123 has no access"}"#, Some("sk-test-123")), pick("refused", "拒绝"), "key ••• has no access");
    }

    #[test]
    fn asking_sends_one_request_and_tells_why_none_was_answered() {
        use std::sync::Mutex;
        let seen: Arc<Mutex<Vec<(String, Option<String>)>>> = Arc::default();
        let log = seen.clone();
        let post: HttpPost = Arc::new(move |request, _| {
            log.lock().unwrap().push((request.url.text(), request.key.as_ref().map(|k| k.expose().to_string())));
            Ok((200, br#"{"choices":[{"message":{"content":"Add search"}}]}"#.to_vec()))
        });
        assert_eq!(ask(&endpoint(), ApiKey::new("sk-1"), "p", &post, &CancelToken::new()).unwrap(), "Add search");
        assert_eq!(*seen.lock().unwrap(), vec![("https://api.example.com/v1/chat/completions".to_string(), Some("sk-1".to_string()))]);
        let failing = |error: PostError| -> RunError {
            let post: HttpPost = Arc::new(move |_, _| Err(error.clone()));
            ask(&endpoint(), ApiKey::new("sk-1"), "p", &post, &CancelToken::new()).unwrap_err()
        };
        for error in [PostError::Host, PostError::Connect, PostError::Timeout, PostError::Secure] {
            assert!(matches!(failing(error.clone()), RunError::Failed { message, output } if message.contains("api.example.com") && output.is_empty()), "{error:?}");
        }
        assert!(matches!(failing(PostError::Other("bad header: Bearer sk-1".into())), RunError::Failed { output, .. } if output == "bad header: Bearer •••"));
        assert!(matches!(failing(PostError::Cancelled), RunError::Cancelled));
        let stopped = CancelToken::new();
        stopped.cancel();
        assert!(matches!(ask(&endpoint(), None, "p", &post, &stopped), Err(RunError::Cancelled)));
    }
}
