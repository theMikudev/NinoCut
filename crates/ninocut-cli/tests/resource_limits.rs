//! Integration tests for adaptive per-session resource limits.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct Store {
    root: PathBuf,
    sessions: PathBuf,
    legacy: PathBuf,
}

impl Store {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-resource-limits-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self {
            sessions: root.join("sessions"),
            legacy: root.join("legacy-session.json"),
            root,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
        command
            .env("NINOCUT_SESSIONS_DIR", &self.sessions)
            .env("NINOCUT_SESSION_FILE", &self.legacy);
        command
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().expect("run ninocut");
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "invalid JSON stdout: {error}\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "command failed: {value}");
    &value["data"]
}

fn error_code(value: &Value) -> &str {
    assert_eq!(value["ok"], false, "expected failure: {value}");
    value["error"]["code"].as_str().unwrap_or("")
}

fn start(store: &Store, folder: &Path, extra: &[&str]) -> Value {
    let folder = folder.to_str().unwrap();
    let mut args = vec!["session", "start", "--folder", folder];
    args.extend_from_slice(extra);
    args.push("--json");
    store.run(&args)
}

fn make_scene(folder: &Path) -> PathBuf {
    use ninocut_core::{Color, NodeId, Vec2, Vec3};
    use ninocut_scene::{Node, Scene};

    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(10, 20, 30, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(16.0, 16.0));
    node.transform.position = Vec3::new(8.0, 8.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(200, 40, 60, 255));
    scene.add_node(node).unwrap();
    let path = folder.join("scene.json");
    std::fs::write(&path, scene.to_json_pretty().unwrap()).unwrap();
    path
}

#[test]
fn session_start_defaults_to_auto_and_persists_custom_limits() {
    let store = Store::new("config");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();

    let auto = ok(&start(&store, &folder, &["--id", "auto-1"])).clone();
    assert_eq!(auto["resource_limit"]["mode"], "auto");
    assert_eq!(auto["resource_limit"]["min_ram_bytes"], 64 * 1024 * 1024);
    assert_eq!(auto["resource_limit"]["sample_interval_seconds"], 180);

    let fixed = ok(&start(
        &store,
        &folder,
        &[
            "--id",
            "fixed-1",
            "--limit-ram",
            "256MiB",
            "--min-ram",
            "32MiB",
            "--sample-seconds",
            "30",
        ],
    ))
    .clone();
    assert_eq!(fixed["resource_limit"]["mode"], "fixed");
    assert_eq!(fixed["resource_limit"]["fixed_ram_bytes"], 256 * 1024 * 1024);
    assert_eq!(fixed["resource_limit"]["min_ram_bytes"], 32 * 1024 * 1024);
    assert_eq!(fixed["resource_limit"]["sample_interval_seconds"], 30);

    let unlimited = ok(&start(
        &store,
        &folder,
        &["--id", "unlimited-1", "--no-limit"],
    ))
    .clone();
    assert_eq!(unlimited["resource_limit"]["mode"], "unlimited");
    assert_eq!(unlimited["resource_limit"]["fixed_ram_bytes"], Value::Null);

    // Configuration survives a session show round-trip.
    let shown = ok(&store.run(&["session", "show", "--id", "fixed-1", "--json"])).clone();
    assert_eq!(shown["resource_limit"]["fixed_ram_bytes"], 256 * 1024 * 1024);

    // Invalid combinations and sizes are rejected before writing a record.
    let conflict = store.run(&[
        "session",
        "start",
        "--folder",
        folder.to_str().unwrap(),
        "--id",
        "conflict-1",
        "--no-limit",
        "--limit-ram",
        "1GiB",
        "--json",
    ]);
    assert_eq!(error_code(&conflict), "invalid_argument");
    let bad_size = start(
        &store,
        &folder,
        &["--id", "bad-1", "--limit-ram", "lots"],
    );
    assert_eq!(error_code(&bad_size), "invalid_argument");
    let bad_interval = start(
        &store,
        &folder,
        &["--id", "bad-2", "--sample-seconds", "0"],
    );
    assert_eq!(error_code(&bad_interval), "invalid_argument");
    assert!(!store.sessions.join("conflict-1.json").exists());
    assert!(!store.sessions.join("bad-2.json").exists());
}

#[test]
fn resources_command_evaluates_the_session_limit() {
    let store = Store::new("evaluate");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();

    ok(&start(
        &store,
        &folder,
        &["--id", "fixed-eval", "--limit-ram", "512MiB"],
    ));
    let fixed = ok(&store.run(&[
        "resources",
        "--session-id",
        "fixed-eval",
        "--json",
    ]))
    .clone();
    assert_eq!(fixed["adaptive"]["mode"], "fixed");
    assert_eq!(fixed["adaptive"]["effective_ram_bytes"], 512 * 1024 * 1024);

    ok(&start(&store, &folder, &["--id", "open-eval", "--no-limit"]));
    let unlimited = ok(&store.run(&[
        "resources",
        "--session-id",
        "open-eval",
        "--json",
    ]))
    .clone();
    assert_eq!(unlimited["adaptive"]["mode"], "unlimited");
    assert_eq!(unlimited["adaptive"]["effective_ram_bytes"], Value::Null);
    assert_eq!(unlimited["adaptive"]["throttle_percent"], 0);

    let unknown = store.run(&["resources", "--session-id", "missing", "--json"]);
    assert_eq!(error_code(&unknown), "not_found");
}

#[test]
fn render_and_capture_report_the_session_limiter() {
    let store = Store::new("render");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let scene = make_scene(&folder);

    ok(&start(
        &store,
        &folder,
        &["--id", "fixed-render", "--limit-ram", "1GiB"],
    ));
    let png = folder.join("frame.png");
    let rendered = ok(&store.run(&[
        "render",
        "start",
        scene.to_str().unwrap(),
        "--output",
        png.to_str().unwrap(),
        "--frame",
        "0",
        "--backend",
        "cpu",
        "--session-id",
        "fixed-render",
        "--json",
    ]))
    .clone();
    assert_eq!(rendered["limiter"]["mode"], "fixed");
    assert_eq!(rendered["limiter"]["samples"], 1);
    assert_eq!(rendered["limiter"]["effective_ram_bytes"], 1024 * 1024 * 1024);
    assert!(png.is_file());

    let capture_dir = folder.join("captures");
    let captured = ok(&store.run(&[
        "capture",
        "--project",
        scene.to_str().unwrap(),
        "--range",
        "0:3",
        "--output",
        capture_dir.to_str().unwrap(),
        "--backend",
        "cpu",
        "--session-id",
        "fixed-render",
        "--json",
    ]))
    .clone();
    assert_eq!(captured["limiter"]["mode"], "fixed");
    assert_eq!(captured["count"], 3);

    ok(&start(&store, &folder, &["--id", "free-render", "--no-limit"]));
    let free = ok(&store.run(&[
        "render",
        "start",
        scene.to_str().unwrap(),
        "--output",
        folder.join("free.png").to_str().unwrap(),
        "--frame",
        "0",
        "--backend",
        "cpu",
        "--session-id",
        "free-render",
        "--json",
    ]))
    .clone();
    assert!(free.get("limiter").is_none());
}

#[test]
fn older_session_records_default_to_auto_limits() {
    let store = Store::new("compat");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&store.sessions).unwrap();
    let record = serde_json::json!({
        "schema": "ninocut.session/v2",
        "id": "legacy-limit",
        "folder": folder.display().to_string(),
        "project": null,
        "created_unix": 1
    });
    std::fs::write(
        store.sessions.join("legacy-limit.json"),
        record.to_string(),
    )
    .unwrap();
    let shown = ok(&store.run(&["session", "show", "--id", "legacy-limit", "--json"])).clone();
    assert_eq!(shown["resource_limit"]["mode"], "auto");
    assert_eq!(shown["resource_limit"]["sample_interval_seconds"], 180);
}