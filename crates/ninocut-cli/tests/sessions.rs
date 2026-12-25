//! Integration tests for folder-owned sessions, strict session IDs, and the
//! per-session watcher (ADR 0016).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct Store {
    root: PathBuf,
    sessions: PathBuf,
}

impl Store {
    fn new(label: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ninocut-sessions-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self {
            sessions: root.join("sessions"),
            root,
        }
    }

    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ninocut"));
        command.env("NINOCUT_SESSIONS_DIR", &self.sessions);
        command
    }

    fn run(&self, args: &[&str]) -> Value {
        let output = self.command().args(args).output().expect("run ninocut");
        parse(&output)
    }

    fn run_output(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("run ninocut")
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn parse(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON stdout: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "command failed: {value}");
    &value["data"]
}

fn error_code(value: &Value) -> &str {
    assert_eq!(value["ok"], false, "expected a failure envelope: {value}");
    value["error"]["code"]
        .as_str()
        .unwrap_or_else(|| panic!("failure envelope has no error code: {value}"))
}

fn start(store: &Store, folder: &Path, extra: &[&str]) -> Value {
    let folder = folder.to_str().expect("temporary path is UTF-8");
    let mut args = vec!["session", "start", "--folder", folder];
    args.extend_from_slice(extra);
    args.push("--json");
    store.run(&args)
}

fn stop(store: &Store, id: &str) -> Value {
    let value = store.run(&["session", "stop", "--id", id, "--json"]);
    ok(&value).clone()
}

fn assert_same_folder(actual: &str, expected: &Path) {
    let actual = std::fs::canonicalize(actual).expect("session folder exists");
    let expected = std::fs::canonicalize(expected).expect("expected folder exists");
    assert_eq!(actual, expected);
}

fn assert_inside(project: &str, folder: &Path) {
    let project = std::fs::canonicalize(project).expect("project file exists");
    let folder = std::fs::canonicalize(folder).expect("folder exists");
    assert!(
        project.starts_with(&folder),
        "{} is not inside {}",
        project.display(),
        folder.display()
    );
}

fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration, label: &str) {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {label}");
}

#[cfg(windows)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return true;
    }
    Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|output| output.status.success())
        && std::fs::symlink_metadata(link).is_ok()
}

#[cfg(unix)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    if std::os::windows::fs::symlink_file(target, link).is_ok() {
        return true;
    }
    Command::new("cmd")
        .args(["/C", "mklink"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|output| output.status.success())
        && std::fs::symlink_metadata(link).is_ok()
}

#[cfg(unix)]
fn try_symlink_file(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[cfg(windows)]
fn remove_dir_link(link: &Path) {
    let _ = std::fs::remove_dir(link);
}

#[cfg(unix)]
fn remove_dir_link(link: &Path) {
    let _ = std::fs::remove_file(link);
}

fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback port");
    let port = listener.local_addr().expect("local address").port();
    drop(listener);
    port
}

#[cfg(windows)]
fn kill_process(pid: u32) -> bool {
    Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/F"])
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(unix)]
fn kill_process(pid: u32) -> bool {
    Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .is_ok_and(|status| status.success())
}

fn process_alive(pid: u32) -> bool {
    let mut system = sysinfo::System::new();
    system.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    system
        .process(sysinfo::Pid::from_u32(pid))
        .is_some_and(|process| {
            !matches!(
                process.status(),
                sysinfo::ProcessStatus::Zombie | sysinfo::ProcessStatus::Dead
            )
        })
}

#[test]
fn session_list_quiets_unavailable_entries_in_json_mode_only() {
    let store = Store::new("stale-index");
    let live_folder = store.root.join("live");
    std::fs::create_dir_all(&live_folder).unwrap();
    ok(&start(&store, &live_folder, &["--id", "live-1"])).clone();
    std::fs::write(store.sessions.join("stale-bad.json"), b"{broken").unwrap();
    let missing = store.root.join("missing-folder");
    let entry = serde_json::json!({
        "schema": "ninocut.session/v3",
        "id": "stale-missing",
        "folder": missing,
    });
    std::fs::write(
        store.sessions.join("stale-missing.json"),
        serde_json::to_vec(&entry).unwrap(),
    )
    .unwrap();

    let json_output = store.run_output(&["session", "list", "--json"]);
    assert!(json_output.status.success());
    let value = parse(&json_output);
    assert_eq!(ok(&value)["count"], 1);
    assert_eq!(ok(&value)["sessions"][0]["id"], "live-1");
    let stderr = String::from_utf8_lossy(&json_output.stderr);
    assert!(
        !stderr.contains("skipping unavailable session"),
        "JSON session list must stay quiet on stderr: {stderr}"
    );
    assert!(
        stderr.trim().is_empty(),
        "JSON session list wrote unexpected stderr: {stderr}"
    );

    let human = store.run_output(&["session", "list"]);
    assert!(human.status.success());
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(stdout.contains("live-1"), "human list missing session: {stdout}");
    let stderr = String::from_utf8_lossy(&human.stderr);
    assert!(
        stderr.contains("warning: skipping unavailable session stale-bad"),
        "human session list should keep stale warning: {stderr}"
    );
    assert!(
        stderr.contains("warning: skipping unavailable session stale-missing"),
        "human session list should keep stale warning: {stderr}"
    );
}

