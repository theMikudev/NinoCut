//! Integration tests for folder-scoped concurrent sessions (ADR 0011).
//!
//! Every test gets its own temporary root and injects both session stores
//! through environment variables, so tests never touch the real installation
//! directory and can run in parallel.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
            "ninocut-sessions-{label}-{}-{unique}",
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
        let output = self
            .command()
            .args(args)
            .output()
            .expect("run ninocut");
        parse(&output)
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

fn start(store: &Store, folder: &Path, id: Option<&str>) -> Value {
    let folder = folder.to_str().expect("temporary path is UTF-8");
    let mut args = vec!["session", "start", "--folder", folder];
    if let Some(id) = id {
        args.push("--id");
        args.push(id);
    }
    args.push("--json");
    ok(&store.run(&args)).clone()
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

#[cfg(windows)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_dir(target, link).is_ok()
}

#[cfg(unix)]
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[test]
fn symlinked_folders_cannot_escape_the_session_folder() {
    let store = Store::new("symlink");
    let folder = store.root.join("session-folder");
    let outside = store.root.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    start(&store, &folder, Some("linked-1"));

    let link = folder.join("link");
    if !try_symlink_dir(&outside, &link) {
        // Creating links needs extra privileges on some hosts; the plain
        // lexical checks above still cover the rest of the containment logic.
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

    // Remove the link before the store root is deleted.
    let _ = std::fs::remove_dir(&link);
}

#[test]
fn sessions_are_concurrent_and_folder_scoped() {
    let store = Store::new("concurrent");
    let alpha = store.root.join("alpha");
    let beta = store.root.join("beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();

    let first = start(&store, &alpha, None);
    let first_id = first["id"].as_str().unwrap();
    assert!(first_id.starts_with("session-"), "unexpected id {first_id}");
    assert_eq!(first["project"], Value::Null);
    assert!(first["created_unix"].as_u64().unwrap() > 0);
    assert_same_folder(first["folder"].as_str().unwrap(), &alpha);

    let second = start(&store, &beta, Some("beta-1"));
    assert_eq!(second["id"], "beta-1");
    assert_eq!(second["project"], Value::Null);
    assert_same_folder(second["folder"].as_str().unwrap(), &beta);

    // A new start never stops an earlier session, even in the same folder.
    let third = start(&store, &alpha, None);
    let third_id = third["id"].as_str().unwrap();
    assert_ne!(first_id, third_id);

    let listed = ok(&store.run(&["session", "list", "--json"])).clone();
    assert_eq!(listed["count"], 3);
    let ids: Vec<String> = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["id"].as_str().unwrap().to_string())
        .collect();
    assert!(ids.contains(&first_id.to_string()));
    assert!(ids.contains(&"beta-1".to_string()));
    assert!(ids.contains(&third_id.to_string()));
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "sessions are sorted by id");

    // Project creation stays inside each session folder and reports the id.
    let alpha_project = ok(&store.run(&[
        "project",
        "create",
        "Alpha Project",
        "--session-id",
        first_id,
        "--json",
    ]))
    .clone();
    assert_eq!(alpha_project["session"], first_id);
    let alpha_file = alpha_project["project"].as_str().unwrap();
    assert_inside(alpha_file, &alpha);
    assert!(Path::new(alpha_file).is_file());

    let beta_project = ok(&store.run(&[
        "project",
        "create",
        "Beta Project",
        "--session-id",
        "beta-1",
        "--json",
    ]))
    .clone();
    assert_eq!(beta_project["session"], "beta-1");
    assert_inside(beta_project["project"].as_str().unwrap(), &beta);

    let shown = ok(&store.run(&["session", "show", "--id", first_id, "--json"])).clone();
    assert_eq!(shown["id"], first_id);
    assert_eq!(shown["project"].as_str().unwrap(), alpha_file);

    // Stopping one session leaves the others and all folders alive.
    let stopped = ok(&store.run(&["session", "stop", "--id", first_id, "--json"])).clone();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["session"], first_id);
    assert!(alpha.is_dir(), "stopping a session must not delete the folder");
    assert!(!store.sessions.join(format!("{first_id}.json")).exists());

    let missing = store.run(&["session", "show", "--id", first_id, "--json"]);
    assert_eq!(error_code(&missing), "not_found");

    let remaining = ok(&store.run(&["session", "list", "--json"])).clone();
    assert_eq!(remaining["count"], 2);
    let remaining_ids: Vec<&str> = remaining["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|session| session["id"].as_str().unwrap())
        .collect();
    assert!(remaining_ids.contains(&"beta-1"));
    assert!(remaining_ids.contains(&third_id));

    // The surviving session still owns its project.
    let beta_shown = ok(&store.run(&["session", "show", "--id", "beta-1", "--json"])).clone();
    assert_eq!(
        beta_shown["project"].as_str().unwrap(),
        beta_project["project"].as_str().unwrap()
    );
}

