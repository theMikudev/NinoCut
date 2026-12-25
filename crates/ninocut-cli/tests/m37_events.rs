//! M37 live agent event stream coverage for `ninocut events`.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use common::{display_canonical, json, ok, unique_root, TestSession};
use ninocut_core::{Color, NodeId, Vec2, Vec3};
use ninocut_daemon::{ClientMessage, Request};
use ninocut_scene::{Node, Scene};
use serde_json::{json as json_value, Value};
use sha2::{Digest, Sha256};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn validate_event(event: &Value) {
    ninocut_schemas::validate_document("event", event)
        .unwrap_or_else(|error| panic!("event does not match ninocut.event/v1: {error}\nevent: {event}"));
}

fn atomic_write(path: &Path, bytes: &[u8]) {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let temp = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    std::fs::write(&temp, bytes).expect("write temporary test file");
    std::fs::rename(&temp, path).expect("replace test file atomically");
}

fn write_scene(path: &Path, width: f32, height: f32) -> Scene {
    let mut scene = Scene::new(width, height, Color::from_srgba8(10, 20, 30, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("bg").expect("node id"), Vec2::new(width, height));
    node.material.fill = Some(Color::from_srgba8(20, 40, 60, 255));
    scene.add_node(node).expect("add node");
    let raw = scene.to_json_pretty().expect("serialize scene");
    atomic_write(path, raw.as_bytes());
    scene
}

fn error_code(output: &Output) -> String {
    let value = json(output);
    assert_eq!(value["schema"], "ninocut.cli/v1", "envelope: {value}");
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    value["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("missing error code in {value}"))
        .to_string()
}

struct Harness {
    root: PathBuf,
    sessions: PathBuf,
    endpoint: PathBuf,
}

impl Harness {
    fn new(label: &str) -> Self {
        let root = unique_root(label);
        let sessions = root.join(".test-sessions");
        let endpoint = root.join("run").join("daemon.json");
        Self {
            root,
            sessions,
            endpoint,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
        command.current_dir(&self.root);
        command.env("NINOCUT_SESSIONS_DIR", &self.sessions);
        command.env("NINOCUT_DAEMON_ENDPOINT", &self.endpoint);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("run ninocut")
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if self.endpoint.is_file() {
            let _ = self.command().args(["stop", "--json"]).output();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn session_command(session: &TestSession, endpoint: &Path) -> Command {
    let mut command = session.command();
    command.env("NINOCUT_DAEMON_ENDPOINT", endpoint);
    command
}

struct FollowStream {
    child: Child,
    lines: Receiver<String>,
    stdout_reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<String>>,
}

impl FollowStream {
    fn spawn(mut command: Command) -> Self {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().expect("spawn follow process");
        let stdout = child.stdout.take().expect("stdout pipe");
        let stderr = child.stderr.take().expect("stderr pipe");
        let (sender, receiver) = mpsc::channel();
        let stdout_reader = thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                match line {
                    Ok(line) => {
                        if sender.send(line).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let stderr_reader = thread::spawn(move || {
            let mut stderr = stderr;
            let mut text = String::new();
            let _ = stderr.read_to_string(&mut text);
            text
        });
        Self {
            child,
            lines: receiver,
            stdout_reader: Some(stdout_reader),
            stderr_reader: Some(stderr_reader),
        }
    }

    fn recv_line(&self, timeout: Duration) -> Option<String> {
        match self.lines.recv_timeout(timeout) {
            Ok(line) => Some(line),
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => None,
        }
    }

    fn recv_event(&self, timeout: Duration) -> Option<Value> {
        let line = self.recv_line(timeout)?;
        let value: Value = serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("invalid JSON stream line {line:?}: {error}"));
        validate_event(&value);
        Some(value)
    }

    fn wait_exit(&mut self, timeout: Duration) -> ExitStatus {
        let started = Instant::now();
        loop {
            match self.child.try_wait().expect("try_wait") {
                Some(status) => return status,
                None if started.elapsed() >= timeout => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    panic!("follow process did not exit within {timeout:?}");
                }
                None => thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn finish(mut self, timeout: Duration) -> (ExitStatus, Vec<Value>, String) {
        let status = self.wait_exit(timeout);
        if let Some(handle) = self.stdout_reader.take() {
            let _ = handle.join();
        }
        let stderr = self
            .stderr_reader
            .take()
            .map(|handle| handle.join().unwrap_or_default())
            .unwrap_or_default();
        let mut events = Vec::new();
        while let Ok(line) = self.lines.try_recv() {
            let value: Value = serde_json::from_str(&line)
                .unwrap_or_else(|error| panic!("invalid JSON stream line {line:?}: {error}"));
            validate_event(&value);
            events.push(value);
        }
        (status, events, stderr)
    }
}

impl Drop for FollowStream {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(handle) = self.stdout_reader.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.stderr_reader.take() {
            let _ = handle.join();
        }
    }
}

fn wait_child_timeout(child: &mut Child, timeout: Duration) -> ExitStatus {
    let started = Instant::now();
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return status,
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child process did not exit within {timeout:?}");
            }
            None => thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn evidence_manifest(
    frame: u64,
    crops: &[(&str, &str, &str, Option<&str>)],
) -> Value {
    let items: Vec<Value> = crops
        .iter()
        .enumerate()
        .map(|(index, (code, severity, message, object))| {
            let mut item = json_value!({
                "index": index,
                "code": code,
                "severity": severity,
                "message": message,
                "file": format!("issue-{index}.png"),
                "relative_path": format!("issue-{index}.png"),
                "bounds": {"x": 0, "y": 0, "width": 1, "height": 1},
                "bounds_source": "issue_bounds"
            });
            if let Some(object) = object {
                item["object_id"] = json_value!(object);
                item["related_object_ids"] = json_value!([object]);
            }
            item
        })
        .collect();
    let count = crops.len();
    json_value!({
        "schema": "ninocut.evidence/v1",
        "frame_index": frame,
        "width": 16,
        "height": 16,
        "metrics": {"phash": "0000000000000000", "mean_luma": 0.0},
        "links": {"manifest": "evidence.json", "full_frame": "frame.png"},
        "crops": items,
        "skipped": [],
        "summary": {
            "issues": count,
            "errors": 0,
            "warnings": count,
            "infos": 0,
            "crops": count,
            "skipped": 0,
            "max_crops": 64
        }
    })
}

#[test]
fn snapshot_event_schema_sequence_determinism_and_human_output() {
    let harness = Harness::new("events-snapshot");
    let path = harness.root.join("scene.json");
    let scene = write_scene(&path, 64.0, 36.0);
    let bytes = std::fs::read(&path).expect("read scene");
    let revision = sha256_hex(&bytes);
    let expected_scene_hash = scene.content_hash_hex().expect("scene hash");
    let display = display_canonical(&path);
    let project = path.to_str().expect("path UTF-8");

    let first = harness.run(&["events", "--json", "--project", project]);
    assert!(
        first.status.success(),
        "events snapshot failed: stdout={} stderr={}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        first.stderr.is_empty(),
        "unexpected stderr noise: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let envelope = json(&first);
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "events");
    let data = ok(&envelope);
    assert_eq!(data["follow"], false);
    assert_eq!(data["count"], 1);
    assert_eq!(data["since"], 0);
    assert_eq!(data["last_sequence"], 1);
    assert_eq!(data["truncated"], false);
    let events = data["events"].as_array().expect("events array");
    assert_eq!(events.len(), 1);
    let event = &events[0];
    validate_event(event);
    assert_eq!(event["schema"], "ninocut.event/v1");
    assert_eq!(event["sequence"], 1);
    assert_eq!(event["event"], "project.updated");
    assert_eq!(event["source"], "project");
    let payload = &event["payload"];
    assert_eq!(payload["path"], display);
    assert_eq!(payload["exists"], true);
    assert_eq!(payload["valid"], true);
    assert_eq!(payload["revision"], revision);
    assert_eq!(payload["scene_hash"], expected_scene_hash);
    assert_eq!(payload["byte_length"], bytes.len() as u64);
    assert!(payload.get("timestamp").is_none());
    assert_eq!(data["sources"]["project"]["paths"], json_value!([display]));
    assert_eq!(data["sources"]["daemon"]["available"], false);
    assert!(data["limits"]["snapshot_max_events"].as_u64().is_some());

    let second = harness.run(&["events", "--json", "--project", project]);
    assert_eq!(
        first.stdout, second.stdout,
        "repeated snapshot over unchanged state must be byte-identical"
    );

    let since = harness.run(&["events", "--json", "--project", project, "--since", "41"]);
    let since_envelope = json(&since);
    let since_data = ok(&since_envelope);
    assert_eq!(since_data["events"][0]["sequence"], 42);
    assert_eq!(since_data["last_sequence"], 42);

    let human = harness.run(&["events", "--project", project]);
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("[1] project.updated"), "human output: {human_text}");
    assert!(human_text.contains(&revision), "human output missing revision: {human_text}");

    let empty = harness.run(&["events"]);
    assert!(empty.status.success());
    assert_eq!(String::from_utf8_lossy(&empty.stdout).trim(), "no events");
}

#[test]
fn follow_project_change_emits_once_and_stops_at_max_events() {
    let harness = Harness::new("events-follow");
    let path = harness.root.join("scene.json");
    write_scene(&path, 64.0, 36.0);
    let project = path.to_str().expect("path UTF-8");
    let mut command = harness.command();
    command.args([
        "events",
        "--follow",
        "--json",
        "--project",
        project,
        "--interval-ms",
        "25",
        "--max-events",
        "2",
        "--since",
        "7",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "follow must not emit initial baseline events"
    );

    let second_scene = write_scene(&path, 80.0, 36.0);
    let first_event = stream
        .recv_event(Duration::from_secs(8))
        .expect("project.updated after first change");
    assert_eq!(first_event["schema"], "ninocut.event/v1");
    assert_eq!(first_event["sequence"], 8);
    assert_eq!(first_event["event"], "project.updated");
    assert_eq!(first_event["source"], "project");
    let bytes = std::fs::read(&path).expect("read changed scene");
    assert_eq!(first_event["payload"]["revision"], sha256_hex(&bytes));
    assert_eq!(
        first_event["payload"]["scene_hash"],
        second_scene.content_hash_hex().expect("scene hash")
    );

    atomic_write(&path, &bytes);
    assert!(
        stream.recv_line(Duration::from_millis(350)).is_none(),
        "identical rewrite must not emit duplicate project.updated"
    );

    let third_scene = write_scene(&path, 96.0, 36.0);
    let second_event = stream
        .recv_event(Duration::from_secs(8))
        .expect("project.updated after second change");
    assert_eq!(second_event["sequence"], 9);
    assert_eq!(second_event["event"], "project.updated");
    assert_eq!(
        second_event["payload"]["scene_hash"],
        third_scene.content_hash_hex().expect("scene hash")
    );
    let (status, extra, stderr) = stream.finish(Duration::from_secs(8));
    assert!(status.success(), "follow exit: {status:?} stderr={stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(extra.is_empty(), "unexpected extra events: {extra:?}");
}

#[test]
fn follow_stops_cleanly_when_stdout_closes() {
    let harness = Harness::new("events-closed-stdout");
    let path = harness.root.join("scene.json");
    write_scene(&path, 32.0, 32.0);
    let project = path.to_str().expect("path UTF-8");
    let mut command = harness.command();
    command.args([
        "events",
        "--follow",
        "--json",
        "--project",
        project,
        "--interval-ms",
        "25",
    ]);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn follow");
    let stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    thread::sleep(Duration::from_millis(250));
    drop(stdout);
    write_scene(&path, 48.0, 32.0);
    let status = wait_child_timeout(&mut child, Duration::from_secs(8));
    let mut stderr_text = String::new();
    let _ = stderr.read_to_string(&mut stderr_text);
    assert!(
        status.success(),
        "closed-stdout follow must exit cleanly: {status:?} stderr={stderr_text}"
    );
    assert!(stderr_text.is_empty(), "unexpected stderr: {stderr_text}");
}

#[test]
fn session_state_updates_follow_and_session_gone_stops_cleanly() {
    let session = TestSession::new("events-session");
    let endpoint = session.root.join("daemon-absent.json");
    let created = json(&session.run_session(&["project", "create", "EventProj", "--json"]));
    let project = ok(&created)["project"]
        .as_str()
        .expect("project path")
        .to_string();

    let snapshot_output = session_command(&session, &endpoint)
        .args(["events", "--json", "--session-id", &session.id])
        .output()
        .expect("run snapshot");
    assert!(
        snapshot_output.status.success(),
        "events session snapshot failed: stdout={} stderr={}",
        String::from_utf8_lossy(&snapshot_output.stdout),
        String::from_utf8_lossy(&snapshot_output.stderr)
    );
    assert!(snapshot_output.stderr.is_empty());
    let snapshot = json(&snapshot_output);
    let data = ok(&snapshot);
    let events = data["events"].as_array().expect("events array");
    for event in events {
        validate_event(event);
    }
    let session_event = events
        .iter()
        .find(|event| event["event"] == "session.updated")
        .expect("session.updated event");
    assert_eq!(session_event["source"], "session");
    assert_eq!(session_event["payload"]["session_id"], session.id);
    assert_eq!(
        session_event["payload"]["project"].as_str().expect("project path"),
        display_canonical(Path::new(&project)).as_str()
    );
    let project_event = events
        .iter()
        .find(|event| event["event"] == "project.updated")
        .expect("project.updated event");
    assert_eq!(
        project_event["payload"]["path"].as_str().expect("payload path"),
        display_canonical(Path::new(&project)).as_str()
    );
    let project_bytes = std::fs::read(&project).expect("read project");
    assert_eq!(project_event["payload"]["revision"], sha256_hex(&project_bytes));

    let mut command = session_command(&session, &endpoint);
    command.args([
        "events",
        "--follow",
        "--json",
        "--session-id",
        &session.id,
        "--interval-ms",
        "25",
        "--max-events",
        "1",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "follow baseline must be silent"
    );
    let update = session.run_session(&[
        "session",
        "update",
        "--id",
        &session.id,
        "--label",
        "renamed-events",
        "--json",
    ]);
    assert!(
        update.status.success(),
        "session update failed: {}",
        String::from_utf8_lossy(&update.stderr)
    );
    let event = stream
        .recv_event(Duration::from_secs(8))
        .expect("session.updated after label change");
    assert_eq!(event["sequence"], 1);
    assert_eq!(event["event"], "session.updated");
    assert_eq!(event["source"], "session");
    assert_eq!(event["payload"]["session_id"], session.id);
    assert_eq!(event["payload"]["label"], "renamed-events");
    assert!(event["payload"]["seq"].as_u64().expect("seq") >= 1);
    let (status, extra, stderr) = stream.finish(Duration::from_secs(8));
    assert!(status.success(), "session update follow exit: {status:?} stderr={stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(extra.is_empty(), "unexpected extra events: {extra:?}");

    let mut command = session_command(&session, &endpoint);
    command.args([
        "events",
        "--follow",
        "--json",
        "--session-id",
        &session.id,
        "--interval-ms",
        "25",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "second follow baseline must be silent"
    );
    let stopped = session.run_session(&["session", "stop", "--id", &session.id, "--json"]);
    assert!(
        stopped.status.success(),
        "session stop failed: {}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let (status, events, stderr) = stream.finish(Duration::from_secs(10));
    assert!(
        status.success(),
        "session-gone follow must exit cleanly: {status:?} stderr={stderr}"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    for event in &events {
        validate_event(event);
        assert_eq!(event["event"], "session.updated");
    }
}

#[test]
fn session_follow_invalid_state_errors_and_missing_session_stops_cleanly() {
    let session = TestSession::new("events-session-state");
    let endpoint = session.root.join("daemon-absent.json");
    let created = json(&session.run_session(&["project", "create", "StateProj", "--json"]));
    assert!(ok(&created)["project"].as_str().is_some());
    let index_file = session.sessions.join(format!("{}.json", session.id));
    let original_index = std::fs::read(&index_file).expect("read session index");

    let mut command = session_command(&session, &endpoint);
    command.args([
        "events",
        "--follow",
        "--json",
        "--session-id",
        &session.id,
        "--interval-ms",
        "25",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "invalid-state follow baseline must be silent"
    );
    std::fs::write(&index_file, b"{broken").expect("corrupt session index");
    let (status, events, stderr) = stream.finish(Duration::from_secs(10));
    assert!(
        !status.success(),
        "invalid session state must exit nonzero: {status:?}"
    );
    assert!(events.is_empty(), "unexpected events: {events:?}");
    assert!(
        stderr.contains("invalid_state"),
        "expected typed invalid_state stream error, got: {stderr}"
    );
    std::fs::write(&index_file, &original_index).expect("restore session index");

    let mut command = session_command(&session, &endpoint);
    command.args([
        "events",
        "--follow",
        "--json",
        "--session-id",
        &session.id,
        "--interval-ms",
        "25",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "missing-session follow baseline must be silent"
    );
    std::fs::remove_file(&index_file).expect("remove session index");
    let (status, events, stderr) = stream.finish(Duration::from_secs(10));
    assert!(
        status.success(),
        "missing session follow must stop cleanly: {status:?} stderr={stderr}"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(events.is_empty(), "unexpected events: {events:?}");
    std::fs::write(&index_file, &original_index).expect("restore session index before cleanup");
}

#[test]
fn inspect_warnings_from_saved_evidence_snapshot_bounded_and_deduped_follow() {
    let harness = Harness::new("events-evidence");
    let directory = harness.root.join("evidence");
    std::fs::create_dir_all(&directory).expect("create evidence dir");
    let manifest_path = directory.join("evidence.json");
    let manifest = evidence_manifest(
        3,
        &[
            ("empty_frame", "warning", "first issue", Some("node-a")),
            ("overlap", "error", "second issue", None),
        ],
    );
    atomic_write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest)
            .expect("manifest JSON")
            .as_bytes(),
    );
    let directory_arg = directory.to_str().expect("path UTF-8");

    let output = harness.run(&["events", "--json", "--evidence", directory_arg]);
    assert!(
        output.status.success(),
        "events evidence snapshot failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let envelope = json(&output);
    let data = ok(&envelope);
    assert_eq!(data["follow"], false);
    let events = data["events"].as_array().expect("events array");
    assert_eq!(events.len(), 2, "events: {events:?}");
    for event in events {
        validate_event(event);
        assert_eq!(event["event"], "inspect.warning");
        assert_eq!(event["source"], "inspect");
        assert_eq!(event["payload"]["source"], "evidence_manifest");
        assert_eq!(event["payload"]["kind"], "evidence_crop");
    }
    assert_eq!(events[0]["sequence"], 1);
    assert_eq!(events[1]["sequence"], 2);
    assert_eq!(events[0]["payload"]["frame"], 3);
    assert_eq!(events[0]["payload"]["node"], "node-a");
    assert_eq!(events[0]["payload"]["severity"], "warning");
    assert_eq!(events[0]["payload"]["code"], "empty_frame");
    assert_eq!(events[0]["payload"]["message"], "first issue");
    assert_eq!(
        events[0]["payload"]["path"],
        display_canonical(&manifest_path)
    );
    assert_eq!(events[1]["payload"]["node"], Value::Null);
    assert_eq!(events[1]["payload"]["severity"], "error");

    let limited_output = harness.run(&[
        "events",
        "--json",
        "--evidence",
        directory_arg,
        "--max-events",
        "1",
    ]);
    assert!(limited_output.status.success());
    let limited = json(&limited_output);
    let limited_data = ok(&limited);
    assert_eq!(limited_data["count"], 1);
    assert_eq!(limited_data["truncated"], true);
    assert_eq!(limited_data["events"].as_array().expect("events").len(), 1);

    let mut command = harness.command();
    command.args([
        "events",
        "--follow",
        "--json",
        "--evidence",
        directory_arg,
        "--interval-ms",
        "25",
        "--max-events",
        "1",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "follow baseline must be silent"
    );
    atomic_write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest)
            .expect("manifest JSON")
            .as_bytes(),
    );
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "identical manifest rewrite must not duplicate inspect warnings"
    );
    let changed = evidence_manifest(
        3,
        &[
            ("empty_frame", "warning", "first issue", Some("node-a")),
            ("overlap", "error", "second issue", None),
            ("missing_asset", "error", "new issue", Some("node-b")),
        ],
    );
    atomic_write(
        &manifest_path,
        serde_json::to_string_pretty(&changed)
            .expect("changed manifest JSON")
            .as_bytes(),
    );
    let event = stream
        .recv_event(Duration::from_secs(8))
        .expect("inspect.warning for new evidence issue");
    assert_eq!(event["sequence"], 1);
    assert_eq!(event["event"], "inspect.warning");
    assert_eq!(event["payload"]["message"], "new issue");
    assert_eq!(event["payload"]["node"], "node-b");
    let (status, extra, stderr) = stream.finish(Duration::from_secs(8));
    assert!(status.success(), "evidence follow exit: {status:?} stderr={stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(extra.is_empty(), "unexpected extra events: {extra:?}");
}

#[test]
fn inspect_warning_events_from_saved_inspection_report_follow() {
    let session = TestSession::new("events-inspect-report");
    let endpoint = session.root.join("daemon-absent.json");
    let scene_path = session.root.join("scene.json");
    let mut scene = Scene::new(64.0, 64.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("offscreen").expect("node id"), Vec2::new(20.0, 20.0));
    node.transform.position = Vec3::new(200.0, 200.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(255, 255, 255, 255));
    scene.add_node(node).expect("add node");
    std::fs::write(&scene_path, scene.to_json_pretty().expect("scene JSON"))
        .expect("write scene");
    let report_path = session.root.join("report.json");
    let inspect = session
        .command()
        .args([
            "inspect",
            "--project",
            scene_path.to_str().expect("scene path UTF-8"),
            "--frame",
            "0",
            "--feedback",
            "--backend",
            "cpu",
            "--output",
            report_path.to_str().expect("report path UTF-8"),
            "--json",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run inspect");
    assert!(
        inspect.status.success(),
        "inspect failed: stdout={} stderr={}",
        String::from_utf8_lossy(&inspect.stdout),
        String::from_utf8_lossy(&inspect.stderr)
    );
    let report: Value = serde_json::from_slice(&std::fs::read(&report_path).expect("read report"))
        .expect("report JSON");
    let issues = report
        .pointer("/feedback/issues")
        .and_then(Value::as_array)
        .expect("feedback issues");
    assert!(
        !issues.is_empty(),
        "expected at least one feedback issue for offscreen content: {report}"
    );

    let output = session_command(&session, &endpoint)
        .args([
            "events",
            "--json",
            "--session-id",
            &session.id,
            "--inspect",
            report_path.to_str().expect("report path UTF-8"),
        ])
        .output()
        .expect("run events snapshot");
    assert!(
        output.status.success(),
        "events inspect snapshot failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let envelope = json(&output);
    let data = ok(&envelope);
    let events = data["events"].as_array().expect("events array");
    for event in events {
        validate_event(event);
    }
    let warnings: Vec<&Value> = events
        .iter()
        .filter(|event| event["event"] == "inspect.warning")
        .collect();
    assert_eq!(warnings.len(), issues.len(), "events: {events:?}");
    for warning in &warnings {
        assert_eq!(warning["source"], "inspect");
        assert_eq!(warning["payload"]["source"], "inspection_report");
        assert_eq!(warning["payload"]["kind"], "feedback_issue");
        assert_eq!(warning["payload"]["path"], display_canonical(&report_path));
        assert_eq!(warning["payload"]["frame"], 0);
    }

    let mut command = session_command(&session, &endpoint);
    command.args([
        "events",
        "--follow",
        "--json",
        "--session-id",
        &session.id,
        "--inspect",
        report_path.to_str().expect("report path UTF-8"),
        "--interval-ms",
        "25",
        "--max-events",
        "1",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(350)).is_none(),
        "follow baseline must be silent"
    );
    let original = std::fs::read_to_string(&report_path).expect("read report text");
    atomic_write(&report_path, original.as_bytes());
    assert!(
        stream.recv_line(Duration::from_millis(300)).is_none(),
        "identical report rewrite must not duplicate inspect warnings"
    );
    let mut modified: Value = serde_json::from_str(&original).expect("parse report");
    modified["feedback"]["issues"][0]["message"] = Value::String("events changed issue".to_string());
    atomic_write(
        &report_path,
        serde_json::to_string_pretty(&modified)
            .expect("modified report")
            .as_bytes(),
    );
    let event = stream
        .recv_event(Duration::from_secs(8))
        .expect("inspect.warning after report change");
    assert_eq!(event["sequence"], 1);
    assert_eq!(event["event"], "inspect.warning");
    assert_eq!(event["payload"]["kind"], "feedback_issue");
    assert_eq!(event["payload"]["message"], "events changed issue");
    let (status, extra, stderr) = stream.finish(Duration::from_secs(8));
    assert!(status.success(), "inspect follow exit: {status:?} stderr={stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(extra.is_empty(), "unexpected extra events: {extra:?}");
}

fn daemon_endpoint(endpoint_file: &Path) -> (u16, String) {
    let raw = std::fs::read_to_string(endpoint_file).expect("read daemon endpoint");
    let value: Value = serde_json::from_str(&raw).expect("endpoint JSON");
    (
        value["port"].as_u64().expect("port") as u16,
        value["token"].as_str().expect("token").to_string(),
    )
}

fn daemon_request(endpoint_file: &Path, request: Request) -> Value {
    let (port, token) = daemon_endpoint(endpoint_file);
    let message = ClientMessage { token, request };
    let line = serde_json::to_string(&message).expect("request JSON");
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("set read timeout");
    stream.write_all(line.as_bytes()).expect("write request");
    stream.write_all(b"\n").expect("write newline");
    stream.flush().expect("flush request");
    let mut reader = BufReader::new(stream);
    let mut response = String::new();
    reader.read_line(&mut response).expect("read response");
    serde_json::from_str(&response).expect("response JSON")
}

fn start_daemon(harness: &Harness) -> Value {
    let mut last = None;
    for _ in 0..30 {
        let output = harness.run(&["start", "--json"]);
        if output.status.success() {
            let value = json(&output);
            if value["ok"] == true {
                return value;
            }
        }
        last = Some(output);
        thread::sleep(Duration::from_millis(100));
    }
    panic!(
        "daemon start failed: {:?}",
        last.map(|output| (
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string()
        ))
    );
}

fn wait_daemon_job(endpoint_file: &Path, job_id: &str, state: &str, timeout: Duration) -> Value {
    let started = Instant::now();
    loop {
        let status = daemon_request(endpoint_file, Request::Status);
        if status["ok"] == true {
            let job = &status["data"]["job"];
            if job["id"] == job_id
                && job["state"] == state
                && job["finished_at"].is_number()
            {
                return job.clone();
            }
        }
        if started.elapsed() >= timeout {
            panic!("timed out waiting for daemon job {job_id} state {state}");
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn daemon_render_job_events_map_started_completed_failed_and_cancelled() {
    let harness = Harness::new("events-daemon");
    let scene_path = harness.root.join("scene.json");
    write_scene(&scene_path, 16.0, 16.0);
    let scene = scene_path.to_str().expect("scene path UTF-8");
    let started = start_daemon(&harness);
    assert_eq!(started["ok"], true);

    let output_ok = harness.root.join("out.mp4");
    let started_job = daemon_request(
        &harness.endpoint,
        Request::RenderStart {
            project: scene.to_string(),
            output: output_ok.to_string_lossy().to_string(),
            settings: json_value!({"frames": "0:2", "width": 16, "height": 16, "backend": "cpu"}),
            session_id: None,
        },
    );
    assert_eq!(started_job["ok"], true, "render start: {started_job}");
    let completed_id = started_job["data"]["id"]
        .as_str()
        .expect("job id")
        .to_string();
    let completed = wait_daemon_job(
        &harness.endpoint,
        &completed_id,
        "completed",
        Duration::from_secs(15),
    );
    assert_eq!(completed["state"], "completed");

    let output = harness.run(&["events", "--json"]);
    assert!(
        output.status.success(),
        "events daemon snapshot failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let envelope = json(&output);
    let data = ok(&envelope);
    let events = data["events"].as_array().expect("events array");
    assert_eq!(events.len(), 1, "events: {events:?}");
    validate_event(&events[0]);
    assert_eq!(events[0]["sequence"], 1);
    assert_eq!(events[0]["event"], "render.completed");
    assert_eq!(events[0]["source"], "daemon");
    assert_eq!(events[0]["payload"]["job_id"], completed_id);
    assert_eq!(
        events[0]["payload"]["project"],
        display_canonical(&scene_path)
    );
    assert_eq!(
        events[0]["payload"]["output"],
        display_canonical(&output_ok)
    );
    assert_eq!(events[0]["payload"]["state"], "completed");
    assert_eq!(events[0]["payload"]["progress"], 1.0);
    assert_eq!(events[0]["payload"]["message"], Value::Null);
    assert_eq!(events[0]["payload"]["error"], Value::Null);
    assert_eq!(data["sources"]["daemon"]["available"], true);
    assert_eq!(data["sources"]["daemon"]["job_id"], completed_id);

    let output_fail = harness.root.join("fail.mp4");
    let failed_job = daemon_request(
        &harness.endpoint,
        Request::RenderStart {
            project: harness.root.join("missing.json").to_string_lossy().to_string(),
            output: output_fail.to_string_lossy().to_string(),
            settings: json_value!({}),
            session_id: None,
        },
    );
    assert_eq!(failed_job["ok"], true);
    let failed_id = failed_job["data"]["id"].as_str().expect("job id").to_string();
    let failed = wait_daemon_job(&harness.endpoint, &failed_id, "failed", Duration::from_secs(10));
    assert_eq!(failed["state"], "failed");
    let failed_output = harness.run(&["events", "--json"]);
    assert!(failed_output.status.success());
    let failed_envelope = json(&failed_output);
    let failed_events = ok(&failed_envelope)["events"].as_array().expect("events").clone();
    assert_eq!(failed_events.len(), 1, "events: {failed_events:?}");
    validate_event(&failed_events[0]);
    assert_eq!(failed_events[0]["event"], "render.failed");
    assert_eq!(failed_events[0]["payload"]["job_id"], failed_id);
    assert_eq!(failed_events[0]["payload"]["state"], "failed");
    assert!(failed_events[0]["payload"]["error"]
        .as_str()
        .is_some_and(|message| !message.is_empty()));

    let output_cancel = harness.root.join("cancel.mp4");
    let cancel_job = daemon_request(
        &harness.endpoint,
        Request::RenderStart {
            project: scene.to_string(),
            output: output_cancel.to_string_lossy().to_string(),
            settings: json_value!({"frames": "0:100000", "width": 16, "height": 16, "backend": "cpu"}),
            session_id: None,
        },
    );
    assert_eq!(cancel_job["ok"], true);
    let cancel_id = cancel_job["data"]["id"].as_str().expect("job id").to_string();
    let stop_response = daemon_request(&harness.endpoint, Request::RenderStop);
    assert_eq!(stop_response["ok"], true, "render stop: {stop_response}");
    let stopped = wait_daemon_job(&harness.endpoint, &cancel_id, "stopped", Duration::from_secs(10));
    assert_eq!(stopped["state"], "stopped");
    let cancelled_output = harness.run(&["events", "--json"]);
    assert!(cancelled_output.status.success());
    let cancelled_envelope = json(&cancelled_output);
    let cancelled_events = ok(&cancelled_envelope)["events"].as_array().expect("events").clone();
    assert_eq!(cancelled_events.len(), 1, "events: {cancelled_events:?}");
    validate_event(&cancelled_events[0]);
    assert_eq!(cancelled_events[0]["event"], "render.cancelled");
    assert_eq!(cancelled_events[0]["payload"]["job_id"], cancel_id);
    assert_eq!(cancelled_events[0]["payload"]["state"], "stopped");

    let mut command = harness.command();
    command.args([
        "events",
        "--follow",
        "--json",
        "--interval-ms",
        "25",
        "--max-events",
        "1",
    ]);
    let stream = FollowStream::spawn(command);
    assert!(
        stream.recv_line(Duration::from_millis(350)).is_none(),
        "follow baseline must be silent"
    );
    let output_follow = harness.root.join("follow.mp4");
    let follow_job = daemon_request(
        &harness.endpoint,
        Request::RenderStart {
            project: scene.to_string(),
            output: output_follow.to_string_lossy().to_string(),
            settings: json_value!({"frames": "0:100000", "width": 16, "height": 16, "backend": "cpu"}),
            session_id: None,
        },
    );
    assert_eq!(follow_job["ok"], true, "follow render start: {follow_job}");
    let follow_id = follow_job["data"]["id"].as_str().expect("job id").to_string();
    let event = stream
        .recv_event(Duration::from_secs(8))
        .expect("render.started event");
    assert_eq!(event["sequence"], 1);
    assert_eq!(event["event"], "render.started");
    assert_eq!(event["source"], "daemon");
    assert_eq!(event["payload"]["job_id"], follow_id);
    assert!(matches!(
        event["payload"]["state"].as_str(),
        Some("queued") | Some("running")
    ));
    let (status, extra, stderr) = stream.finish(Duration::from_secs(8));
    assert!(status.success(), "daemon follow exit: {status:?} stderr={stderr}");
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
    assert!(extra.is_empty(), "unexpected extra events: {extra:?}");

    let _ = daemon_request(&harness.endpoint, Request::RenderStop);
    let stopped_daemon = harness.run(&["stop", "--json"]);
    assert!(
        stopped_daemon.status.success(),
        "daemon stop failed: {}",
        String::from_utf8_lossy(&stopped_daemon.stderr)
    );
    for _ in 0..80 {
        if !harness.endpoint.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!harness.endpoint.exists());
}

#[test]
fn events_typed_errors_capabilities_and_help() {
    let harness = Harness::new("events-errors");
    let scene_path = harness.root.join("scene.json");
    write_scene(&scene_path, 32.0, 32.0);
    let scene = scene_path.to_str().expect("scene path UTF-8");

    let output = harness.run(&["events", "--json", "--max-events", "0"]);
    assert!(!output.status.success());
    let envelope = json(&output);
    assert_eq!(envelope["command"], "events");
    assert_eq!(error_code(&output), "invalid_argument");

    let output = harness.run(&["events", "--json", "--since", "18446744073709551615"]);
    assert_eq!(error_code(&output), "invalid_argument");

    let missing = harness.root.join("missing.json");
    let missing_arg = missing.to_str().expect("missing path UTF-8");
    let output = harness.run(&["events", "--json", "--project", missing_arg]);
    assert_eq!(error_code(&output), "not_found");

    let invalid = harness.root.join("invalid.json");
    std::fs::write(&invalid, b"{not json").expect("write invalid project");
    let output = harness.run(&[
        "events",
        "--json",
        "--project",
        invalid.to_str().expect("invalid path UTF-8"),
    ]);
    assert_eq!(error_code(&output), "invalid_argument");

    let output = harness.run(&["events", "--json", "--session-id", "missing-session"]);
    assert_eq!(error_code(&output), "not_found");

    let output = harness.run(&["events", "--json", "--inspect", missing_arg]);
    assert_eq!(error_code(&output), "not_found");

    let bad_report = harness.root.join("bad-report.json");
    std::fs::write(&bad_report, br#"{"schema":"ninocut.inspect/v1"}"#).expect("write report");
    let output = harness.run(&[
        "events",
        "--json",
        "--inspect",
        bad_report.to_str().expect("report path UTF-8"),
    ]);
    assert_eq!(error_code(&output), "invalid_argument");

    let empty_evidence = harness.root.join("empty-evidence");
    std::fs::create_dir_all(&empty_evidence).expect("create evidence dir");
    let output = harness.run(&[
        "events",
        "--json",
        "--evidence",
        empty_evidence.to_str().expect("evidence path UTF-8"),
    ]);
    assert_eq!(error_code(&output), "not_found");

    let bad_endpoint = harness.root.join("bad-daemon.json");
    std::fs::write(&bad_endpoint, b"{broken").expect("write bad endpoint");
    let output = harness
        .command()
        .env("NINOCUT_DAEMON_ENDPOINT", &bad_endpoint)
        .args(["events", "--json", "--project", scene])
        .output()
        .expect("run with bad endpoint");
    assert_eq!(error_code(&output), "invalid_state");

    let output = harness.run(&["events", "--json", "--interval-ms", "25"]);
    assert!(!output.status.success());
    assert_eq!(error_code(&output), "invalid_argument");

    let output = harness.run(&[
        "events",
        "--follow",
        "--json",
        "--interval-ms",
        "1",
        "--max-events",
        "1",
    ]);
    assert_eq!(error_code(&output), "invalid_argument");

    let output = harness.run(&["events", "--follow", "--json", "--project", missing_arg]);
    assert!(!output.status.success());
    let envelope = json(&output);
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(error_code(&output), "not_found");

    let capabilities = harness.run(&["capabilities", "--json", "events"]);
    assert!(capabilities.status.success());
    let capabilities_envelope = json(&capabilities);
    let entries = capabilities_envelope["data"].as_array().expect("data array");
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["command"], "events");
    assert_eq!(entry["implemented"], true);
    assert_eq!(entry["requires_session"], false);
    assert_eq!(entry["mutating"], false);
    let flags = entry["flags"].as_array().expect("flags");
    for long in [
        "follow",
        "project",
        "inspect",
        "evidence",
        "interval-ms",
        "max-events",
        "since",
    ] {
        let flag = flags
            .iter()
            .find(|flag| flag["long"] == long)
            .unwrap_or_else(|| panic!("missing events --{long} capability metadata"));
        assert_eq!(flag["takes_value"], long != "follow");
        assert!(flag["help"].as_str().is_some_and(|help| !help.is_empty()));
    }
    let help = harness.run(&["events", "--help"]);
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    for token in [
        "--follow",
        "--project",
        "--inspect",
        "--evidence",
        "--interval-ms",
        "--max-events",
        "--since",
    ] {
        assert!(help_text.contains(token), "events --help missing {token}");
    }
    let root_help = harness.run(&["--help"]);
    assert!(String::from_utf8_lossy(&root_help.stdout).contains("events"));
}