#[test]
fn session_start_requires_an_existing_project_folder() {
    let store = Store::new("folder-validation");
    let missing = store.root.join("does-not-exist");
    let missing_result = store.run(&[
        "session",
        "start",
        "--folder",
        missing.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(error_code(&missing_result), "invalid_argument");
    assert!(
        missing_result["error"]["message"]
            .as_str()
            .unwrap()
            .contains("existing project folder"),
        "message: {}",
        missing_result["error"]["message"]
    );
    assert!(!missing.exists(), "session start must never create the folder");
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 0);

    let file = store.root.join("not-a-dir");
    std::fs::write(&file, b"file").unwrap();
    let file_result = store.run(&[
        "session",
        "start",
        "--folder",
        file.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(error_code(&file_result), "invalid_argument");

    #[cfg(windows)]
    let root_path = Path::new("C:\\");
    #[cfg(not(windows))]
    let root_path = Path::new("/");
    let root_result = store.run(&[
        "session",
        "start",
        "--folder",
        root_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(error_code(&root_result), "invalid_argument");

    let missing_flag = store.run(&["session", "start", "--json"]);
    assert_eq!(error_code(&missing_flag), "invalid_argument");
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 0);
}

#[test]
fn one_live_session_per_canonical_folder_and_one_project_per_folder() {
    let store = Store::new("ownership");
    let alpha = store.root.join("alpha");
    let beta = store.root.join("beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();

    let first = ok(&start(&store, &alpha, &["--id", "alpha-1", "--label", "Alpha"])).clone();
    assert_eq!(first["id"], "alpha-1");
    assert_eq!(first["label"], "Alpha");
    assert_eq!(first["status"], "active");
    assert!(first["watcher_pid"].as_u64().unwrap() > 0);
    assert_eq!(first["watcherPid"], first["watcher_pid"]);
    assert!(first["seq"].as_u64().unwrap() >= 1);
    assert!(first["lastSavedAt"].as_u64().unwrap() > 0);
    assert_same_folder(first["folder"].as_str().unwrap(), &alpha);

    let duplicate_folder = store.run(&[
        "session",
        "start",
        "--folder",
        alpha.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(error_code(&duplicate_folder), "invalid_state");

    let second = ok(&start(&store, &beta, &["--id", "beta-1"])).clone();
    assert_eq!(second["id"], "beta-1");
    assert_same_folder(second["folder"].as_str().unwrap(), &beta);

    let created = ok(&store.run(&[
        "project",
        "create",
        "Alpha Project",
        "--session-id",
        "alpha-1",
        "--json",
    ]))
    .clone();
    let alpha_file = created["project"].as_str().unwrap().to_string();
    assert_inside(&alpha_file, &alpha);
    assert_eq!(created["session"], "alpha-1");

    let second_project = store.run(&[
        "project",
        "create",
        "Second Project",
        "--session-id",
        "alpha-1",
        "--json",
    ]);
    assert_eq!(error_code(&second_project), "invalid_state");
    assert!(
        second_project["error"]["message"]
            .as_str()
            .unwrap()
            .contains("only one project per folder")
    );

    let beta_project = ok(&store.run(&[
        "project",
        "create",
        "Beta Project",
        "--session-id",
        "beta-1",
        "--json",
    ]))
    .clone();
    assert_inside(beta_project["project"].as_str().unwrap(), &beta);

    let stopped = stop(&store, "alpha-1");
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["session"], "alpha-1");
    assert!(alpha.is_dir());
    assert!(!store.sessions.join("alpha-1.json").exists());
    assert!(alpha.join(".ninocut").join("state.json").is_file());
    assert_eq!(
        error_code(&store.run(&["session", "show", "--id", "alpha-1", "--json"])),
        "not_found"
    );

    // The surviving session still owns its folder.
    let shown = ok(&store.run(&["session", "show", "--id", "beta-1", "--json"])).clone();
    assert_eq!(
        shown["project"].as_str().unwrap(),
        beta_project["project"].as_str().unwrap()
    );
    stop(&store, "beta-1");
}

#[test]
fn session_stop_and_show_require_a_known_active_id() {
    let store = Store::new("stop-id");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let started = ok(&start(&store, &folder, &["--id", "known-1"])).clone();
    assert_eq!(started["id"], "known-1");

    let missing_id = store.run(&["session", "stop", "--json"]);
    assert_eq!(error_code(&missing_id), "invalid_state");
    assert!(missing_id["error"]["message"]
        .as_str()
        .unwrap()
        .contains("active session cannot be identified"));

    let unknown = store.run(&["session", "stop", "--id", "does-not-exist", "--json"]);
    assert_eq!(error_code(&unknown), "not_found");

    let unknown_show = store.run(&["session", "show", "--id", "does-not-exist", "--json"]);
    assert_eq!(error_code(&unknown_show), "not_found");

    let missing_show = store.run(&["session", "show", "--json"]);
    assert_eq!(error_code(&missing_show), "invalid_state");

    let duplicate = store.run(&[
        "session",
        "start",
        "--folder",
        folder.to_str().unwrap(),
        "--id",
        "known-1",
        "--json",
    ]);
    assert_eq!(error_code(&duplicate), "invalid_state");

    let long_id = "a".repeat(65);
    for id in ["../escape", "bad/slash", "with space", long_id.as_str()] {
        let invalid = store.run(&[
            "session",
            "start",
            "--folder",
            folder.to_str().unwrap(),
            "--id",
            id,
            "--json",
        ]);
        assert_eq!(error_code(&invalid), "invalid_argument", "id {id} must be rejected");
    }
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 1);

    let shown = ok(&store.run(&["session", "show", "--session-id", "known-1", "--json"])).clone();
    assert_eq!(shown["id"], "known-1");
    let updated = ok(&store.run(&[
        "session",
        "update",
        "--id",
        "known-1",
        "--label",
        "renamed",
        "--json",
    ]))
    .clone();
    assert_eq!(updated["label"], "renamed");
    let listed = ok(&store.run(&["session", "list", "--json"])).clone();
    let sessions = listed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["label"], "renamed");
    assert_eq!(sessions[0]["id"], "known-1");
    assert_eq!(sessions[0]["status"], "active");
    assert!(sessions[0].get("watcherPid").is_some());
    assert!(sessions[0].get("lastSavedAt").is_some());
    assert!(sessions[0].get("createdAt").is_some());
    assert!(sessions[0].get("updatedAt").is_some());

    let stopped = ok(&store.run(&["session", "stop", "--session-id", "known-1", "--json"])).clone();
    assert_eq!(stopped["session"], "known-1");
    assert!(folder.is_dir());
    let stopped_show = store.run(&["session", "show", "--id", "known-1", "--json"]);
    assert_eq!(error_code(&stopped_show), "not_found");
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 0);
}

#[test]
fn new_session_resumes_last_saved_state_and_preserves_label() {
    let store = Store::new("resume");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let first = ok(&start(&store, &folder, &["--id", "first-1", "--label", "r1"])).clone();
    assert_eq!(first["label"], "r1");
    let created = ok(&store.run(&[
        "project",
        "create",
        "Resume Demo",
        "--session-id",
        "first-1",
        "--json",
    ]))
    .clone();
    let project_file = created["project"].as_str().unwrap().to_string();
    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "persisted-box",
        "--session-id",
        "first-1",
        "--json",
    ]))
    .clone();
    let updated = ok(&store.run(&[
        "session",
        "update",
        "--id",
        "first-1",
        "--label",
        "saved-label",
        "--json",
    ]))
    .clone();
    assert_eq!(updated["label"], "saved-label");
    stop(&store, "first-1");

    // State, snapshot, and watcher files live inside the folder.
    assert!(folder.join(".ninocut").join("state.json").is_file());
    assert!(folder.join(".ninocut").join("snapshots").join("project.json").is_file());
    assert!(!folder.join(".ninocut").join("watcher.json").exists());

    let resumed = ok(&start(&store, &folder, &["--id", "resumed-1"])).clone();
    assert_eq!(resumed["id"], "resumed-1");
    assert_eq!(resumed["label"], "saved-label");
    assert_eq!(
        std::fs::canonicalize(resumed["project"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&project_file).unwrap()
    );
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&project_file).unwrap()).unwrap();
    assert!(document["scene"]["nodes"].get("persisted-box").is_some());

    // A second project in the resumed folder is still rejected.
    let second = store.run(&[
        "project",
        "create",
        "Another",
        "--session-id",
        "resumed-1",
        "--json",
    ]);
    assert_eq!(error_code(&second), "invalid_state");
    stop(&store, "resumed-1");
}

