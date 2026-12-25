//! A stand-in for an AI service (#123) on this computer, and what every platform's way of asking one must do with it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use diffcode_ui::ai_api::{self, ApiKey, Endpoint, HttpPost, PostError, PostRequest};
use diffcode_ui::core::ai::RunError;
use diffcode_ui::core::git::CancelToken;

/// A request as it arrived.
#[derive(Clone, Debug, Default)]
struct Received {
    line: String,
    /// Names in lowercase.
    headers: Vec<(String, String)>,
    body: String,
}

impl Received {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

struct Service {
    port: u16,
    received: Arc<Mutex<Vec<Received>>>,
}

impl Service {
    /// Answers by what the path starts with: /v1 as an OpenAI-compatible service does for the key "sk-test-right", /slow
    /// after a long while, /moved with a redirect to /v1.
    fn start() -> Service {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let received: Arc<Mutex<Vec<Received>>> = Arc::default();
        let log = received.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || answer(stream, &log));
            }
        });
        Service { port, received }
    }

    fn endpoint(&self, path: &str, model: &str) -> Endpoint {
        Endpoint { address: format!("http://127.0.0.1:{}{path}", self.port), model: model.into() }
    }

    fn last(&self) -> Received {
        self.received.lock().unwrap().last().cloned().unwrap()
    }
}

fn answer(stream: TcpStream, log: &Mutex<Vec<Received>>) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut received = Received::default();
    reader.read_line(&mut received.line).ok()?;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        received.headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
    }
    let length = received.header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    received.body = String::from_utf8(body).ok()?;
    log.lock().unwrap().push(received.clone());
    let path = received.line.split(' ').nth(1)?;
    let (status, extra, body) = if path.starts_with("/slow") {
        std::thread::sleep(Duration::from_secs(120));
        ("200 OK", String::new(), "{}".to_string())
    } else if path.starts_with("/moved") {
        ("307 Temporary Redirect", "Location: /v1/chat/completions\r\n".into(), String::new())
    } else if received.header("authorization").is_some_and(|v| v != "Bearer sk-test-right") {
        ("401 Unauthorized", String::new(), r#"{"error":{"message":"Incorrect API key provided: sk-te*rong","code":"invalid_api_key"}}"#.into())
    } else if !received.body.contains("\"model\":\"small-1\"") {
        ("404 Not Found", String::new(), r#"{"error":{"message":"model not found, try pulling it first","code":null}}"#.into())
    } else {
        let content = r#"{"choices":[{"message":{"role":"assistant","content":"Add search \u2713\n\n搜索"},"finish_reason":"stop"}]}"#;
        ("200 OK", String::new(), content.into())
    };
    let mut stream = stream;
    write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n{body}", body.len()).ok()
}

/// Asks the service through `post` in every way that matters.
pub fn check(post: &HttpPost) {
    let service = Service::start();
    let right = || ApiKey::new("sk-test-right");
    let prompt = format!("Write a message.\n提交 \"x\" \\ {}", "+ line\n".repeat(20_000));
    let ask = |endpoint: &Endpoint, key: Option<ApiKey>| ai_api::ask(endpoint, key, &prompt, post, &CancelToken::new());
    let message = |result: Result<String, RunError>| match result {
        Err(RunError::Failed { message, output }) => format!("{message}|{output}"),
        other => panic!("{other:?}"),
    };

    assert_eq!(ask(&service.endpoint("/v1", "small-1"), right()).unwrap(), "Add search ✓\n\n搜索");
    let got = service.last();
    assert_eq!(got.line.trim_end(), "POST /v1/chat/completions HTTP/1.1");
    assert_eq!(got.header("authorization"), Some("Bearer sk-test-right"));
    assert_eq!(got.header("content-type"), Some("application/json"));
    assert!(got.header("user-agent").is_some_and(|a| a.starts_with("DiffCode/")));
    assert_eq!(got.body.as_bytes(), ai_api::body("small-1", &prompt), "the prompt, whole, and nothing more");
    assert_eq!(got.header("cookie"), None);

    // A service that needs no key gets no header for one.
    assert!(ask(&service.endpoint("/v1", "small-1"), None).is_ok());
    assert_eq!(service.last().header("authorization"), None);

    let refused = message(ask(&service.endpoint("/v1", "small-1"), ApiKey::new("sk-test-wrong")));
    assert!(refused.contains("127.0.0.1") && !refused.contains("sk-te"), "{refused}");
    let unknown = message(ask(&service.endpoint("/v1", "large-9"), right()));
    assert!(unknown.contains("large-9") && unknown.ends_with("model not found, try pulling it first"), "{unknown}");

    // A redirect is reported, not followed.
    let before = service.received.lock().unwrap().len();
    message(ask(&service.endpoint("/moved", "small-1"), right()));
    assert_eq!(service.received.lock().unwrap().len(), before + 1);

    // Nobody there.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let nobody = ai_api::chat_url(&format!("http://127.0.0.1:{closed}/v1")).unwrap();
    assert_eq!(post(&PostRequest { url: nobody, key: None, body: b"{}".to_vec() }, &CancelToken::new()), Err(PostError::Connect));

    // Stopped while it waits: at once.
    let token = CancelToken::new();
    let stop = token.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        stop.cancel();
    });
    let started = Instant::now();
    assert!(matches!(ai_api::ask(&service.endpoint("/slow", "small-1"), right(), "p", post, &token), Err(RunError::Cancelled)));
    assert!(started.elapsed() < diffcode_ui::core::util::PATIENCE, "{:?}", started.elapsed());
}
