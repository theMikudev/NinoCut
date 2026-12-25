//! Hidden per-session watcher mode (`__session-watch`).
//!
//! Owns dirty folder state, persists it about every 3 seconds and on explicit
//! flush/shutdown, and exits only after a successful final save.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use crate::session::{
    default_folder_state, load_state_file, now_unix, persist_folder_state,
    remove_watcher_endpoint_owned, session_lock_matches, write_watcher_endpoint, FolderState,
    WatcherEndpoint, WatcherRequest, WatcherResponse, WATCHER_INTERVAL_SECONDS,
    WATCHER_MAX_REQUEST_BYTES, WATCHER_REQUEST_TIMEOUT, WATCHER_SCHEMA, WATCHER_TOKEN_ENV,
};

const MAX_ACCEPTS_PER_TICK: usize = 32;
const LOCK_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const TOKEN_ARGUMENT_ERROR: &str =
    "--token is not accepted; the watcher token is read from the NINOCUT_WATCHER_TOKEN environment variable";

pub fn maybe_run() -> Option<ExitCode> {
    let mut args = std::env::args_os();
    let _program = args.next();
    if args.next().as_deref() != Some(OsStr::new("__session-watch")) {
        return None;
    }
    let rest: Vec<String> = args
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    Some(run_watcher(&rest))
}