#[test]
fn watcher_periodically_saves_and_stop_flushes_final_state() {
    let store = Store::new("watcher-save");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "save-1"])).clone();
    ok(&store.run(&[
        "project",
        "create",
        "Watcher Demo",
        "--session-id",
        "save-1",
        "--json",
    ]))
    .clone();
    let before = ok(&store.run(&["session", "show", "--id", "save-1", "--json"])).clone();
    let before_seq = before["seq"].as_u64().unwrap();
    let state_path = folder.join(".ninocut").join("state.json");
    let snapshot_path = folder.join(".ninocut").join("snapshots").join("project.json");

    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "periodic-box",
        "--session-id",
        "save-1",
        "--json",
    ]))
    .clone();
    wait_until(
        || {
            let state: Value =
                serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
            state["seq"].as_u64().unwrap_or(0) > before_seq
        },
        Duration::from_secs(8),
        "watcher periodic save",
    );
    let snapshot = std::fs::read_to_string(&snapshot_path).unwrap();
    assert!(snapshot.contains("periodic-box"));

    let before_stop = ok(&store.run(&["session", "show", "--id", "save-1", "--json"])).clone();
    let seq_before_stop = before_stop["seq"].as_u64().unwrap();
    let pid = before_stop["watcher_pid"].as_u64().unwrap() as u32;
    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "flush-box",
        "--session-id",
        "save-1",
        "--json",
    ]))
    .clone();
    let stopped = stop(&store, "save-1");
    assert!(stopped["seq"].as_u64().unwrap() > seq_before_stop);
    assert!(stopped["hash"].as_str().is_some());
    let snapshot = std::fs::read_to_string(&snapshot_path).unwrap();
    assert!(snapshot.contains("flush-box"));
    assert!(!folder.join(".ninocut").join("watcher.json").exists());
    wait_until(
        || !process_alive(pid),
        Duration::from_secs(5),
        "watcher process exit",
    );
    assert!(!store.sessions.join("save-1.json").exists());
    assert!(folder.is_dir());
}

