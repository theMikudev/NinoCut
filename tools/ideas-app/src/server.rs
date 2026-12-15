//! Loopback HTTP server and API for the local idea inbox.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::store::{Store, StoreError};

const MAX_BODY: usize = 1024 * 1024;
const IDLE_EXIT_SECONDS: u64 = 180;

pub struct ServerConfig {
    pub data_dir: PathBuf,
    pub port: Option<u16>,
    pub open_window: bool,
}

struct State {
    token: String,
    store: Store,
    rules_path: PathBuf,
    last_seen: AtomicU64,
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    html: bool,
}

struct Reply {
    response: Response,
    quit: bool,
}

#[derive(Debug, Deserialize)]
struct IdeaPayload {
    #[serde(default)]
    title: String,
    #[serde(default)]
    details: String,
    #[serde(default)]
    why: String,
}

#[derive(Debug, Deserialize)]
struct ReplyPayload {
    #[serde(default)]
    text: String,
}

pub fn run(config: ServerConfig) -> Result<(), String> {
    let store = Store::new(config.data_dir.clone()).map_err(|error| error.to_string())?;
    let its_root = store.root().to_path_buf();
    let rules_path = its_root
        .parent()
        .map(|parent| parent.join("ideas.md"))
        .unwrap_or_else(|| PathBuf::from("ideas.md"));
    let token = make_token();

    let listener = TcpListener::bind(("127.0.0.1", config.port.unwrap_or(0)))
        .map_err(|error| format!("cannot bind loopback server: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("cannot read local address: {error}"))?;
    let url = format!("http://127.0.0.1:{}/", address.port());

    let html = Arc::new(
        include_str!("../ui/index.html")
            .replace("%%IDEAS_TOKEN%%", &token)
            .replace("__APP_VERSION__", env!("CARGO_PKG_VERSION")),
    );

    let state = Arc::new(State {
        token,
        store,
        rules_path,
        last_seen: AtomicU64::new(now_secs()),
    });

    println!("NinoCut Ideas running at {url}");
    println!("token: {}", state.token);

    if config.open_window && !open_window(&url) {
        eprintln!("ideas-app: could not open a browser window; open {url} manually");
    }

    spawn_watchdog(Arc::clone(&state));

    for incoming in listener.incoming() {
        let stream = match incoming {
            Ok(stream) => stream,
            Err(error) => return Err(format!("accept failed: {error}")),
        };
        let state = Arc::clone(&state);
        let html = Arc::clone(&html);
        thread::spawn(move || {
            if let Err(error) = handle_connection(stream, &state, &html) {
                eprintln!("ideas-app request error: {error}");
            }
        });
    }

    Ok(())
}

fn spawn_watchdog(state: Arc<State>) {
    thread::spawn(move || {
        let started = now_secs();
        loop {
            thread::sleep(Duration::from_secs(10));
            let now = now_secs();
            let last = state.last_seen.load(Ordering::Relaxed);
            if now.saturating_sub(started) > IDLE_EXIT_SECONDS
                && now.saturating_sub(last) > IDLE_EXIT_SECONDS
            {
                std::process::exit(0);
            }
        }
    });
}

fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<State>,
    html: &str,
) -> Result<(), String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let request = read_request(&stream)?;
    state.last_seen.store(now_secs(), Ordering::Relaxed);
    let reply = route(&request, state, html);
    write_response(&mut stream, &reply.response)?;
    if reply.quit {
        thread::spawn(|| {
            thread::sleep(Duration::from_millis(250));
            std::process::exit(0);
        });
    }
    Ok(())
}

fn read_request(stream: &TcpStream) -> Result<Request, String> {
    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|error| format!("cannot clone stream: {error}"))?,
    );
    let mut request_line = String::new();
    if reader
        .read_line(&mut request_line)
        .map_err(|error| format!("cannot read request line: {error}"))?
        == 0
    {
        return Err("empty request".into());
    }

    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| "missing request method".to_string())?
        .to_string();
    let target = parts
        .next()
        .ok_or_else(|| "missing request target".to_string())?;
    let path = target.split('?').next().unwrap_or(target).to_string();

    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("cannot read headers: {error}"))?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            if name == "content-length" {
                content_length = value.parse().unwrap_or(0);
            }
            headers.insert(name, value);
        }
    }

    if content_length > MAX_BODY {
        return Err("request body too large".into());
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|error| format!("cannot read body: {error}"))?;
    }

    Ok(Request {
        method,
        path,
        headers,
        body,
    })
}

