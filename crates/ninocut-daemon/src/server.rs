//! Loopback TCP server for the engine daemon.

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Seek, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::jobs::{JobManager, JobSnapshot, RenderJob};
use crate::protocol::{ClientMessage, Request, Response, DAEMON_SCHEMA};
use crate::session::SessionScope;
use crate::{DaemonError, DaemonResult, JobExecutor};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_LOG_ENTRIES: usize = 500;
const MAX_CONCURRENT_CONNECTIONS: usize = 32;
const MAX_REQUEST_READ_TIME: Duration = Duration::from_secs(3);
const READ_POLL_INTERVAL: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const ENDPOINT_TEMP_ATTEMPTS: usize = 16;

static ENDPOINT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub bind: SocketAddr,
    pub endpoint_file: Option<PathBuf>,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Endpoint {
    schema: String,
    port: u16,
    token: String,
    pid: u32,
    version: String,
    started_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: u64,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Serialize)]
struct EngineStatus {
    version: String,
    pid: u32,
    uptime_secs: u64,
    project: Option<String>,
    job: Option<JobSnapshot>,
    jobs_completed: u64,
    jobs_failed: u64,
}

pub struct DaemonServer {
    config: DaemonConfig,
    jobs: JobManager,
    started_at: u64,
    shutdown: Arc<AtomicBool>,
    logs: Arc<Mutex<VecDeque<LogEntry>>>,
    request_counter: AtomicU64,
    /// Optional session discovery directory override for isolated tests.
    sessions_dir: Option<PathBuf>,
}

pub struct DaemonHandle {
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    join: Option<JoinHandle<DaemonResult<()>>>,
}

impl DaemonServer {
    #[must_use]
    pub fn new(config: DaemonConfig, executor: Arc<dyn JobExecutor>) -> Self {
        let started_at = now_secs();
        let logs = Arc::new(Mutex::new(VecDeque::new()));
        let server = Self {
            config,
            jobs: JobManager::new(executor),
            started_at,
            shutdown: Arc::new(AtomicBool::new(false)),
            logs,
            request_counter: AtomicU64::new(1),
            sessions_dir: None,
        };
        server.log("info", "daemon started");
        server
    }

    pub fn start(self) -> DaemonResult<DaemonHandle> {
        let listener = TcpListener::bind(self.config.bind)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        if let Some(path) = &self.config.endpoint_file {
            write_endpoint(path, address, &self.config.token, self.started_at)?;
        }
        let shutdown = Arc::clone(&self.shutdown);
        let shutdown_for_thread = Arc::clone(&shutdown);
        let server = Arc::new(self);
        let join = thread::spawn(move || server.serve(listener, shutdown_for_thread));
        Ok(DaemonHandle {
            address,
            shutdown,
            join: Some(join),
        })
    }

    pub fn run(self) -> DaemonResult<()> {
        let mut handle = self.start()?;
        handle.wait()
    }