#[test]
fn taskkilled_watcher_is_detected_and_next_session_recovers() {
    let store = Store::new("watcher-kill");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "kill-1", "--label", "kill-label"])).clone();
    let created = ok(&store.run(&[
        "project",
        "create",
        "Kill Demo",
        "--session-id",
        "kill-1",
        "--json",
    ]))
    .clone();
    let project_file = created["project"].as_str().unwrap().to_string();
    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "before-kill",
        "--session-id",
        "kill-1",
        "--json",
    ]))
    .clone();
    // Wait for the watcher to persist the mutation before killing it.
    wait_until(
        || {
            let state: Value = serde_json::from_str(
                &std::fs::read_to_string(folder.join(".ninocut").join("state.json")).unwrap(),
            )
            .unwrap();
            state["seq"].as_u64().unwrap_or(0) >= 2
        },
        Duration::from_secs(8),
        "saved mutation before kill",
    );
    let shown = ok(&store.run(&["session", "show", "--id", "kill-1", "--json"])).clone();
    let pid = shown["watcher_pid"].as_u64().unwrap() as u32;
    assert!(kill_process(pid), "could not kill watcher pid {pid}");
    wait_until(
        || {
            let value = store.run(&["session", "show", "--id", "kill-1", "--json"]);
            value["data"]["status"] == "watcher_dead"
        },
        Duration::from_secs(5),
        "watcher_dead status",
    );

    // Starting a new session in the same folder recovers the stale lock and
    // resumes the saved project state.
    let recovered = ok(&start(&store, &folder, &["--id", "recovered-1"])).clone();
    assert_eq!(recovered["status"], "active");
    assert_eq!(recovered["label"], "kill-label");
    assert_eq!(
        std::fs::canonicalize(recovered["project"].as_str().unwrap()).unwrap(),
        std::fs::canonicalize(&project_file).unwrap()
    );
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&project_file).unwrap()).unwrap();
    assert!(document["scene"]["nodes"].get("before-kill").is_some());
    stop(&store, "recovered-1");
}

#[test]
fn completed_project_write_after_cli_crash_is_recovered() {
    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_engine::Project;
    use ninocut_scene::Node;

    let store = Store::new("cli-crash");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "crash-1"])).clone();
    let created = ok(&store.run(&[
        "project",
        "create",
        "Crash Demo",
        "--session-id",
        "crash-1",
        "--json",
    ]))
    .clone();
    let project_file = PathBuf::from(created["project"].as_str().unwrap());
    // Simulate a CLI that saved a completed project write atomically and then
    // crashed before notifying the watcher, while the watcher is also dead.
    let mut project = Project::load(&project_file).unwrap();
    let mut node = Node::rect(NodeId::new("crash-node").unwrap(), Vec2::new(10.0, 10.0));
    node.material.fill = Some(Color::WHITE);
    project.scene.add_node(node).unwrap();
    project.save(&project_file).unwrap();
    let shown = ok(&store.run(&["session", "show", "--id", "crash-1", "--json"])).clone();
    let pid = shown["watcher_pid"].as_u64().unwrap() as u32;
    assert!(kill_process(pid));
    wait_until(
        || {
            let value = store.run(&["session", "show", "--id", "crash-1", "--json"]);
            value["data"]["status"] == "watcher_dead"
        },
        Duration::from_secs(5),
        "watcher dead after kill",
    );

    let resumed = ok(&start(&store, &folder, &["--id", "crash-resumed"])).clone();
    assert_eq!(resumed["status"], "active");
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&project_file).unwrap()).unwrap();
    assert!(document["scene"]["nodes"].get("crash-node").is_some());
    stop(&store, "crash-resumed");
}