fn route(request: &Request, state: &State, html: &str) -> Reply {
    if request.method == "GET" && request.path == "/" {
        return Reply {
            response: Response::html(html.to_string()),
            quit: false,
        };
    }
    if request.method == "GET" && request.path == "/favicon.ico" {
        return Reply {
            response: Response::empty(204),
            quit: false,
        };
    }
    if !request.path.starts_with("/api/") {
        return Reply {
            response: Response::json(404, json!({"ok": false, "error": "Not found."})),
            quit: false,
        };
    }
    if !token_ok(&request.headers, &state.token) {
        return Reply {
            response: Response::json(
                401,
                json!({"ok": false, "error": "Invalid or missing local token."}),
            ),
            quit: false,
        };
    }

    if request.method == "GET" && request.path == "/api/bootstrap" {
        return Reply {
            response: bootstrap(state),
            quit: false,
        };
    }

    if request.method == "POST" && request.path == "/api/ideas" {
        let payload = match serde_json::from_slice::<IdeaPayload>(&request.body) {
            Ok(payload) => payload,
            Err(_) => return reply_error(400, "Invalid JSON body."),
        };
        return match state.store.create(&payload.title, &payload.details, &payload.why) {
            Ok(idea) => Reply {
                response: Response::json(201, json!({"ok": true, "data": idea})),
                quit: false,
            },
            Err(error) => Reply {
                response: store_error(error),
                quit: false,
            },
        };
    }

    if request.method == "POST" && request.path == "/api/ping" {
        return Reply {
            response: Response::json(200, json!({"ok": true, "data": null})),
            quit: false,
        };
    }

    if request.method == "POST" && request.path == "/api/quit" {
        return Reply {
            response: Response::json(200, json!({"ok": true, "data": null})),
            quit: true,
        };
    }

    if let Some(rest) = request.path.strip_prefix("/api/ideas/") {
        if let Some(id) = rest.strip_suffix("/reply") {
            if request.method != "POST" {
                return reply_error(405, "Use POST for replies.");
            }
            let payload = match serde_json::from_slice::<ReplyPayload>(&request.body) {
                Ok(payload) => payload,
                Err(_) => return reply_error(400, "Invalid JSON body."),
            };
            return match state.store.reply(id, &payload.text) {
                Ok(idea) => Reply {
                    response: Response::json(200, json!({"ok": true, "data": idea})),
                    quit: false,
                },
                Err(error) => Reply {
                    response: store_error(error),
                    quit: false,
                },
            };
        }

        if !rest.contains('/') {
            if request.method != "PUT" {
                return reply_error(405, "Use PUT to update an idea.");
            }
            let payload = match serde_json::from_slice::<IdeaPayload>(&request.body) {
                Ok(payload) => payload,
                Err(_) => return reply_error(400, "Invalid JSON body."),
            };
            return match state
                .store
                .update(rest, &payload.title, &payload.details, &payload.why)
            {
                Ok(idea) => Reply {
                    response: Response::json(200, json!({"ok": true, "data": idea})),
                    quit: false,
                },
                Err(error) => Reply {
                    response: store_error(error),
                    quit: false,
                },
            };
        }
    }

    reply_error(404, "Unknown API route.")
}

fn bootstrap(state: &State) -> Response {
    let ideas = match state.store.list() {
        Ok(ideas) => ideas,
        Err(error) => return store_error(error),
    };
    let rules = fs::read_to_string(&state.rules_path).ok();
    Response::json(
        200,
        json!({
            "ok": true,
            "data": {
                "ideas": ideas,
                "rules": rules,
                "rulesPath": state.rules_path.display().to_string(),
                "dataDir": state.store.root().display().to_string(),
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )
}

fn store_error(error: StoreError) -> Response {
    match error {
        StoreError::Invalid(message) => Response::json(
            400,
            json!({"ok": false, "error": message}),
        ),
        StoreError::NotFound => {
            Response::json(404, json!({"ok": false, "error": "Idea not found."}))
        }
        StoreError::Io(cause) => Response::json(
            500,
            json!({"ok": false, "error": format!("I/O error: {cause}")}),
        ),
    }
}

fn reply_error(status: u16, message: &str) -> Reply {
    Reply {
        response: Response::json(status, json!({"ok": false, "error": message})),
        quit: false,
    }
}

fn token_ok(headers: &HashMap<String, String>, token: &str) -> bool {
    headers
        .get("x-ideas-token")
        .is_some_and(|value| value == token)
}

fn write_response(stream: &mut TcpStream, response: &Response) -> Result<(), String> {
    let reason = match response.status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        500 => "Internal Server Error",
        _ => "OK",
    };

    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
        response.status,
        reason,
        response.content_type,
        response.body.len()
    );
    if response.html {
        head.push_str("Content-Security-Policy: default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'self'\r\n");
    }
    head.push_str("\r\n");

    stream
        .write_all(head.as_bytes())
        .map_err(|error| format!("cannot write response headers: {error}"))?;
    stream
        .write_all(&response.body)
        .map_err(|error| format!("cannot write response body: {error}"))?;
    stream
        .flush()
        .map_err(|error| format!("cannot flush response: {error}"))?;
    Ok(())
}

impl Response {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8",
            body: serde_json::to_vec_pretty(&value)
                .unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"serialization failed\"}".to_vec()),
            html: false,
        }
    }

    fn html(body: String) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body: body.into_bytes(),
            html: true,
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            body: Vec::new(),
            html: false,
        }
    }
}

fn make_token() -> String {
    let mut bytes = [0u8; 24];
    if getrandom::fill(&mut bytes).is_ok() {
        return bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{nanos:x}-{:x}", std::process::id())
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn find_edge() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for variable in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(variable) {
            candidates.push(
                PathBuf::from(base).join("Microsoft/Edge/Application/msedge.exe"),
            );
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn open_window(url: &str) -> bool {
    if let Some(edge) = find_edge() {
        let mut command = Command::new(edge);
        command
            .arg(format!("--app={url}"))
            .arg("--window-size=1280,900")
            .arg("--no-first-run");
        if command.spawn().is_ok() {
            return true;
        }
    }
    open_default_browser(url)
}

#[cfg(windows)]
fn open_default_browser(url: &str) -> bool {
    use std::os::windows::process::CommandExt;

    let mut command = Command::new("cmd");
    command.args(["/C", "start", "", url]);
    command.creation_flags(0x0800_0000);
    command.spawn().is_ok()
}

#[cfg(not(windows))]
fn open_default_browser(url: &str) -> bool {
    Command::new("xdg-open").arg(url).spawn().is_ok()
}