    fn serve(
        self: Arc<Self>,
        listener: TcpListener,
        shutdown: Arc<AtomicBool>,
    ) -> DaemonResult<()> {
        let active_connections = Arc::new(AtomicUsize::new(0));
        let result = loop {
            if shutdown.load(Ordering::SeqCst) {
                break Ok(());
            }
            match listener.accept() {
                Ok((stream, _address)) => {
                    if active_connections.load(Ordering::SeqCst) >= MAX_CONCURRENT_CONNECTIONS {
                        self.log(
                            "warn",
                            "connection rejected: concurrent connection limit reached",
                        );
                        drop(stream);
                        continue;
                    }
                    active_connections.fetch_add(1, Ordering::SeqCst);
                    let slot = ConnectionSlot(Arc::clone(&active_connections));
                    let server = Arc::clone(&self);
                    let connection_shutdown = Arc::clone(&shutdown);
                    if let Err(error) = thread::Builder::new()
                        .name("ninocut-daemon-conn".to_string())
                        .spawn(move || {
                            let _slot = slot;
                            if let Err(error) =
                                server.handle_connection(stream, &connection_shutdown)
                            {
                                server.log("warn", format!("connection error: {error}"));
                            }
                        })
                    {
                        self.log(
                            "warn",
                            format!("could not spawn connection worker: {error}"),
                        );
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(error) => break Err(DaemonError::Io(error)),
            }
        };
        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while active_connections.load(Ordering::SeqCst) != 0 && Instant::now() < wait_deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if let Some(path) = &self.config.endpoint_file {
            let _ = fs::remove_file(path);
        }
        self.jobs.shutdown();
        self.log("info", "daemon stopped");
        result
    }

    fn handle_connection(
        &self,
        mut stream: TcpStream,
        shutdown: &AtomicBool,
    ) -> DaemonResult<()> {
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let Some(line) = read_request_line(&mut stream, shutdown)? else {
            return Ok(());
        };
        if line.trim().is_empty() {
            return Ok(());
        }
        let message: ClientMessage = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(error) => {
                self.write_response(
                    &mut stream,
                    &Response::error(format!("invalid request JSON: {error}")),
                )?;
                return Ok(());
            }
        };
        let request_id = self.request_counter.fetch_add(1, Ordering::SeqCst);
        if message.token != self.config.token {
            self.log("warn", format!("request {request_id} rejected: bad token"));
            self.write_response(&mut stream, &Response::error("invalid daemon token"))?;
            return Ok(());
        }

        let response = self.dispatch(message.request);
        self.write_response(&mut stream, &response)?;
        Ok(())
    }

    fn dispatch(&self, request: Request) -> Response {
        match request {
            Request::Ping => Response::ok(json!("pong")),
            Request::Status => Response::ok(json!(self.status())),
            Request::Shutdown => {
                self.shutdown.store(true, Ordering::SeqCst);
                self.log("info", "shutdown requested");
                Response::ok(json!("shutting down"))
            }
            Request::ProjectOpen { path, session_id } => {
                match self.open_project(&path, session_id.as_deref()) {
                    Ok(project) => {
                        self.jobs.set_project(Some(project.clone()));
                        self.log("info", format!("project opened: {project}"));
                        Response::ok(json!({"project": project}))
                    }
                    Err(error) => error_response(&error),
                }
            }
            Request::ProjectClose { session_id } => {
                if let Some(id) = session_id.as_deref() {
                    if let Err(error) = self.scope_for(Some(id)) {
                        return error_response(&error);
                    }
                }
                self.jobs.set_project(None);
                self.log("info", "project closed");
                Response::ok(json!(null))
            }
            Request::RenderStart {
                project,
                output,
                settings,
                session_id,
            } => match self.prepare_render(&project, &output, settings, session_id.as_deref()) {
                Ok(job) => match self.jobs.start(job) {
                    Ok(snapshot) => {
                        self.log("info", format!("render job queued: {}", snapshot.id));
                        Response::ok(json!(snapshot))
                    }
                    Err(error) => error_response(&error),
                },
                Err(error) => error_response(&error),
            },
            Request::RenderStop => match self.jobs.stop() {
                Some(snapshot) => {
                    self.log("info", format!("render job stopping: {}", snapshot.id));
                    Response::ok(json!(snapshot))
                }
                None => Response::error_with_code("invalid_state", "no active render job"),
            },
            Request::RenderStatus => Response::ok(json!(self.jobs.status())),
            Request::Logs { tail } => {
                let limit = tail.unwrap_or(100).min(MAX_LOG_ENTRIES);
                let logs = lock(&self.logs);
                let start = logs.len().saturating_sub(limit);
                let entries: Vec<LogEntry> = logs.iter().skip(start).cloned().collect();
                Response::ok(json!(entries))
            }
            Request::Resources => Response::ok(json!({
                "pid": std::process::id(),
                "uptime_secs": now_secs().saturating_sub(self.started_at),
                "jobs_completed": self.jobs.completed(),
                "jobs_failed": self.jobs.failed(),
                "project": self.jobs.project(),
                "job": self.jobs.status(),
            })),
        }
    }

    fn scope_for(&self, session_id: Option<&str>) -> DaemonResult<SessionScope> {
        match session_id {
            Some(id) => match &self.sessions_dir {
                Some(dir) => SessionScope::for_session_in(dir, id),
                None => SessionScope::for_session(id),
            },
            None => SessionScope::workspace(),
        }
    }

    fn open_project(&self, path: &str, session_id: Option<&str>) -> DaemonResult<String> {
        let scope = self.scope_for(session_id)?;
        let resolved = scope.resolve_path("project", path)?;
        path_string(&resolved, "project")
    }

    fn prepare_render(
        &self,
        project: &str,
        output: &str,
        settings: serde_json::Value,
        session_id: Option<&str>,
    ) -> DaemonResult<RenderJob> {
        let scope = self.scope_for(session_id)?;
        let project_path = scope.resolve_path("project", project)?;
        let output_path = scope.resolve_output(output)?;
        Ok(RenderJob {
            project: path_string(&project_path, "project")?,
            output: path_string(&output_path, "output")?,
            settings,
        })
    }

    fn status(&self) -> EngineStatus {
        EngineStatus {
            version: ninocut_core::VERSION.to_string(),
            pid: std::process::id(),
            uptime_secs: now_secs().saturating_sub(self.started_at),
            project: self.jobs.project(),
            job: self.jobs.status(),
            jobs_completed: self.jobs.completed(),
            jobs_failed: self.jobs.failed(),
        }
    }

    fn log(&self, level: &str, message: impl Into<String>) {
        let mut logs = lock(&self.logs);
        if logs.len() >= MAX_LOG_ENTRIES {
            logs.pop_front();
        }
        logs.push_back(LogEntry {
            timestamp: now_secs(),
            level: level.to_string(),
            message: message.into(),
        });
    }

    fn write_response(&self, stream: &mut TcpStream, response: &Response) -> DaemonResult<()> {
        let mut line = serde_json::to_vec(response)
            .map_err(|error| DaemonError::invalid(format!("cannot serialize response: {error}")))?;
        line.push(b'\n');
        stream.write_all(&line)?;
        stream.flush()?;
        Ok(())
    }
}

fn error_response(error: &DaemonError) -> Response {
    Response::error_with_code(error.code(), error.to_string())
}

fn path_string(path: &Path, field: &str) -> DaemonResult<String> {
    path.to_str().map(str::to_string).ok_or_else(|| {
        DaemonError::invalid(format!(
            "resolved {field} path is not valid UTF-8: {}",
            path.display()
        ))
    })
}

impl DaemonHandle {
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