#[test]
fn strict_session_ids_are_required_and_legacy_fallback_is_removed() {
    let store = Store::new("strict-ids");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let legacy = store.root.join("legacy-session.json");

    let scene_path = folder.join("scene.json");
    let x_path = folder.join("x.png");
    let export_path = folder.join("export.html");
    for args in [
        vec!["project", "create", "No Session", "--path", folder.to_str().unwrap(), "--json"],
        vec!["project", "export-html", "--project", scene_path.to_str().unwrap(), "--output", export_path.to_str().unwrap(), "--frame", "0", "--backend", "cpu", "--json"],
        vec!["checkpoint", "list", "--json"],
        vec!["capture", "--project", scene_path.to_str().unwrap(), "--frame", "0", "--json"],
        vec!["codec", "probe", x_path.to_str().unwrap(), "--json"],
    ] {
        let output = store
            .command()
            .args(&args)
            .env("NINOCUT_SESSION_FILE", &legacy)
            .output()
            .expect("run without session");
        let value = parse(&output);
        assert_eq!(value["ok"], false, "args {args:?} should fail");
        assert_eq!(value["error"]["code"], "invalid_state");
        let message = value["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("active session cannot be identified")
                && message.contains("active session ID"),
            "message: {message}"
        );
    }
    assert!(!legacy.exists(), "legacy session file must not be created");
    assert!(!folder.join("No-Session").exists());

    // Global discovery commands stay usable without a session.
    for args in [
        vec!["version", "--json"],
        vec!["capabilities", "--json"],
        vec!["status", "--json"],
        vec!["session", "list", "--json"],
    ] {
        let value = store.run(&args);
        assert_eq!(value["ok"], true, "global command failed: {args:?} -> {value}");
    }
}

#[test]
fn project_paths_outside_the_session_folder_are_rejected() {
    let store = Store::new("containment");
    let folder = store.root.join("session-folder");
    let outside = store.root.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    ok(&start(&store, &folder, &["--id", "scope-1"])).clone();

    let absolute_escape = store.run(&[
        "project",
        "create",
        "Escaped",
        "--path",
        outside.to_str().unwrap(),
        "--session-id",
        "scope-1",
        "--json",
    ]);
    assert_eq!(error_code(&absolute_escape), "invalid_state");
    assert!(!outside.join("Escaped").exists());

    let dotdot_path = outside.join("..").join("outside");
    let dotdot_escape = store.run(&[
        "project",
        "create",
        "Escaped",
        "--path",
        dotdot_path.to_str().unwrap(),
        "--session-id",
        "scope-1",
        "--json",
    ]);
    assert_eq!(error_code(&dotdot_escape), "invalid_state");

    let inside = ok(&store.run(&[
        "project",
        "create",
        "Inside",
        "--session-id",
        "scope-1",
        "--json",
    ]))
    .clone();
    let inside_file = inside["project"].as_str().unwrap().to_string();
    assert_inside(&inside_file, &folder);

    // A project outside the folder cannot be opened even if it exists.
    let outside_project = outside.join("outside.json");
    std::fs::write(&outside_project, b"{}").unwrap();
    let open_outside = store.run(&[
        "project",
        "open",
        outside_project.to_str().unwrap(),
        "--session-id",
        "scope-1",
        "--json",
    ]);
    assert_eq!(error_code(&open_outside), "invalid_state");
    stop(&store, "scope-1");
}

#[test]
fn symlinked_folders_cannot_escape_the_session_folder() {
    let store = Store::new("symlink");
    let folder = store.root.join("session-folder");
    let outside = store.root.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    ok(&start(&store, &folder, &["--id", "linked-1"])).clone();

    let link = folder.join("link");
    if !try_symlink_dir(&outside, &link) {
        stop(&store, "linked-1");
        return;
    }

    let created = store.run(&[
        "project",
        "create",
        "Escaped",
        "--path",
        link.to_str().unwrap(),
        "--session-id",
        "linked-1",
        "--json",
    ]);
    assert_eq!(error_code(&created), "invalid_state");
    assert!(!outside.join("Escaped").exists());
    stop(&store, "linked-1");
    let _ = std::fs::remove_dir(&link);
}

#[test]
fn session_list_json_skips_stale_entries_quietly() {
    let store = Store::new("stale-list");
    let missing_folder = store.root.join("missing-folder");
    std::fs::create_dir_all(&store.sessions).unwrap();
    std::fs::write(
        store.sessions.join("stale-1.json"),
        serde_json::to_string(&serde_json::json!({
            "schema": "ninocut.session/v3",
            "id": "stale-1",
            "folder": missing_folder.to_str().unwrap()
        }))
        .unwrap(),
    )
    .unwrap();
    let output = store.run_output(&["session", "list", "--json"]);
    assert!(
        output.status.success(),
        "session list failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.trim().is_empty(),
        "session list --json must not warn about stale sessions on stderr: {stderr}"
    );
    let value = parse(&output);
    let data = ok(&value);
    assert_eq!(data["count"], 0);
    assert_eq!(data["skipped"], 1);
    assert_eq!(data["unavailable"][0]["id"], "stale-1");
    assert!(data["unavailable"][0]["message"]
        .as_str()
        .is_some_and(|message| !message.is_empty()));
}