#[test]
fn session_stop_requires_a_known_id() {
    let store = Store::new("stop-id");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let started = start(&store, &folder, Some("known-1"));
    assert_eq!(started["id"], "known-1");

    let missing_id = store.run(&["session", "stop", "--json"]);
    assert_eq!(error_code(&missing_id), "invalid_state");

    let unknown = store.run(&["session", "stop", "--id", "does-not-exist", "--json"]);
    assert_eq!(error_code(&unknown), "not_found");

    let unknown_show = store.run(&["session", "show", "--id", "does-not-exist", "--json"]);
    assert_eq!(error_code(&unknown_show), "not_found");

    let missing_show = store.run(&["session", "show", "--json"]);
    assert_eq!(error_code(&missing_show), "invalid_state");

    // Duplicate explicit ids are rejected: a new start always creates a session.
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

    // Invalid explicit ids are rejected before anything is written.
    let long_id = "a".repeat(65);
    for id in [
        "../escape",
        "bad/slash",
        "with space",
        long_id.as_str(),
    ] {
        let invalid = store.run(&[
            "session",
            "start",
            "--folder",
            folder.to_str().unwrap(),
            "--id",
            id,
            "--json",
        ]);
        assert_eq!(error_code(&invalid), "invalid_argument", "id `{id}` must be rejected");
    }
    assert_eq!(
        ok(&store.run(&["session", "list", "--json"]))["count"],
        1,
        "invalid starts must not create sessions"
    );

    // The global --session-id selects the same session for show and stop.
    let shown = ok(&store.run(&["session", "show", "--session-id", "known-1", "--json"])).clone();
    assert_eq!(shown["id"], "known-1");
    let stopped = ok(&store.run(&["session", "stop", "--session-id", "known-1", "--json"])).clone();
    assert_eq!(stopped["session"], "known-1");
    assert!(folder.is_dir());

    // A start creates its folder when it does not exist yet.
    let fresh = store.root.join("created-by-start").join("nested");
    assert!(!fresh.exists());
    let started = start(&store, &fresh, None);
    assert!(fresh.is_dir());
    assert_same_folder(started["folder"].as_str().unwrap(), &fresh);
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 1);
    ok(&store.run(&["session", "stop", "--id", started["id"].as_str().unwrap(), "--json"]));
    assert_eq!(ok(&store.run(&["session", "list", "--json"]))["count"], 0);
}

