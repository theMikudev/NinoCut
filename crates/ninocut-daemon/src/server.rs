//! Loopback TCP server for the engine daemon.

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::jobs::{JobManager, JobSnapshot};
use crate::protocol::{ClientMessage, Request, Response, DAEMON_SCHEMA};
use crate::{DaemonError, DaemonResult, JobExecutor};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_LOG_ENTRIES: usize = 500;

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
        let join = thread::spawn(move || self.serve(listener, shutdown_for_thread));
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
        self,
        listener: TcpListener,
        shutdown: Arc<AtomicBool>,
    ) -> DaemonResult<()> {
        let result = loop {
            if shutdown.load(Ordering::SeqCst) {
                break Ok(());
            }
            match listener.accept() {
                Ok((stream, _address)) => {
                    if let Err(error) = self.handle_connection(stream) {
                        self.log("warn", format!("connection error: {error}"));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(error) => break Err(DaemonError::Io(error)),
            }
        };
        if let Some(path) = &self.config.endpoint_file {
            let _ = fs::remove_file(path);
        }
        self.jobs.shutdown();
        self.log("info", "daemon stopped");
        result
    }

    fn handle_connection(&self, mut stream: TcpStream) -> DaemonResult<()> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        // Cap the reader before parsing so an oversized line cannot allocate
        // unbounded memory ahead of the size check.
        let mut reader =
            BufReader::new(stream.try_clone()?).take(MAX_REQUEST_BYTES as u64 + 1);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.len() > MAX_REQUEST_BYTES {
            return Err(DaemonError::invalid("request is too large"));
        }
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
            Request::ProjectOpen { path, .. } => {
                if path.trim().is_empty() {
                    return Response::error("project path must not be empty");
                }
                self.jobs.set_project(Some(path.clone()));
                self.log("info", format!("project opened: {path}"));
                Response::ok(json!({"project": path}))
            }
            Request::ProjectClose { .. } => {
                self.jobs.set_project(None);
                self.log("info", "project closed");
                Response::ok(json!(null))
            }
            Request::RenderStart {
                project,
                output,
                settings,
                ..
            } => match self.jobs.start(crate::jobs::RenderJob {
                project,
                output,
                settings,
            }) {
                Ok(snapshot) => {
                    self.log("info", format!("render job queued: {}", snapshot.id));
                    Response::ok(json!(snapshot))
                }
                Err(error) => Response::error(error.to_string()),
            },
            Request::RenderStop => match self.jobs.stop() {
                Some(snapshot) => {
                    self.log("info", format!("render job stopping: {}", snapshot.id));
                    Response::ok(json!(snapshot))
                }
                None => Response::error("no active render job"),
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

fn write_endpoint(path: &Path, address: SocketAddr, token: &str, started_at: u64) -> DaemonResult<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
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
    fs::write(path, raw)?;
    Ok(())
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
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::sync::Arc;
    use std::time::Duration;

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
}