#[test]
fn session_commands_are_advertised_as_implemented() {
    let store = Store::new("capabilities");
    let commands = ok(&store.run(&["capabilities", "--json"])).clone();
    let commands = commands.as_array().expect("capabilities are an array");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    for name in [
        "session.start",
        "session.list",
        "session.show",
        "session.update",
        "session.stop",
        "project.export-html",
    ] {
        assert_eq!(find(name)["implemented"], true, "{name} must be implemented");
    }
}

#[test]
fn html_export_is_session_scoped_and_outputs_cannot_escape() {
    let store = Store::new("html-export");
    let folder = store.root.join("export-folder");
    let outside = store.root.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    ok(&start(&store, &folder, &["--id", "export-1"])).clone();

    let created = ok(&store.run(&[
        "project",
        "create",
        "Export Demo",
        "--session-id",
        "export-1",
        "--json",
    ]))
    .clone();
    assert!(created["project"].as_str().unwrap().ends_with("project.json"));
    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "box",
        "--session-id",
        "export-1",
        "--json",
    ]))
    .clone();

    let output = folder.join("inspect.html");
    let exported = ok(&store.run(&[
        "project",
        "export-html",
        "--output",
        output.to_str().unwrap(),
        "--session-id",
        "export-1",
        "--json",
    ]))
    .clone();
    assert_eq!(exported["session"], "export-1");
    assert_eq!(exported["schema"], "ninocut.htmlframe/v1");
    assert_eq!(exported["frame"], 0);
    assert_eq!(exported["fps"], "30/1");
    assert!(exported["nodes"].as_u64().unwrap() >= 1);
    assert!(exported["parity"]["exact"].as_u64().unwrap() >= 1);
    assert!(exported["warnings"].is_array());
    let html = std::fs::read_to_string(&output).expect("HTML export exists");
    assert!(html.contains("data-node-id=\"box\""));
    assert!(!html.contains("<script"));

    let rejected_html = store.run(&[
        "project",
        "export-html",
        "--output",
        outside.join("outside.html").to_str().unwrap(),
        "--session-id",
        "export-1",
        "--json",
    ]);
    assert_eq!(error_code(&rejected_html), "invalid_state");
    let rejected_render = store.run(&[
        "render",
        "start",
        "--output",
        outside.join("escape.png").to_str().unwrap(),
        "--frame",
        "0",
        "--backend",
        "cpu",
        "--session-id",
        "export-1",
        "--json",
    ]);
    assert_eq!(error_code(&rejected_render), "invalid_state");
    let rejected_capture = store.run(&[
        "capture",
        "--frame",
        "0",
        "--output",
        outside.join("caps").to_str().unwrap(),
        "--session-id",
        "export-1",
        "--json",
    ]);
    assert_eq!(error_code(&rejected_capture), "invalid_state");
    let rejected_inspect = store.run(&[
        "inspect",
        "--frame",
        "0",
        "--output",
        outside.join("report.json").to_str().unwrap(),
        "--session-id",
        "export-1",
        "--json",
    ]);
    assert_eq!(error_code(&rejected_inspect), "invalid_state");
    assert!(!outside.join("escape.png").exists());
    assert!(!outside.join("caps").exists());
    assert!(!outside.join("report.json").exists());

    stop(&store, "export-1");
    assert!(output.is_file(), "stopping a session must not delete outputs");
}

#[test]
fn project_close_keeps_the_session_and_allows_reopen() {
    let store = Store::new("project-close");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "close-1"])).clone();
    let created = ok(&store.run(&[
        "project",
        "create",
        "Close Demo",
        "--session-id",
        "close-1",
        "--json",
    ]))
    .clone();
    let project = created["project"].as_str().unwrap().to_string();

    let closed = ok(&store.run(&[
        "project",
        "close",
        "--session-id",
        "close-1",
        "--json",
    ]))
    .clone();
    assert_eq!(closed["closed"], true);
    assert_eq!(closed["session"], "close-1");

    let shown = ok(&store.run(&["session", "show", "--id", "close-1", "--json"])).clone();
    assert_eq!(shown["project"], Value::Null);

    let reopened = ok(&store.run(&[
        "project",
        "open",
        &project,
        "--session-id",
        "close-1",
        "--json",
    ]))
    .clone();
    assert_eq!(reopened["session"], "close-1");
    assert_eq!(reopened["project"], project);

    // Closing does not allow a second project in the same folder.
    ok(&store.run(&[
        "project",
        "close",
        "--session-id",
        "close-1",
        "--json",
    ]))
    .clone();
    let second = store.run(&[
        "project",
        "create",
        "Second Demo",
        "--session-id",
        "close-1",
        "--json",
    ]);
    assert_eq!(error_code(&second), "invalid_state");
    stop(&store, "close-1");
}