    /// Wait for the daemon loop to stop without requesting shutdown.
    pub fn wait(&mut self) -> DaemonResult<()> {
        match self.join.take() {
            Some(join) => join
                .join()
                .map_err(|_| DaemonError::invalid("daemon thread panicked"))?,
            None => Ok(()),
        }
    }

    /// Request shutdown and wait for the daemon loop to finish.
    pub fn join(&mut self) -> DaemonResult<()> {
        self.shutdown();
        self.wait()
    }
}

impl Drop for DaemonHandle {
    fn drop(&mut self) {
        self.shutdown();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn read_request_line(
    stream: &mut TcpStream,
    shutdown: &AtomicBool,
) -> DaemonResult<Option<String>> {
    stream.set_read_timeout(Some(READ_POLL_INTERVAL))?;
    let started = Instant::now();
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if shutdown.load(Ordering::SeqCst) {
            return Ok(None);
        }
        if started.elapsed() >= MAX_REQUEST_READ_TIME {
            return Err(DaemonError::invalid("request read timed out"));
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.len() > MAX_REQUEST_BYTES {
                    return Err(DaemonError::invalid("request is too large"));
                }
                if let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
                    buffer.truncate(position);
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(error) => return Err(error.into()),
        }
    }
    let line = String::from_utf8(buffer)
        .map_err(|_| DaemonError::invalid("request is not valid UTF-8"))?;
    Ok(Some(line))
}

struct ConnectionSlot(Arc<AtomicUsize>);

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn write_endpoint(path: &Path, address: SocketAddr, token: &str, started_at: u64) -> DaemonResult<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    if let Some(parent) = parent {
        create_private_parent(parent)?;
    }
    let endpoint = Endpoint {
        schema: DAEMON_SCHEMA.to_string(),
        port: address.port(),
        token: token.to_string(),
        pid: std::process::id(),
        version: ninocut_core::VERSION.to_string(),
        started_at,
    };
    let raw = serde_json::to_string_pretty(&endpoint)
        .map_err(|error| DaemonError::invalid(format!("cannot serialize endpoint: {error}")))?;
    let directory = parent.unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("daemon.json");
    let mut last_error = None;
    for _ in 0..ENDPOINT_TEMP_ATTEMPTS {
        let counter = ENDPOINT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".{name}.tmp-{}-{counter}",
            std::process::id()
        ));
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = match options.open(&temporary) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_error = Some(error);
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        let written = (|| -> std::io::Result<()> {
            file.write_all(raw.as_bytes())?;
            file.sync_all()?;
            file.seek(std::io::SeekFrom::Start(0))?;
            let mut readback = Vec::with_capacity(raw.len());
            file.read_to_end(&mut readback)?;
            if readback.as_slice() != raw.as_bytes() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "temporary endpoint readback did not match written bytes",
                ));
            }
            drop(file);
            fs::rename(&temporary, path)
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&temporary);
            return Err(error.into());
        }
        return Ok(());
    }
    Err(last_error
        .unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "could not allocate endpoint temporary file",
            )
        })
        .into())
}

