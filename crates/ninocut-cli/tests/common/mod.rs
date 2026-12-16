//! Shared integration-test helper: an isolated project folder with a live
//! session, a private discovery index, and env propagation.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn unique_root(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after 1970")
        .as_nanos();
    let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-{label}-{}-{unique}-{counter}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create temp test root");
    root
}

pub fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON stdout: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

pub fn display_canonical(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        let text = resolved.to_string_lossy();
        if let Some(rest) = text.strip_prefix("\\\\?\\") {
            return rest.to_string();
        }
    }
    resolved.display().to_string()
}

pub fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "command failed: {value}");
    &value["data"]
}

pub struct TestSession {
    pub root: PathBuf,
    pub folder: PathBuf,
    pub sessions: PathBuf,
    pub id: String,
}

impl TestSession {
    pub fn new(label: &str) -> Self {
        let root = unique_root(label);
        Self::start_at(&root, None)
    }

    pub fn start_at(root: &Path, id: Option<&str>) -> Self {
        let folder = root.to_path_buf();
        let sessions = root.join(".test-sessions");
        let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
        command.env("NINOCUT_SESSIONS_DIR", &sessions);
        command.args(["session", "start", "--folder", folder.to_str().expect("folder path UTF-8")]);
        if let Some(id) = id {
            command.args(["--id", id]);
        }
        command.arg("--json");
        let output = command.output().expect("start test session");
        let value = json(&output);
        let data = ok(&value);
        let id = data["id"].as_str().expect("session id").to_string();
        Self {
            root: root.to_path_buf(),
            folder,
            sessions,
            id,
        }
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
        command.env("NINOCUT_SESSIONS_DIR", &self.sessions);
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("run ninocut")
    }

    pub fn run_json(&self, args: &[&str]) -> Value {
        json(&self.run(args))
    }

    pub fn run_session(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .arg("--session-id")
            .arg(&self.id)
            .output()
            .expect("run ninocut session command")
    }

    pub fn run_session_json(&self, args: &[&str]) -> Value {
        json(&self.run_session(args))
    }
}

impl Drop for TestSession {
    fn drop(&mut self) {
        let _ = self
            .command()
            .args(["session", "stop", "--id", &self.id, "--json"])
            .output();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