#[test]
fn project_paths_outside_the_session_folder_are_rejected() {
    let store = Store::new("containment");
    let folder = store.root.join("session-folder");
    let outside = store.root.join("outside");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    start(&store, &folder, Some("scope-1"));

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
    assert!(!outside.join("Escaped").exists());

    // Prepare a real project outside the session folder through the legacy store.
    let legacy_project = ok(&store.run(&[
        "project",
        "create",
        "Legacy Outside",
        "--path",
        outside.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    let legacy_file = legacy_project["project"].as_str().unwrap();
    assert!(Path::new(legacy_file).is_file());
    let open_outside = store.run(&[
        "project",
        "open",
        legacy_file,
        "--session-id",
        "scope-1",
        "--json",
    ]);
    assert_eq!(error_code(&open_outside), "invalid_state");

    // Paths inside the folder still work for create and open.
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
    let opened = ok(&store.run(&[
        "project",
        "open",
        &inside_file,
        "--session-id",
        "scope-1",
        "--json",
    ]))
    .clone();
    assert_eq!(opened["session"], "scope-1");
    assert_eq!(opened["opened"], true);

    assert!(folder.is_dir());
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
        "session.stop",
        "project.export-html",
    ] {
        assert_eq!(find(name)["implemented"], true, "{name} must be implemented");
    }
}

#[test]
fn legacy_session_file_still_drives_project_create_open_and_close() {
    let store = Store::new("legacy");
    let root = store.root.clone();

    let created = ok(&store.run(&[
        "project",
        "create",
        "Legacy Project",
        "--path",
        root.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(created["name"], "Legacy Project");
    assert!(created["session"].is_null(), "legacy output has no session id");
    let project_dir = root.join("Legacy-Project");
    assert!(project_dir.join("project.json").is_file());
    assert!(store.legacy.is_file());
    assert!(
        !store.sessions.exists(),
        "legacy commands must not write the session store"
    );

    let closed = ok(&store.run(&["project", "close", "--json"])).clone();
    assert_eq!(closed["closed"], true);
    assert!(!store.legacy.exists());

    let opened = ok(&store.run(&[
        "project",
        "open",
        project_dir.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(opened["opened"], true);
    assert_eq!(opened["nodes"], 0);
    assert!(store.legacy.is_file());

    // Render/capture/checkpoint style resolution still works through the file.
    let shown = ok(&store.run(&["checkpoint", "list", "--json"])).clone();
    assert_eq!(shown.as_array().map(Vec::len), Some(0));

    let closed = ok(&store.run(&["project", "close", "--json"])).clone();
    assert_eq!(closed["closed"], true);
    let again = ok(&store.run(&["project", "close", "--json"])).clone();
    assert_eq!(again["closed"], false);
}

#[test]
fn html_export_is_session_scoped() {
    let store = Store::new("html-export");
    let folder = store.root.join("export-folder");
    std::fs::create_dir_all(&folder).unwrap();
    start(&store, &folder, Some("export-1"));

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
    ]));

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

    let outside = store.root.join("outside.html");
    let rejected = store.run(&[
        "project",
        "export-html",
        "--output",
        outside.to_str().unwrap(),
        "--session-id",
        "export-1",
        "--json",
    ]);
    assert_eq!(error_code(&rejected), "invalid_state");
    assert!(!outside.exists());

    ok(&store.run(&[
        "project",
        "close",
        "--session-id",
        "export-1",
        "--json",
    ]));
    assert!(output.is_file(), "closing a session must not delete exported files");
}

#[test]
fn session_output_paths_cannot_escape_the_folder() {
    let store = Store::new("output-containment");
    let folder = store.root.join("session-folder");
    std::fs::create_dir_all(&folder).unwrap();
    start(&store, &folder, Some("output-1"));
    ok(&store.run(&[
        "project",
        "create",
        "Output Demo",
        "--session-id",
        "output-1",
        "--json",
    ]));
    ok(&store.run(&[
        "project",
        "add-node",
        "rect",
        "--id",
        "box",
        "--session-id",
        "output-1",
        "--json",
    ]));

    let outside = store.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let render = store.run(&[
        "render",
        "start",
        "--output",
        outside.join("escape.png").to_str().unwrap(),
        "--frame",
        "0",
        "--backend",
        "cpu",
        "--session-id",
        "output-1",
        "--json",
    ]);
    assert_eq!(error_code(&render), "invalid_state");

    let capture = store.run(&[
        "capture",
        "--frame",
        "0",
        "--output",
        outside.join("caps").to_str().unwrap(),
        "--session-id",
        "output-1",
        "--json",
    ]);
    assert_eq!(error_code(&capture), "invalid_state");

    let inspect = store.run(&[
        "inspect",
        "--frame",
        "0",
        "--output",
        outside.join("report.json").to_str().unwrap(),
        "--session-id",
        "output-1",
        "--json",
    ]);
    assert_eq!(error_code(&inspect), "invalid_state");

    let evidence = store.run(&[
        "inspect",
        "--frame",
        "0",
        "--evidence",
        outside.join("evidence").to_str().unwrap(),
        "--session-id",
        "output-1",
        "--json",
    ]);
    assert_eq!(error_code(&evidence), "invalid_state");
    assert!(!outside.join("escape.png").exists());
    assert!(!outside.join("caps").exists());
    assert!(!outside.join("report.json").exists());
    assert!(!outside.join("evidence").exists());
}

#[test]
fn project_close_keeps_the_session_and_allows_reopen() {
    let store = Store::new("project-close");
    let folder = store.root.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    start(&store, &folder, Some("close-1"));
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
    assert_eq!(shown["id"], "close-1");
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
}