fn create_private_parent(parent: &Path) -> DaemonResult<()> {
    if parent.as_os_str().is_empty() {
        return Ok(());
    }
    match fs::symlink_metadata(parent) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(DaemonError::invalid(format!(
                "endpoint directory {} is a symlink; symlinks are rejected",
                parent.display()
            )));
        }
        Ok(metadata) if metadata.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(DaemonError::invalid(format!(
                "endpoint parent {} is not a directory",
                parent.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if let Some(grandparent) = parent.parent().filter(|path| !path.as_os_str().is_empty()) {
        create_private_parent(grandparent)?;
    }
    match create_dir_with_mode(parent) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(parent)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(DaemonError::invalid(format!(
                    "endpoint parent {} is not a directory",
                    parent.display()
                )));
            }
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(unix)]
fn create_dir_with_mode(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder.create(path)
}

#[cfg(not(unix))]
fn create_dir_with_mode(path: &Path) -> std::io::Result<()> {
    fs::create_dir(path)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::{DaemonConfig, DaemonServer};
    use crate::jobs::{JobExecutor, JobReporter, RenderJob};
    use crate::protocol::{ClientMessage, Request};

    struct CompletingExecutor;

    impl JobExecutor for CompletingExecutor {
        fn execute(&self, _job: RenderJob, reporter: JobReporter) -> Result<(), String> {
            reporter.set_progress(1.0);
            Ok(())
        }
    }

    fn request(handle: &super::DaemonHandle, token: &str, request: Request) -> serde_json::Value {
        let message = ClientMessage {
            token: token.to_string(),
            request,
        };
        let line = serde_json::to_string(&message).unwrap();
        for attempt in 0..3 {
            let mut stream = TcpStream::connect(handle.address()).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            stream.write_all(line.as_bytes()).unwrap();
            stream.write_all(b"\n").unwrap();
            let mut reader = BufReader::new(stream);
            let mut response = String::new();
            match reader.read_line(&mut response) {
                Ok(read) if read > 0 => return serde_json::from_str(&response).unwrap(),
                Ok(_) | Err(_) if attempt < 2 => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(_) => panic!("daemon closed the connection without a response"),
                Err(error) => panic!("daemon request failed: {error}"),
            }
        }
        unreachable!("request loop returns or panics")
    }

    #[test]
    fn serves_status_and_shutdown_over_tcp() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = std::env::temp_dir().join(format!(
            "ninocut-daemon-{}-{unique}.json",
            std::process::id()
        ));
        let server = DaemonServer::new(
            DaemonConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                endpoint_file: Some(endpoint.clone()),
                token: "test-token".to_string(),
            },
            Arc::new(CompletingExecutor),
        );
        let mut handle = server.start().unwrap();
        let address = handle.address();
        assert!(address.ip().is_loopback());

        let ping = request(&handle, "test-token", Request::Ping);
        assert_eq!(ping["ok"], true);

        let rejected = request(&handle, "wrong", Request::Status);
        assert_eq!(rejected["ok"], false);

        let started = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "project.json".to_string(),
                output: "out.mp4".to_string(),
                settings: json!({}),
                session_id: None,
            },
        );
        assert_eq!(started["ok"], true);
        assert_eq!(started["data"]["state"], "queued");

        std::thread::sleep(Duration::from_millis(100));
        let status = request(&handle, "test-token", Request::Status);
        assert_eq!(status["ok"], true);
        assert_eq!(status["data"]["jobs_completed"], 1);

        let shutdown = request(&handle, "test-token", Request::Shutdown);
        assert_eq!(shutdown["ok"], true);
        handle.join().unwrap();
        assert!(!endpoint.exists());
    }

    #[test]
    fn slow_client_does_not_block_other_requests_or_shutdown() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let endpoint = std::env::temp_dir().join(format!(
            "ninocut-daemon-slow-{}-{unique}.json",
            std::process::id()
        ));
        let server = DaemonServer::new(
            DaemonConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                endpoint_file: Some(endpoint.clone()),
                token: "test-token".to_string(),
            },
            Arc::new(CompletingExecutor),
        );
        let mut handle = server.start().unwrap();
        let mut slow = TcpStream::connect(handle.address()).unwrap();
        slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        slow.write_all(b"{\"token\":\"test-token\",\"request\":{")
            .unwrap();
        slow.flush().unwrap();
        std::thread::sleep(Duration::from_millis(60));

        let started = Instant::now();
        let ping = request(&handle, "test-token", Request::Ping);
        assert_eq!(ping["ok"], true);
        let status = request(&handle, "test-token", Request::Status);
        assert_eq!(status["ok"], true);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "slow client blocked status: {:?}",
            started.elapsed()
        );
        let shutdown = request(&handle, "test-token", Request::Shutdown);
        assert_eq!(shutdown["ok"], true);
        handle.join().unwrap();
        assert!(!endpoint.exists());
    }

    #[test]
    fn slow_client_is_closed_after_total_read_deadline() {
        let server = DaemonServer::new(
            DaemonConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                endpoint_file: None,
                token: "test-token".to_string(),
            },
            Arc::new(CompletingExecutor),
        );
        let mut handle = server.start().unwrap();
        let mut slow = TcpStream::connect(handle.address()).unwrap();
        slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        slow.write_all(b"{\"token\"").unwrap();
        slow.flush().unwrap();
        let started = Instant::now();
        let mut buffer = [0u8; 64];
        let read = loop {
            match slow.read(&mut buffer) {
                Ok(0) => break Ok(0),
                Ok(read) => break Ok(read),
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    if started.elapsed() > Duration::from_secs(5) {
                        break Err(error);
                    }
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => break Err(error),
            }
        };
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "slow client was not closed within the bounded deadline: {elapsed:?}"
        );
        match read {
            Ok(0) => {}
            Ok(read) => panic!("unexpected response bytes from slow client: {read}"),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::BrokenPipe
                ) => {}
            Err(error) => panic!("unexpected slow client read error: {error}"),
        }
        let shutdown = request(&handle, "test-token", Request::Shutdown);
        assert_eq!(shutdown["ok"], true);
        handle.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn endpoint_file_and_created_parent_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-daemon-perms-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = root.join("run").join("daemon.json");
        let server = DaemonServer::new(
            DaemonConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                endpoint_file: Some(endpoint.clone()),
                token: "test-token".to_string(),
            },
            Arc::new(CompletingExecutor),
        );
        let mut handle = server.start().unwrap();
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path).unwrap().permissions().mode() & 0o777
        };
        assert_eq!(mode(&endpoint), 0o600);
        assert_eq!(mode(endpoint.parent().unwrap()), 0o700);
        let ping = request(&handle, "test-token", Request::Ping);
        assert_eq!(ping["ok"], true);
        let rejected = request(&handle, "wrong", Request::Status);
        assert_eq!(rejected["ok"], false);
        let shutdown = request(&handle, "test-token", Request::Shutdown);
        assert_eq!(shutdown["ok"], true);
        handle.join().unwrap();
        assert!(!endpoint.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    struct RecordingExecutor {
        jobs: Arc<std::sync::Mutex<Vec<(String, String)>>>,
    }

    impl JobExecutor for RecordingExecutor {
        fn execute(&self, job: RenderJob, reporter: JobReporter) -> Result<(), String> {
            self.jobs
                .lock()
                .expect("recording lock")
                .push((job.project, job.output));
            reporter.set_progress(0.5);
            Ok(())
        }
    }

    fn temp_root(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-daemon-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_test_session(
        sessions: &std::path::Path,
        folder: &std::path::Path,
        id: &str,
        lock_id: &str,
    ) {
        std::fs::create_dir_all(sessions).unwrap();
        let index = json!({
            "schema": "ninocut.session/v3",
            "id": id,
            "folder": folder,
        });
        std::fs::write(
            sessions.join(format!("{id}.json")),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();
        let meta = folder.join(".ninocut");
        std::fs::create_dir_all(&meta).unwrap();
        let lock = json!({
            "schema": "ninocut.session/v3",
            "id": lock_id,
        });
        std::fs::write(meta.join("active.json"), serde_json::to_vec(&lock).unwrap()).unwrap();
    }

    #[test]
    fn session_scoped_requests_are_validated_and_contained() {
        let root = temp_root("session-scope");
        let sessions = root.join("sessions");
        let folder = root.join("folder");
        let mismatch_folder = root.join("mismatch-folder");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&mismatch_folder).unwrap();
        std::fs::write(folder.join("scene.json"), b"{}").unwrap();
        write_test_session(&sessions, &folder, "session-valid", "session-valid");
        write_test_session(
            &sessions,
            &mismatch_folder,
            "session-mismatch",
            "session-other",
        );

        let jobs = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut server = DaemonServer::new(
            DaemonConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                endpoint_file: None,
                token: "test-token".to_string(),
            },
            Arc::new(RecordingExecutor {
                jobs: Arc::clone(&jobs),
            }),
        );
        server.sessions_dir = Some(sessions);
        let mut handle = server.start().unwrap();

        let opened = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: "scene.json".to_string(),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(opened["ok"], true, "open valid session: {opened}");
        let opened_path = opened["data"]["project"].as_str().expect("project path");
        assert_eq!(
            std::fs::canonicalize(opened_path).unwrap(),
            std::fs::canonicalize(folder.join("scene.json")).unwrap()
        );

        let unknown = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: "scene.json".to_string(),
                session_id: Some("session-missing".to_string()),
            },
        );
        assert_eq!(unknown["ok"], false);
        assert_eq!(unknown["error_code"], "not_found", "{unknown}");

        let invalid_id = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: "scene.json".to_string(),
                session_id: Some("../escape".to_string()),
            },
        );
        assert_eq!(invalid_id["ok"], false);
        assert_eq!(invalid_id["error_code"], "invalid_argument", "{invalid_id}");

        let mismatched = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: "scene.json".to_string(),
                session_id: Some("session-mismatch".to_string()),
            },
        );
        assert_eq!(mismatched["ok"], false);
        assert_eq!(mismatched["error_code"], "invalid_state", "{mismatched}");

        let traversal_open = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: "../outside.json".to_string(),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(traversal_open["ok"], false);
        assert_eq!(traversal_open["error_code"], "invalid_state", "{traversal_open}");
        assert!(
            traversal_open["error"]
                .as_str()
                .is_some_and(|message| message.contains("outside")),
            "{traversal_open}"
        );

        let outside_open = request(
            &handle,
            "test-token",
            Request::ProjectOpen {
                path: root.join("outside.json").to_string_lossy().to_string(),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(outside_open["ok"], false);
        assert_eq!(outside_open["error_code"], "invalid_state", "{outside_open}");

        let started = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: "out.mp4".to_string(),
                settings: json!({}),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(started["ok"], true, "valid render start: {started}");
        let mut completed = false;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let status = request(&handle, "test-token", Request::Status);
            if status["data"]["jobs_completed"] == 1 {
                completed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(completed, "valid render did not complete");
        {
            let recorded = jobs.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert_eq!(
                std::fs::canonicalize(&recorded[0].0).unwrap(),
                std::fs::canonicalize(folder.join("scene.json")).unwrap()
            );
            let output_parent = std::path::Path::new(&recorded[0].1)
                .parent()
                .expect("output parent");
            assert_eq!(
                std::fs::canonicalize(output_parent).unwrap(),
                std::fs::canonicalize(&folder).unwrap()
            );
        }

        let outside_output = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: "../outside.mp4".to_string(),
                settings: json!({}),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(outside_output["ok"], false);
        assert_eq!(outside_output["error_code"], "invalid_state", "{outside_output}");
        assert!(
            outside_output["error"]
                .as_str()
                .is_some_and(|message| message.contains("outside")),
            "{outside_output}"
        );

        let absolute_output = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: root.join("outside.mp4").to_string_lossy().to_string(),
                settings: json!({}),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(absolute_output["ok"], false);
        assert_eq!(
            absolute_output["error_code"], "invalid_state",
            "{absolute_output}"
        );

        let folder_output = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: ".".to_string(),
                settings: json!({}),
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(folder_output["ok"], false);
        assert_eq!(folder_output["error_code"], "invalid_argument", "{folder_output}");

        let unknown_render = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: "out.mp4".to_string(),
                settings: json!({}),
                session_id: Some("session-missing".to_string()),
            },
        );
        assert_eq!(unknown_render["ok"], false);
        assert_eq!(unknown_render["error_code"], "not_found", "{unknown_render}");

        let workspace_escape = request(
            &handle,
            "test-token",
            Request::RenderStart {
                project: "scene.json".to_string(),
                output: "../escape.mp4".to_string(),
                settings: json!({}),
                session_id: None,
            },
        );
        assert_eq!(workspace_escape["ok"], false, "{workspace_escape}");

        let close_unknown = request(
            &handle,
            "test-token",
            Request::ProjectClose {
                session_id: Some("session-missing".to_string()),
            },
        );
        assert_eq!(close_unknown["ok"], false);
        let close_valid = request(
            &handle,
            "test-token",
            Request::ProjectClose {
                session_id: Some("session-valid".to_string()),
            },
        );
        assert_eq!(close_valid["ok"], true);
        let status = request(&handle, "test-token", Request::Status);
        assert_eq!(status["data"]["project"], serde_json::Value::Null);

        let shutdown = request(&handle, "test-token", Request::Shutdown);
        assert_eq!(shutdown["ok"], true);
        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}