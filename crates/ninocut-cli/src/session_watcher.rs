//! Hidden per-session watcher mode (`__session-watch`).
//!
//! Owns dirty folder state, persists it about every 3 seconds and on explicit
//! flush/shutdown, and exits only after a successful final save.

use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::session::{
    default_folder_state, load_state_file, now_unix, persist_folder_state, watcher_path,
    write_atomic, FolderState, WatcherEndpoint, WatcherRequest, WatcherResponse,
    WATCHER_INTERVAL_SECONDS, WATCHER_SCHEMA,
};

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

fn parse_args(args: &[String]) -> Result<(PathBuf, String, String), String> {
    let mut folder = None;
    let mut session_id = None;
    let mut token = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--folder" if index + 1 < args.len() => {
                folder = Some(PathBuf::from(&args[index + 1]));
                index += 2;
            }
            "--session-id" if index + 1 < args.len() => {
                session_id = Some(args[index + 1].clone());
                index += 2;
            }
            "--token" if index + 1 < args.len() => {
                token = Some(args[index + 1].clone());
                index += 2;
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    let folder = folder.ok_or_else(|| "--folder is required".to_string())?;
    let session_id = session_id.ok_or_else(|| "--session-id is required".to_string())?;
    let token = token.ok_or_else(|| "--token is required".to_string())?;
    if session_id.is_empty() || token.is_empty() {
        return Err("--session-id and --token must not be empty".to_string());
    }
    Ok((folder, session_id, token))
}

fn run_watcher(args: &[String]) -> ExitCode {
    let (folder_arg, session_id, token) = match parse_args(args) {
        Ok(values) => values,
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
    let endpoint_path = watcher_path(&folder);
    let endpoint = WatcherEndpoint {
        schema: WATCHER_SCHEMA.to_string(),
        session_id: session_id.clone(),
        pid,
        port,
        token: token.clone(),
    };
    let endpoint_raw = match serde_json::to_vec_pretty(&endpoint) {
        Ok(raw) => raw,
        Err(error) => {
            eprintln!("ninocut session watcher: cannot encode endpoint: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = write_atomic(&endpoint_path, &endpoint_raw) {
        eprintln!("ninocut session watcher: cannot publish endpoint: {}", error.message);
        return ExitCode::FAILURE;
    }

    let mut dirty = false;
    let mut last_save = Instant::now();
    let mut running = true;
    let interval = Duration::from_secs(WATCHER_INTERVAL_SECONDS);
    while running {
        loop {
            match listener.accept() {
                Ok((stream, _address)) => {
                    let should_exit = handle_connection(
                        stream,
                        &folder,
                        &session_id,
                        &token,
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
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    let read_result = match stream.try_clone() {
        Ok(clone) => {
            let mut reader = BufReader::new(clone);
            reader.read_line(&mut line)
        }
        Err(error) => Err(error),
    };
    if let Err(error) = read_result {
        let response = error_response(format!("read watcher request: {error}"));
        let _ = write_response(&mut stream, &response);
        return false;
    }
    let request: WatcherRequest = match serde_json::from_str(line.trim()) {
        Ok(request) => request,
        Err(error) => {
            let response = error_response(format!("invalid watcher request: {error}"));
            let _ = write_response(&mut stream, &response);
            return false;
        }
    };
    if request.token != token {
        let response = error_response("unauthorized watcher request".to_string());
        let _ = write_response(&mut stream, &response);
        return false;
    }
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
                match std::fs::remove_file(watcher_path(folder)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return respond_and_continue(
                            &mut stream,
                            error_response(format!(
                                "final save completed but watcher endpoint could not be removed: {error}"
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