#[test]
fn session_metadata_links_are_rejected_without_writing_outside() {
    let store = Store::new("metadata-links");

    let folder = store.root.join("linked-meta");
    let outside = store.root.join("outside-meta");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let meta_link = folder.join(".ninocut");
    if try_symlink_dir(&outside, &meta_link) {
        let value = start(&store, &folder, &["--id", "meta-1"]);
        assert_eq!(error_code(&value), "invalid_state", "value: {value}");
        let message = value["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("symlink"),
            "metadata link rejection must name symlinks: {message}"
        );
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none());
        assert!(!store.sessions.join("meta-1.json").exists());
        remove_dir_link(&meta_link);
    }

    let snap_folder = store.root.join("snapshot-link");
    std::fs::create_dir_all(&snap_folder).unwrap();
    ok(&start(&store, &snap_folder, &["--id", "snap-1"])).clone();
    ok(&store.run(&[
        "project",
        "create",
        "Snapshot Link",
        "--session-id",
        "snap-1",
        "--json",
    ]))
    .clone();
    stop(&store, "snap-1");
    let snapshots = snap_folder.join(".ninocut").join("snapshots");
    let snap_outside = store.root.join("outside-snapshots");
    std::fs::create_dir_all(&snap_outside).unwrap();
    std::fs::write(snap_outside.join("marker.txt"), b"outside-marker").unwrap();
    std::fs::remove_dir_all(&snapshots).unwrap();
    if try_symlink_dir(&snap_outside, &snapshots) {
        let resumed = start(&store, &snap_folder, &["--id", "snap-2"]);
        assert_eq!(error_code(&resumed), "invalid_state", "value: {resumed}");
        let message = resumed["error"]["message"].as_str().unwrap();
        assert!(message.contains("symlink"), "message: {message}");
        assert_eq!(
            std::fs::read_to_string(snap_outside.join("marker.txt")).unwrap(),
            "outside-marker"
        );
        assert!(!snap_outside.join("project.json").exists());
        assert!(!snap_outside.join("state.json").exists());
        assert!(!snap_folder.join(".ninocut").join("active.json").exists());
        assert!(!store.sessions.join("snap-2.json").exists());
        remove_dir_link(&snapshots);
    }

    let file_folder = store.root.join("watcher-link");
    std::fs::create_dir_all(file_folder.join(".ninocut")).unwrap();
    let sentinel = store.root.join("watcher-sentinel.json");
    std::fs::write(&sentinel, b"sentinel-unchanged").unwrap();
    let watcher_link = file_folder.join(".ninocut").join("watcher.json");
    if try_symlink_file(&sentinel, &watcher_link) {
        let value = start(&store, &file_folder, &["--id", "watch-link-1"]);
        assert_eq!(error_code(&value), "invalid_state", "value: {value}");
        assert_eq!(
            std::fs::read_to_string(&sentinel).unwrap(),
            "sentinel-unchanged"
        );
        assert!(!file_folder.join(".ninocut").join("active.json").exists());
        assert!(!store.sessions.join("watch-link-1.json").exists());
        let _ = std::fs::remove_file(&watcher_link);
    }
}

#[test]
fn live_unverified_pid_blocks_takeover_and_is_never_killed() {
    let store = Store::new("live-pid");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "owned-1", "--label", "owned"])).clone();
    let shown = ok(&store.run(&["session", "show", "--id", "owned-1", "--json"])).clone();
    let watcher_pid = shown["watcher_pid"].as_u64().unwrap() as u32;
    assert!(kill_process(watcher_pid), "could not kill watcher pid {watcher_pid}");
    wait_until(
        || !process_alive(watcher_pid),
        Duration::from_secs(5),
        "killed watcher exit",
    );

    let holder = std::process::id();
    let lock_path = folder.join(".ninocut").join("active.json");
    let mut lock: Value =
        serde_json::from_str(&std::fs::read_to_string(&lock_path).unwrap()).unwrap();
    lock["watcher_pid"] = serde_json::json!(holder);
    std::fs::write(&lock_path, serde_json::to_vec_pretty(&lock).unwrap()).unwrap();
    let endpoint_path = folder.join(".ninocut").join("watcher.json");
    let mut endpoint: Value =
        serde_json::from_str(&std::fs::read_to_string(&endpoint_path).unwrap()).unwrap();
    endpoint["pid"] = serde_json::json!(holder);
    endpoint["port"] = serde_json::json!(closed_port());
    std::fs::write(&endpoint_path, serde_json::to_vec_pretty(&endpoint).unwrap()).unwrap();

    // Ping fails (port closed) but the recorded PID is alive: never dead.
    let shown = ok(&store.run(&["session", "show", "--id", "owned-1", "--json"])).clone();
    assert_eq!(shown["status"], "active");
    assert_eq!(shown["watcher_pid"].as_u64().unwrap() as u32, holder);

    let takeover = start(&store, &folder, &["--id", "takeover-1"]);
    assert_eq!(error_code(&takeover), "invalid_state", "value: {takeover}");
    assert!(takeover["error"]["message"]
        .as_str()
        .unwrap()
        .contains("owned-1"));
    assert!(lock_path.is_file());
    assert!(endpoint_path.is_file());
    assert!(!store.sessions.join("takeover-1.json").exists());

    // Stop refuses to terminate a PID that is not this session's watcher and
    // keeps the lock/index so the stop can be retried safely.
    let refused = store.run(&["session", "stop", "--id", "owned-1", "--json"]);
    assert_eq!(error_code(&refused), "invalid_state", "value: {refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("could not be verified"),
        "stop refusal must explain verification: {message}"
    );
    assert!(process_alive(holder));
    assert!(lock_path.is_file());
    assert!(endpoint_path.is_file());
    assert!(store.sessions.join("owned-1.json").is_file());
}