fn parse_args(args: &[String]) -> Result<(PathBuf, String), String> {
    let mut folder = None;
    let mut session_id = None;
    let mut index = 0;
    while index < args.len() {
        let argument = args[index].as_str();
        match argument {
            "--folder" if index + 1 < args.len() => {
                folder = Some(PathBuf::from(&args[index + 1]));
                index += 2;
            }
            "--session-id" if index + 1 < args.len() => {
                session_id = Some(args[index + 1].clone());
                index += 2;
            }
            "--folder" => return Err("--folder requires a value".to_string()),
            "--session-id" => return Err("--session-id requires a value".to_string()),
            "--token" => return Err(TOKEN_ARGUMENT_ERROR.to_string()),
            other if other.starts_with("--token=") => {
                return Err(TOKEN_ARGUMENT_ERROR.to_string())
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    let folder = folder.ok_or_else(|| "--folder is required".to_string())?;
    let session_id = session_id.ok_or_else(|| "--session-id is required".to_string())?;
    if session_id.is_empty() {
        return Err("--session-id must not be empty".to_string());
    }
    Ok((folder, session_id))
}

fn token_from_value(value: Result<String, std::env::VarError>) -> Result<String, String> {
    match value {
        Ok(token) if token.is_empty() => Err(format!("{WATCHER_TOKEN_ENV} must not be empty")),
        Ok(token) => Ok(token),
        Err(std::env::VarError::NotPresent) => Err(format!("{WATCHER_TOKEN_ENV} is required")),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(format!("{WATCHER_TOKEN_ENV} must be valid UTF-8"))
        }
    }
}

fn token_from_env() -> Result<String, String> {
    token_from_value(std::env::var(WATCHER_TOKEN_ENV))
}

fn run_watcher(args: &[String]) -> ExitCode {
    let (folder_arg, session_id) = match parse_args(args) {
        Ok(values) => values,
        Err(message) => {
            eprintln!("ninocut session watcher: {message}");
            return ExitCode::FAILURE;
        }
    };
    let token = match token_from_env() {
        Ok(token) => token,
        Err(message) => {
            eprintln!("ninocut session watcher: {message}");
            return ExitCode::FAILURE;
        }
    };
    let folder = match std::fs::canonicalize(&folder_arg) {
        Ok(folder) if folder.is_dir() => folder,
        Ok(_) => {
            eprintln!("ninocut session watcher: session folder is not a directory");
            return ExitCode::FAILURE;
        }
        Err(error) => {
            eprintln!("ninocut session watcher: cannot resolve session folder: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut state = match load_state_file(&folder) {
        Ok(Some(state)) => state,
        Ok(None) => default_folder_state(),
        Err(error) => {
            eprintln!("ninocut session watcher: cannot load session state: {}", error.message);
            return ExitCode::FAILURE;
        }
    };
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("ninocut session watcher: cannot bind loopback endpoint: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = listener.set_nonblocking(true) {
        eprintln!("ninocut session watcher: cannot configure loopback endpoint: {error}");
        return ExitCode::FAILURE;
    }
    let port = match listener.local_addr() {
        Ok(address) => address.port(),
        Err(error) => {
            eprintln!("ninocut session watcher: cannot read endpoint address: {error}");
            return ExitCode::FAILURE;
        }
    };
    let pid = std::process::id();
    let endpoint = WatcherEndpoint {
        schema: WATCHER_SCHEMA.to_string(),
        session_id: session_id.clone(),
        pid,
        port,
        token,
    };
    if let Err(error) = write_watcher_endpoint(&folder, &endpoint) {
        eprintln!("ninocut session watcher: cannot publish endpoint: {}", error.message);
        return ExitCode::FAILURE;
    }

    let mut dirty = false;
    let mut last_save = Instant::now();
    let mut last_lock_check = Instant::now();
    let mut running = true;
    let interval = Duration::from_secs(WATCHER_INTERVAL_SECONDS);
    while running {
        let mut accepted = 0;
        loop {
            if accepted >= MAX_ACCEPTS_PER_TICK {
                break;
            }
            match listener.accept() {
                Ok((stream, _address)) => {
                    accepted += 1;
                    let should_exit = handle_connection(
                        stream,
                        &folder,
                        &session_id,
                        &endpoint.token,
                        pid,
                        &mut state,
                        &mut dirty,
                        &mut last_save,
                    );
                    if should_exit {
                        running = false;
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    eprintln!("ninocut session watcher: accept failed: {error}");
                    std::thread::sleep(Duration::from_millis(100));
                    break;
                }
            }
        }
        if last_lock_check.elapsed() >= LOCK_CHECK_INTERVAL {
            last_lock_check = Instant::now();
            match session_lock_matches(&folder, &session_id) {
                Ok(true) => {}
                Ok(false) => {
                    let _ = remove_watcher_endpoint_owned(&folder, &session_id, pid);
                    running = false;
                }
                Err(error) => {
                    eprintln!(
                        "ninocut session watcher: cannot verify session lock ownership: {}",
                        error.message
                    );
                    let _ = remove_watcher_endpoint_owned(&folder, &session_id, pid);
                    running = false;
                }
            }
        }
        if dirty && last_save.elapsed() >= interval {
            match persist_folder_state(&folder, &mut state, &session_id, now_unix()) {
                Ok(_) => {
                    dirty = false;
                    last_save = Instant::now();
                }
                Err(error) => {
                    eprintln!(
                        "ninocut session watcher: periodic save failed: {}",
                        error.message
                    );
                    last_save = Instant::now();
                }
            }
        }
        if running {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    ExitCode::SUCCESS
}

#[derive(Deserialize)]
struct TokenProbe {
    token: String,
}

fn tokens_match(expected: &str, candidate: &str) -> bool {
    let expected = expected.as_bytes();
    let candidate = candidate.as_bytes();
    let mut difference = expected.len() ^ candidate.len();
    let max_len = expected.len().max(candidate.len());
    for index in 0..max_len {
        let left = expected.get(index).copied().unwrap_or(0);
        let right = candidate.get(index).copied().unwrap_or(0);
        difference |= usize::from(left ^ right);
    }
    difference == 0
}

fn parse_authorized_request(line: &str, expected_token: &str) -> Result<WatcherRequest, String> {
    let probe: TokenProbe = serde_json::from_str(line)
        .map_err(|error| format!("invalid watcher request: {error}"))?;
    if !tokens_match(expected_token, &probe.token) {
        return Err("unauthorized watcher request".to_string());
    }
    serde_json::from_str(line).map_err(|error| format!("invalid watcher request: {error}"))
}

fn read_request_line(
    stream: &mut TcpStream,
    deadline: Instant,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut line = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err("timed out reading watcher request".to_string());
        }
        let remaining = deadline.saturating_duration_since(now);
        stream
            .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
            .map_err(|error| format!("configure watcher read timeout: {error}"))?;
        let read = match stream.read(&mut buffer) {
            Ok(0) => {
                if line.is_empty() {
                    return Err(
                        "watcher connection closed before a request was received".to_string()
                    );
                }
                return Err("watcher request ended before newline".to_string());
            }
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err("timed out reading watcher request".to_string())
            }
            Err(error) => return Err(format!("read watcher request: {error}")),
        };
        let chunk = &buffer[..read];
        if let Some(newline) = chunk.iter().position(|byte| *byte == b'\n') {
            let needed = line.len() + newline + 1;
            if needed > max_bytes {
                return Err(format!(
                    "watcher request exceeds maximum size of {max_bytes} bytes"
                ));
            }
            line.extend_from_slice(&chunk[..newline]);
            return Ok(line);
        }
        if line.len() + read >= max_bytes {
            return Err(format!(
                "watcher request exceeds maximum size of {max_bytes} bytes"
            ));
        }
        line.extend_from_slice(chunk);
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_connection(
    mut stream: TcpStream,
    folder: &Path,
    session_id: &str,
    token: &str,
    pid: u32,
    state: &mut FolderState,
    dirty: &mut bool,
    last_save: &mut Instant,
) -> bool {
    // On Windows an accepted socket can inherit the listener's non-blocking
    // mode; force blocking I/O with the bounded timeouts below so request
    // reads do not spuriously fail with WSAEWOULDBLOCK under load.
    if let Err(error) = stream.set_nonblocking(false) {
        let response = error_response(format!("configure watcher stream: {error}"));
        let _ = write_response(&mut stream, &response);
        return false;
    }
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let deadline = Instant::now() + WATCHER_REQUEST_TIMEOUT;
    let line = match read_request_line(&mut stream, deadline, WATCHER_MAX_REQUEST_BYTES) {
        Ok(line) => line,
        Err(message) => {
            let response = error_response(message);
            let _ = write_response(&mut stream, &response);
            return false;
        }
    };
    let line = match std::str::from_utf8(&line) {
        Ok(line) => line.trim(),
        Err(error) => {
            let response = error_response(format!("invalid watcher request: {error}"));
            let _ = write_response(&mut stream, &response);
            return false;
        }
    };
    let request = match parse_authorized_request(line, token) {
        Ok(request) => request,
        Err(message) => {
            let response = error_response(message);
            let _ = write_response(&mut stream, &response);
            return false;
        }
    };
    let mut exit_after = false;
    let response = match request.command.as_str() {
        "ping" => ok_response(json!({
            "pong": true,
            "pid": pid,
            "session_id": session_id,
        })),
        "status" => ok_response(state_json(state, session_id, pid)),
        "sync" => {
            state.label = request.label;
            state.project = request.project;
            state.project_file = request.project_file;
            state.updated_unix = request.updated_unix.unwrap_or_else(now_unix);
            *dirty = true;
            ok_response(json!({ "accepted": true }))
        }
        "flush" => match persist_folder_state(folder, state, session_id, now_unix()) {
            Ok(saved) => {
                *dirty = false;
                *last_save = Instant::now();
                ok_response(json!({
                    "saved": saved,
                    "pid": pid,
                }))
            }
            Err(error) => error_response(error.message),
        },
        "shutdown" => match persist_folder_state(folder, state, session_id, now_unix()) {
            Ok(saved) => {
                *dirty = false;
                *last_save = Instant::now();
                match remove_watcher_endpoint_owned(folder, session_id, pid) {
                    Ok(()) => {}
                    Err(error) => {
                        return respond_and_continue(
                            &mut stream,
                            error_response(format!(
                                "final save completed but watcher endpoint could not be removed: {}",
                                error.message
                            )),
                        );
                    }
                }
                exit_after = true;
                ok_response(json!({
                    "saved": saved,
                    "pid": pid,
                }))
            }
            Err(error) => error_response(error.message),
        },
        other => error_response(format!("unknown watcher command `{other}`")),
    };
    let _ = write_response(&mut stream, &response);
    let _ = stream.flush();
    exit_after
}

fn respond_and_continue(stream: &mut TcpStream, response: WatcherResponse) -> bool {
    let _ = write_response(stream, &response);
    let _ = stream.flush();
    false
}

fn state_json(state: &FolderState, session_id: &str, pid: u32) -> serde_json::Value {
    json!({
        "session_id": session_id,
        "pid": pid,
        "label": state.label,
        "project": state.project,
        "project_file": state.project_file,
        "updated_unix": state.updated_unix,
        "last_saved_unix": state.last_saved_unix,
        "seq": state.seq,
        "project_hash": state.project_hash,
    })
}

fn ok_response(data: serde_json::Value) -> WatcherResponse {
    WatcherResponse {
        ok: true,
        data,
        error: None,
    }
}

fn error_response(message: String) -> WatcherResponse {
    WatcherResponse {
        ok: false,
        data: serde_json::Value::Null,
        error: Some(message),
    }
}

fn write_response(stream: &mut TcpStream, response: &WatcherResponse) -> std::io::Result<()> {
    let mut raw = serde_json::to_vec(response)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    raw.push(b'\n');
    stream.write_all(&raw)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_args, parse_authorized_request, read_request_line, token_from_value, tokens_match,
    };
    use std::io::Write;
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    #[test]
    fn token_argument_is_rejected_without_echoing_the_value() {
        let secret = "super-secret-watcher-token";
        for args in [
            vec!["--folder", "f", "--session-id", "s", "--token", secret],
            vec!["--folder", "f", "--session-id", "s", "--token=super-secret-watcher-token"],
        ] {
            let error = parse_args(&args.iter().map(|value| value.to_string()).collect::<Vec<_>>())
                .expect_err("argv token must be rejected");
            assert!(error.contains("--token is not accepted"), "{error}");
            assert!(!error.contains(secret), "error echoed the token: {error}");
        }
        let parsed = parse_args(&[
            "--folder".to_string(),
            "folder".to_string(),
            "--session-id".to_string(),
            "session-1".to_string(),
        ])
        .expect("argv without token parses");
        assert_eq!(parsed.0, std::path::PathBuf::from("folder"));
        assert_eq!(parsed.1, "session-1");
    }

    #[test]
    fn token_environment_validation_does_not_echo_values() {
        assert!(token_from_value(Err(std::env::VarError::NotPresent)).is_err());
        assert!(token_from_value(Ok(String::new())).is_err());
        assert_eq!(
            token_from_value(Ok("abc".to_string())).expect("token accepts"),
            "abc"
        );
    }

    #[test]
    fn authorized_request_checks_token_before_full_parse() {
        let valid = r#"{"token":"good","command":"ping"}"#;
        assert!(tokens_match("good", "good"));
        assert!(!tokens_match("good", "gooder"));
        assert!(parse_authorized_request(valid, "good").is_ok());
        let unauthorized = parse_authorized_request(r#"{"token":"bad","command":123}"#, "good")
            .err()
            .expect("wrong token rejected early");
        assert_eq!(unauthorized, "unauthorized watcher request");
        let invalid = parse_authorized_request(r#"{"token":"good","command":123}"#, "good")
            .err()
            .expect("bad fields rejected after auth");
        assert!(invalid.starts_with("invalid watcher request:"));
    }

    fn connected_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let address = listener.local_addr().expect("local addr");
        let client = std::thread::spawn(move || TcpStream::connect(address).expect("connect"));
        let (server, _) = listener.accept().expect("accept");
        let client = client.join().expect("client thread");
        server.set_nonblocking(false).expect("blocking server");
        (server, client)
    }

    #[test]
    fn request_reader_accepts_one_line_and_rejects_oversized_input() {
        let (mut server, mut client) = connected_pair();
        client.write_all(b"{\"token\":\"t\"}\n").expect("write line");
        let line = read_request_line(
            &mut server,
            Instant::now() + Duration::from_secs(2),
            super::WATCHER_MAX_REQUEST_BYTES,
        )
        .expect("line accepted");
        assert_eq!(line, b"{\"token\":\"t\"}");

        let (mut server, mut client) = connected_pair();
        let oversized = vec![b'a'; 64];
        let writer = std::thread::spawn(move || {
            let _ = client.write_all(&oversized);
            let _ = client.flush();
        });
        let error = read_request_line(&mut server, Instant::now() + Duration::from_secs(2), 32)
            .expect_err("oversized request rejected");
        assert!(error.contains("exceeds maximum size"), "{error}");
        writer.join().expect("writer thread");
    }

    #[test]
    fn request_reader_enforces_a_total_deadline_against_trickling_input() {
        let (mut server, mut client) = connected_pair();
        let writer = std::thread::spawn(move || {
            for _ in 0..20 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                let _ = client.flush();
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let started = Instant::now();
        let error = read_request_line(&mut server, started + Duration::from_millis(300), 4096)
            .expect_err("trickle times out");
        let elapsed = started.elapsed();
        assert!(error.contains("timed out"), "{error}");
        assert!(
            elapsed < Duration::from_secs(3),
            "deadline was not total: elapsed {elapsed:?}"
        );
        let _ = writer.join();
    }
}