#[test]
fn watcher_rejects_unauthenticated_requests_before_dispatch() {
    let store = Store::new("watcher-auth");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "auth-1", "--label", "before"])).clone();
    let endpoint: Value = serde_json::from_str(
        &std::fs::read_to_string(folder.join(".ninocut").join("watcher.json")).unwrap(),
    )
    .unwrap();
    let port = endpoint["port"].as_u64().unwrap() as u16;
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect watcher");
    let request =
        serde_json::json!({"token": "wrong-token", "command": "sync", "label": "hijacked"})
            .to_string();
    stream.write_all(request.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read watcher response");
    let response: Value = serde_json::from_str(line.trim()).expect("watcher response JSON");
    assert_eq!(response["ok"], false);
    assert_eq!(response["error"], "unauthorized watcher request");
    let shown = ok(&store.run(&["session", "show", "--id", "auth-1", "--json"])).clone();
    assert_eq!(shown["status"], "active");
    assert_eq!(shown["label"], "before");
    stop(&store, "auth-1");
}

#[test]
fn watcher_token_uses_the_environment_and_not_process_arguments() {
    let store = Store::new("watcher-token");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    ok(&start(&store, &folder, &["--id", "token-1"])).clone();
    let endpoint: Value = serde_json::from_str(
        &std::fs::read_to_string(folder.join(".ninocut").join("watcher.json")).unwrap(),
    )
    .unwrap();
    let token = endpoint["token"].as_str().unwrap().to_string();
    assert!(!token.is_empty());
    let pid = endpoint["pid"].as_u64().unwrap() as u32;

    let mut system = sysinfo::System::new();
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[target]),
        true,
        sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
    );
    let process = system
        .process(target)
        .expect("watcher process is visible");
    let args: Vec<String> = process
        .cmd()
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    assert!(
        args.iter().any(|argument| argument == "__session-watch"),
        "watcher argv missing hidden mode: {args:?}"
    );
    assert!(
        args.windows(2)
            .any(|pair| pair[0] == "--session-id" && pair[1] == "token-1"),
        "watcher argv missing session id: {args:?}"
    );
    assert!(
        args.iter().all(|argument| argument != "--token"),
        "watcher argv must not contain --token: {args:?}"
    );
    assert!(
        args.iter().all(|argument| !argument.contains(&token)),
        "watcher token leaked into process arguments: {args:?}"
    );
    #[cfg(target_os = "linux")]
    {
        let environ =
            std::fs::read(format!("/proc/{pid}/environ")).expect("read watcher environment");
        let needle = format!("NINOCUT_WATCHER_TOKEN={token}");
        assert!(
            environ
                .windows(needle.len())
                .any(|window| window == needle.as_bytes()),
            "watcher environment must carry NINOCUT_WATCHER_TOKEN"
        );
    }

    let secret = "argv-token-must-not-be-echoed";
    let rejected = store
        .command()
        .args([
            "__session-watch",
            "--folder",
            folder.to_str().unwrap(),
            "--session-id",
            "x",
            "--token",
            secret,
        ])
        .env_remove("NINOCUT_WATCHER_TOKEN")
        .output()
        .expect("run watcher with argv token");
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        stderr.contains("--token is not accepted"),
        "argv token must be rejected: {stderr}"
    );
    assert!(!stderr.contains(secret), "stderr echoed the token: {stderr}");

    let rejected_inline = store
        .command()
        .args([
            "__session-watch",
            "--folder",
            folder.to_str().unwrap(),
            "--session-id",
            "x",
            "--token=another-secret",
        ])
        .env_remove("NINOCUT_WATCHER_TOKEN")
        .output()
        .expect("run watcher with inline argv token");
    assert!(!rejected_inline.status.success());
    let stderr = String::from_utf8_lossy(&rejected_inline.stderr);
    assert!(
        stderr.contains("--token is not accepted"),
        "inline argv token must be rejected: {stderr}"
    );
    assert!(!stderr.contains("another-secret"), "stderr echoed the token: {stderr}");

    let missing = store
        .command()
        .args([
            "__session-watch",
            "--folder",
            folder.to_str().unwrap(),
            "--session-id",
            "x",
        ])
        .env_remove("NINOCUT_WATCHER_TOKEN")
        .output()
        .expect("run watcher without token");
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(
        stderr.contains("NINOCUT_WATCHER_TOKEN is required"),
        "missing environment token must fail typed: {stderr}"
    );
    stop(&store, "token-1");
}
