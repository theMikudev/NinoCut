use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("failed to run the ninocut binary")
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON")
}

#[test]
fn version_json_matches_the_contract() {
    let output = run(&["version", "--json"]);
    assert!(output.status.success(), "version must succeed");

    let envelope = json(&output);
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "version");
    assert_eq!(envelope["data"]["product"], "NinoCut");
    assert_eq!(envelope["data"]["cli"], "ninocut");
    assert_eq!(envelope["data"]["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn status_reports_a_ready_engine() {
    let output = run(&["status", "--json"]);
    assert!(output.status.success());
    let envelope = json(&output);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["engine"]["state"], "ready");
    assert!(!envelope["data"]["engine"]["reason"]
        .as_str()
        .unwrap()
        .contains("not implemented"));
}

#[test]
fn unavailable_daemon_reports_a_state_error() {
    let output = run(&["logs", "--json"]);
    assert_eq!(output.status.code(), Some(30));

    let envelope = json(&output);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["command"], "logs");
    assert_eq!(envelope["error"]["code"], "invalid_state");
}

#[test]
fn capabilities_mix_implemented_and_planned_commands() {
    let output = run(&["capabilities", "--json"]);
    assert!(output.status.success());

    let envelope = json(&output);
    let commands = envelope["data"].as_array().expect("data must be an array");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };

    assert_eq!(find("version")["implemented"], true);
    assert_eq!(find("status")["implemented"], true);
    assert_eq!(find("render.start")["implemented"], true);
    assert_eq!(find("project.add-node")["implemented"], true);
    assert_eq!(find("project.add-preset")["implemented"], true);
    assert_eq!(find("project.state")["implemented"], true);
    assert_eq!(find("project.import-otio")["implemented"], true);
    assert_eq!(find("plugin.marketplace-refresh")["implemented"], true);
    assert_eq!(find("plugin.marketplace-publish")["implemented"], true);
    assert_eq!(find("plugin.marketplace-search")["implemented"], true);
    assert_eq!(find("plugin.marketplace-install")["implemented"], true);
    assert_eq!(find("resources")["implemented"], true);
}

#[test]
fn usage_errors_stay_machine_readable_in_json_mode() {
    let output = run(&["inspect", "--json"]);
    assert_eq!(output.status.code(), Some(2));

    let envelope = json(&output);
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "invalid_argument");
}
#[test]
fn plugin_registry_commands_work_end_to_end() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-plugins-{}-{unique}",
        std::process::id()
    ));
    let source = root.join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("plugin.wasm"), b"fake wasm").unwrap();
    std::fs::write(
        source.join("manifest.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "ninocut.plugin/v1",
            "id": "com.example.cli-test",
            "name": "CLI Test Plugin",
            "version": "1.0.0",
            "api_version": 1,
            "description": "A plugin used by the CLI integration test",
            "capabilities": ["effect"],
            "permissions": [],
            "entrypoints": {"wasm": "plugin.wasm"}
        }))
        .unwrap(),
    )
    .unwrap();

    let run_with_registry = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ninocut"))
            .args(args)
            .env("NINOCUT_PLUGIN_ROOT", root.join("registry"))
            .output()
            .expect("run ninocut")
    };

    let install = run_with_registry(&[
        "plugin",
        "install",
        source.to_str().unwrap(),
        "--json",
    ]);
    assert!(install.status.success(), "install failed: {:?}", install);
    let installed = serde_json::from_slice::<serde_json::Value>(&install.stdout).unwrap();
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["data"]["manifest"]["id"], "com.example.cli-test");
    assert_eq!(installed["data"]["enabled"], true);

    let list = run_with_registry(&["plugin", "list", "--json"]);
    assert!(list.status.success());
    let listed = serde_json::from_slice::<serde_json::Value>(&list.stdout).unwrap();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);

    let disable = run_with_registry(&["plugin", "disable", "com.example.cli-test", "--json"]);
    assert!(disable.status.success());
    let disabled = serde_json::from_slice::<serde_json::Value>(&disable.stdout).unwrap();
    assert_eq!(disabled["data"]["enabled"], false);

    let enable = run_with_registry(&["plugin", "enable", "com.example.cli-test", "--json"]);
    assert!(enable.status.success());

    let remove = run_with_registry(&["plugin", "remove", "com.example.cli-test", "--json"]);
    assert!(remove.status.success());
    let removed = serde_json::from_slice::<serde_json::Value>(&remove.stdout).unwrap();
    assert_eq!(removed["data"]["removed"], "com.example.cli-test");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_start_writes_a_png_from_a_scene() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2, Vec3};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-render-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(16.0, 16.0));
    node.transform.position = Vec3::new(8.0, 8.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_path = root.join("frame.png");

    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            scene_path.to_str().unwrap(),
            "--output",
            output_path.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run render");
    assert!(
        run.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["data"]["frames"], 1);
    assert_eq!(response["data"]["width"], 32);
    assert_eq!(response["data"]["height"], 32);

    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    assert_eq!(frame.pixel(10, 10), Some([255, 0, 0, 255]));
    assert_eq!(frame.pixel(1, 1), Some([0, 0, 0, 255]));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_start_exports_an_mp4_range() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2, Vec3};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-mp4-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(5, 10, 15, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    node.transform.position = Vec3::new(4.0, 4.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(126, 231, 176, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_path = root.join("out.mp4");

    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            scene_path.to_str().unwrap(),
            "--output",
            output_path.to_str().unwrap(),
            "--frames",
            "0:3",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run render");
    assert!(
        run.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["data"]["frames"], 3);
    assert!(output_path.metadata().unwrap().len() > 0);
    let bytes = std::fs::read(&output_path).unwrap();
    assert!(bytes.len() > 12);
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn capture_writes_png_frames() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-capture-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(16.0, 16.0));
    node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_dir = root.join("captures");

    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "capture",
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--output",
            output_dir.to_str().unwrap(),
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run capture");
    assert!(
        run.status.success(),
        "capture failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["data"]["count"], 1);
    let files = response["data"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let frame = ninocut_render::Frame::load_png(std::path::Path::new(
        files[0].as_str().unwrap(),
    ))
    .unwrap();
    assert_eq!(frame.pixel(8, 8), Some([0, 255, 0, 255]));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn inspect_compares_a_rendered_frame_to_a_png_reference() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-inspect-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(16.0, 16.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();

    let reference_path = root.join("reference.png");
    ninocut_render::Frame::filled(16, 16, Color::from_srgba8(255, 0, 0, 255))
        .unwrap()
        .save_png(&reference_path)
        .unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "inspect",
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--reference",
            reference_path.to_str().unwrap(),
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run inspect");
    assert!(
        run.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["data"]["frame"], 0);
    assert!(response["data"]["metadata"]["alpha"]["mean"]
        .as_f64()
        .unwrap()
        > 254.0);
    let ssim = response["data"]["reference"]["comparison"]["ssim"]
        .as_f64()
        .unwrap();
    assert!(ssim > 0.999, "SSIM was {ssim}");

    let timeline = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "inspect",
            "--project",
            scene_path.to_str().unwrap(),
            "--timeline",
            "0:2",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run timeline inspect");
    assert!(timeline.status.success());
    let timeline_response: serde_json::Value =
        serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(timeline_response["data"]["frames"].as_array().unwrap().len(), 2);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn install_and_uninstall_are_manifest_driven() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-install-{}-{unique}",
        std::process::id()
    ));

    let install = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "install",
            "--path",
            root.to_str().unwrap(),
            "--no-path",
            "--json",
        ])
        .output()
        .expect("run install");
    assert!(
        install.status.success(),
        "install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    let installed: serde_json::Value = serde_json::from_slice(&install.stdout).unwrap();
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["data"]["path_registered"], false);
    assert_eq!(installed["data"]["verified"], true);

    let engine = root.join("bin").join(ninocut_install::ENGINE_FILE);
    assert!(engine.is_file(), "installed engine missing at {}", engine.display());
    let version = Command::new(&engine)
        .args(["version", "--json"])
        .output()
        .expect("run installed engine");
    assert!(version.status.success());
    let version_json: serde_json::Value = serde_json::from_slice(&version.stdout).unwrap();
    assert_eq!(version_json["ok"], true);

    let uninstall = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(["uninstall", "--path", root.to_str().unwrap(), "--json"])
        .output()
        .expect("run uninstall");
    assert!(
        uninstall.status.success(),
        "uninstall failed: {}",
        String::from_utf8_lossy(&uninstall.stderr)
    );
    let removed: serde_json::Value = serde_json::from_slice(&uninstall.stdout).unwrap();
    assert_eq!(removed["ok"], true);
    assert_eq!(removed["data"]["root_removed"], true);
    assert_eq!(removed["data"]["residue_clean"], true);
    assert!(!root.exists(), "install root still exists");
}

#[test]
fn project_create_open_and_close_use_a_session() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-project-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session.json");

    let create = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "create",
            "Demo Project",
            "--path",
            root.to_str().unwrap(),
            "--json",
        ])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("run project create");
    assert!(
        create.status.success(),
        "project create failed: {}",
        String::from_utf8_lossy(&create.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&create.stdout).unwrap();
    assert_eq!(created["ok"], true);
    assert_eq!(created["data"]["name"], "Demo Project");
    let project_dir = root.join("Demo-Project");
    assert!(project_dir.join("project.json").is_file());
    assert!(session.is_file());

    let close = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(["project", "close", "--json"])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("run project close");
    assert!(close.status.success());
    let closed: serde_json::Value = serde_json::from_slice(&close.stdout).unwrap();
    assert_eq!(closed["data"]["closed"], true);
    assert!(!session.exists());

    let open = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "open",
            project_dir.to_str().unwrap(),
            "--json",
        ])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("run project open");
    assert!(
        open.status.success(),
        "project open failed: {}",
        String::from_utf8_lossy(&open.stderr)
    );
    let opened: serde_json::Value = serde_json::from_slice(&open.stdout).unwrap();
    assert_eq!(opened["data"]["opened"], true);
    assert_eq!(opened["data"]["nodes"], 0);
    assert!(session.is_file());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_uses_the_open_project_session_and_assets() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_engine::Project;
    use ninocut_scene::Node;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-session-render-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session.json");
    let project_file = root.join("project.json");

    let mut project = Project::new("Session Render", 32.0, 32.0).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(32.0, 32.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(node).unwrap();
    project.save(&project_file).unwrap();

    let open = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "open",
            project_file.to_str().unwrap(),
            "--json",
        ])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("open project");
    assert!(open.status.success());

    let output_path = root.join("frame.png");
    let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            "--output",
            output_path.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("render session project");
    assert!(
        render.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&render.stderr)
    );
    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    assert_eq!(frame.pixel(16, 16), Some([255, 0, 0, 255]));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn update_check_reports_the_installation_plan() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-update-{}-{unique}",
        std::process::id()
    ));

    let install = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "install",
            "--path",
            root.to_str().unwrap(),
            "--no-path",
            "--json",
        ])
        .output()
        .expect("run install");
    assert!(install.status.success());

    let check = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "update",
            "--check",
            "--path",
            root.to_str().unwrap(),
            "--version",
            "9.9.9",
            "--json",
        ])
        .output()
        .expect("run update check");
    assert!(
        check.status.success(),
        "update check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    assert_eq!(response["ok"], true);
    assert_eq!(response["data"]["current"], env!("CARGO_PKG_VERSION"));
    assert_eq!(response["data"]["target"], "9.9.9");
    assert_eq!(response["data"]["action"], "upgrade");

    let uninstall = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(["uninstall", "--path", root.to_str().unwrap(), "--json"])
        .output()
        .expect("run uninstall");
    assert!(uninstall.status.success());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn checkpoints_capture_list_compare_and_restore() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-checkpoints-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session.json");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ninocut"))
            .args(args)
            .env("NINOCUT_SESSION_FILE", &session)
            .output()
            .expect("run checkpoint command")
    };

    let create_project = run(&[
        "project",
        "create",
        "Checkpoint Demo",
        "--path",
        root.to_str().unwrap(),
        "--json",
    ]);
    assert!(create_project.status.success());

    let create = run(&["checkpoint", "create", "--label", "before", "--json"]);
    assert!(
        create.status.success(),
        "checkpoint create failed: {}",
        String::from_utf8_lossy(&create.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&create.stdout).unwrap();
    let id = created["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["data"]["label"], "before");

    let list = run(&["checkpoint", "list", "--json"]);
    assert!(list.status.success());
    let listed: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);

    let compare = run(&["checkpoint", "compare", &id, &id, "--json"]);
    assert!(compare.status.success());
    let compared: serde_json::Value = serde_json::from_slice(&compare.stdout).unwrap();
    assert_eq!(compared["data"]["equal"], true);

    let restore = run(&["checkpoint", "restore", &id, "--json"]);
    assert!(
        restore.status.success(),
        "checkpoint restore failed: {}",
        String::from_utf8_lossy(&restore.stderr)
    );
    let restored: serde_json::Value = serde_json::from_slice(&restore.stdout).unwrap();
    assert_eq!(restored["data"]["restored"], true);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn daemon_start_logs_and_stop_work_over_the_local_protocol() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-daemon-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let endpoint = root.join("daemon.json");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ninocut"))
            .args(args)
            .env("NINOCUT_DAEMON_ENDPOINT", &endpoint)
            .output()
            .expect("run daemon command")
    };

    let mut start = run(&["start", "--json"]);
    for _ in 0..20 {
        if start.status.success() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        start = run(&["start", "--json"]);
    }
    assert!(
        start.status.success(),
        "start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&start.stdout),
        String::from_utf8_lossy(&start.stderr)
    );
    let started: serde_json::Value = serde_json::from_slice(&start.stdout).unwrap();
    assert_eq!(started["ok"], true);
    assert_eq!(started["data"]["version"], env!("CARGO_PKG_VERSION"));

    let logs = run(&["logs", "--json"]);
    assert!(logs.status.success());
    let logs_json: serde_json::Value = serde_json::from_slice(&logs.stdout).unwrap();
    assert!(!logs_json["data"].as_array().unwrap().is_empty());

    let stop = run(&["stop", "--json"]);
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    let stopped: serde_json::Value = serde_json::from_slice(&stop.stdout).unwrap();
    assert_eq!(stopped["data"]["stopped"], true);
    for _ in 0..40 {
        if !endpoint.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!endpoint.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn inspect_compares_against_a_video_reference() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    if ninocut_video::Ffmpeg::find().is_err() {
        eprintln!("FFmpeg unavailable, skipping video-reference test");
        return;
    }

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-video-ref-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let mut scene = Scene::new(64.0, 64.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(64.0, 64.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let reference = root.join("reference.mp4");

    let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            scene_path.to_str().unwrap(),
            "--output",
            reference.to_str().unwrap(),
            "--frames",
            "0:2",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render reference");
    assert!(render.status.success());

    let inspect = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "inspect",
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--reference",
            reference.to_str().unwrap(),
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("inspect video reference");
    assert!(
        inspect.status.success(),
        "inspect failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(report["ok"], true);
    let ssim = report["data"]["reference"]["comparison"]["ssim"]
        .as_f64()
        .unwrap();
    assert!(ssim > 0.9, "video reference SSIM was {ssim}");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_muxes_a_wav_soundtrack() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-audio-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let audio = root.join("tone.wav");
    ninocut_video::AudioBuffer::tone(48_000, 2, 0.2, 440.0, 0.2)
        .unwrap()
        .write_wav(&audio)
        .unwrap();
    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(5, 10, 15, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output = root.join("audio.mp4");

    let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            scene_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--audio",
            audio.to_str().unwrap(),
            "--frames",
            "0:6",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render with audio");
    assert!(
        render.status.success(),
        "audio render failed: {}",
        String::from_utf8_lossy(&render.stderr)
    );
    let bytes = std::fs::read(&output).unwrap();
    assert!(bytes.len() > 12);
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));
    let (frames, audio) = ninocut_codec::decode_native_mp4(&bytes).unwrap();
    assert_eq!(frames.len(), 6);
    let audio = audio.expect("native MP4 must contain audio");
    assert_eq!(audio.sample_rate(), 48_000);
    assert_eq!(audio.channels(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn materialize_html_command_creates_addressable_scene_nodes() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, NodeKind, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-html-materialize-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let scene_path = root.join("scene.json");
    let mut scene = Scene::new(100.0, 100.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let html_id = NodeId::new("html").unwrap();
    scene
        .add_node(Node::new(
            html_id,
            NodeKind::html(
                "<div id='card' style='width:40px;height:40px;background-color:#ff0000'></div>",
                Vec2::new(100.0, 100.0),
            ),
        ))
        .unwrap();
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();

    let materialize = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "materialize-html",
            "--project",
            scene_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("materialize html");
    assert!(
        materialize.status.success(),
        "materialize failed: {}",
        String::from_utf8_lossy(&materialize.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&materialize.stdout).unwrap();
    assert_eq!(response["data"]["html_nodes"], 1);
    assert!(response["data"]["created_nodes"].as_u64().unwrap() > 0);

    let saved = std::fs::read_to_string(&scene_path).unwrap();
    assert!(saved.contains("html:card"));

    let output = root.join("frame.png");
    let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            scene_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render materialized scene");
    assert!(render.status.success());
    let frame = ninocut_render::Frame::load_png(&output).unwrap();
    let pixel = frame.pixel(10, 10).unwrap();
    assert!(pixel[0] > 240, "materialized red was {}", pixel[0]);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn install_from_a_release_payload_directory() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-payload-{}-{unique}",
        std::process::id()
    ));
    let payload = root.join("payload");
    let bin = payload.join("bin");
    let app = payload.join("app").join(env!("CARGO_PKG_VERSION"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&app).unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_ninocut"),
        bin.join(ninocut_install::ENGINE_FILE),
    )
    .unwrap();
    std::fs::write(app.join("release-marker.txt"), b"payload").unwrap();
    let install_root = root.join("install");

    let install = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "install",
            "--from",
            payload.to_str().unwrap(),
            "--path",
            install_root.to_str().unwrap(),
            "--no-path",
            "--json",
        ])
        .output()
        .expect("install payload");
    assert!(
        install.status.success(),
        "payload install failed: {}",
        String::from_utf8_lossy(&install.stderr)
    );
    assert!(install_root
        .join("app")
        .join(env!("CARGO_PKG_VERSION"))
        .join("release-marker.txt")
        .is_file());
    let engine = install_root.join("bin").join(ninocut_install::ENGINE_FILE);
    assert!(engine.is_file());
    let version = Command::new(&engine)
        .args(["version", "--json"])
        .output()
        .expect("run installed engine");
    assert!(version.status.success());

    let uninstall = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "uninstall",
            "--path",
            install_root.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("uninstall payload");
    assert!(uninstall.status.success());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn project_run_script_reports_the_removed_javascript_runtime() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId};
    use ninocut_scene::{Node, NodeKind, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-run-script-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let scene_path = root.join("scene.json");
    let script_path = root.join("script.js");
    std::fs::write(
        &script_path,
        "document.getElementById('title').textContent = 'Changed';",
    )
    .unwrap();

    let mut scene = Scene::new(80.0, 80.0, Color::BLACK).unwrap();
    let title = NodeId::new("title").unwrap();
    let mut text = Node::new(title, NodeKind::text("Original"));
    text.transform.position = ninocut_core::Vec3::new(4.0, 4.0, 0.0);
    scene.add_node(text).unwrap();
    let saved = scene.to_json_pretty().unwrap();
    std::fs::write(&scene_path, &saved).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "run-script",
            script_path.to_str().unwrap(),
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "12",
            "--json",
        ])
        .output()
        .expect("run script");
    assert_eq!(
        output.status.code(),
        Some(10),
        "run-script should report not_implemented: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["ok"], false);
    assert_eq!(response["command"], "project.run-script");
    assert_eq!(response["error"]["code"], "not_implemented");
    assert!(
        response["error"]["message"]
            .as_str()
            .unwrap()
            .contains("JavaScript runtime was removed"),
        "unexpected message: {}",
        response["error"]["message"]
    );
    assert_eq!(std::fs::read_to_string(&scene_path).unwrap(), saved);

    // The legacy `--script` spelling still parses and reports the same stub.
    let flagged = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "run-script",
            "--script",
            script_path.to_str().unwrap(),
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--json",
        ])
        .output()
        .expect("run script with --script");
    assert_eq!(flagged.status.code(), Some(10));
    let flagged_response: serde_json::Value =
        serde_json::from_slice(&flagged.stdout).unwrap();
    assert_eq!(flagged_response["error"]["code"], "not_implemented");
    assert_eq!(std::fs::read_to_string(&scene_path).unwrap(), saved);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_honors_timeline_image_clips() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, Color, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_render::Frame;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-timeline-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let asset = AssetId::new("overlay").unwrap();
    Frame::filled(2, 2, Color::from_srgba8(0, 0, 255, 255))
        .unwrap()
        .save_png(&root.join("overlay.png"))
        .unwrap();

    let mut project = Project::new("Timeline", 8.0, 8.0).unwrap();
    project
        .assets
        .insert(asset.clone(), "overlay.png".to_string());
    let mut timeline =
        Timeline::new(FrameRate::new(30, 1).unwrap(), Time::new(2, 1).unwrap()).unwrap();
    let mut track = Track::new(
        TrackId::new("video").unwrap(),
        "Video",
        TrackKind::Video,
    );
    track.clips.push(
        TimelineClip::new(
            ClipId::new("intro").unwrap(),
            "Intro",
            ClipKind::Image,
            Time::new(1, 2).unwrap(),
            Time::new(1, 1).unwrap(),
        )
        .with_asset(asset),
    );
    timeline.add_track(track).unwrap();
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let before = root.join("before.png");
    let before_run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            before.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render before clip");
    assert!(
        before_run.status.success(),
        "before render failed: {}",
        String::from_utf8_lossy(&before_run.stderr)
    );
    let before_frame = Frame::load_png(&before).unwrap();
    let before_pixel = before_frame.pixel(4, 4).unwrap();
    assert!(before_pixel[2] < 16, "scene before clip was {:?}", before_pixel);

    let during = root.join("during.png");
    let during_run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            during.to_str().unwrap(),
            "--frame",
            "15",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render during clip");
    assert!(
        during_run.status.success(),
        "during render failed: {}",
        String::from_utf8_lossy(&during_run.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&during_run.stdout).unwrap();
    assert!(summary["data"]["warnings"].as_array().unwrap().is_empty());
    let during_frame = Frame::load_png(&during).unwrap();
    let during_pixel = during_frame.pixel(4, 4).unwrap();
    assert!(
        during_pixel[2] > 240,
        "timeline overlay was not composited: {:?}",
        during_pixel
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn render_composites_timeline_video_and_mixes_audio() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, Color, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_render::Frame;
    use ninocut_video::{AudioBuffer, ExportProfile, Ffmpeg, VideoEncoder};

    let ffmpeg = match Ffmpeg::find() {
        Ok(ffmpeg) => ffmpeg,
        Err(error) => {
            eprintln!("FFmpeg unavailable, skipping timeline video test: {error}");
            return;
        }
    };
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-timeline-media-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();

    let rate = FrameRate::new(30, 1).unwrap();
    let clip_path = root.join("clip.mp4");
    let profile = ExportProfile::new(16, 16, rate);
    let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &clip_path).unwrap();
    for _ in 0..12 {
        encoder
            .write_frame(&Frame::filled(16, 16, Color::from_srgba8(220, 30, 20, 255)).unwrap())
            .unwrap();
    }
    encoder.finish().unwrap();
    let tone_path = root.join("tone.wav");
    AudioBuffer::tone(48_000, 2, 0.5, 440.0, 0.3)
        .unwrap()
        .write_wav(&tone_path)
        .unwrap();

    let video_asset = AssetId::new("clip").unwrap();
    let audio_asset = AssetId::new("tone").unwrap();
    let mut project = Project::new("TimelineMedia", 16.0, 16.0).unwrap();
    project
        .assets
        .insert(video_asset.clone(), "clip.mp4".to_string());
    project
        .assets
        .insert(audio_asset.clone(), "tone.wav".to_string());
    let mut timeline = Timeline::new(rate, Time::new(2, 1).unwrap()).unwrap();
    let mut video = Track::new(TrackId::new("video").unwrap(), "Video", TrackKind::Video);
    video.clips.push(
        TimelineClip::new(
            ClipId::new("shot").unwrap(),
            "Shot",
            ClipKind::Video,
            Time::new(1, 2).unwrap(),
            Time::new(1, 2).unwrap(),
        )
        .with_asset(video_asset),
    );
    timeline.add_track(video).unwrap();
    let mut audio = Track::new(TrackId::new("audio").unwrap(), "Audio", TrackKind::Audio);
    audio.clips.push(
        TimelineClip::new(
            ClipId::new("music").unwrap(),
            "Music",
            ClipKind::Audio,
            Time::ZERO,
            Time::new(1, 2).unwrap(),
        )
        .with_asset(audio_asset),
    );
    timeline.add_track(audio).unwrap();
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let output = root.join("out.mp4");
    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--frames",
            "0:20",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("render timeline media");
    assert!(
        run.status.success(),
        "timeline media render failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let warnings = summary["data"]["warnings"].as_array().unwrap();
    assert!(
        warnings.is_empty(),
        "timeline media warnings: {warnings:?}"
    );
    assert_eq!(ffmpeg.audio_codec(&output).unwrap().as_deref(), Some("aac"));
    let decoded = ffmpeg.decode_frame_at(&output, 16, rate, 16, 16).unwrap();
    let pixel = decoded.pixel(8, 8).unwrap();
    assert!(pixel[0] > 150, "timeline video overlay was {:?}", pixel);
    let mixed = ffmpeg.decode_audio(&output, 48_000, 2).unwrap();
    assert!(mixed.samples().iter().any(|sample| sample.abs() > 0.01));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn single_clip_export_matches_full_timeline_frames() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, Color, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_render::Frame;

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-clip-export-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let blue = AssetId::new("blue").unwrap();
    let red = AssetId::new("red").unwrap();
    Frame::filled(2, 2, Color::from_srgba8(0, 0, 255, 255))
        .unwrap()
        .save_png(&root.join("blue.png"))
        .unwrap();
    Frame::filled(2, 2, Color::from_srgba8(255, 0, 0, 255))
        .unwrap()
        .save_png(&root.join("red.png"))
        .unwrap();

    let mut project = Project::new("ClipExport", 8.0, 8.0).unwrap();
    project.assets.insert(blue.clone(), "blue.png".to_string());
    project.assets.insert(red.clone(), "red.png".to_string());
    let rate = FrameRate::new(30, 1).unwrap();
    let mut timeline = Timeline::new(rate, Time::new(2, 1).unwrap()).unwrap();
    let mut bottom = Track::new(TrackId::new("bottom").unwrap(), "Bottom", TrackKind::Video);
    bottom.clips.push(
        TimelineClip::new(
            ClipId::new("intro").unwrap(),
            "Intro",
            ClipKind::Image,
            Time::new(1, 2).unwrap(),
            Time::new(1, 1).unwrap(),
        )
        .with_asset(blue),
    );
    timeline.add_track(bottom).unwrap();
    let mut top = Track::new(TrackId::new("top").unwrap(), "Top", TrackKind::Video);
    top.clips.push(
        TimelineClip::new(
            ClipId::new("badge").unwrap(),
            "Badge",
            ClipKind::Image,
            Time::new(1, 2).unwrap(),
            Time::new(1, 1).unwrap(),
        )
        .with_asset(red),
    );
    timeline.add_track(top).unwrap();
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let full = root.join("full.png");
    let full_run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            full.to_str().unwrap(),
            "--frame",
            "15",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("full render");
    assert!(
        full_run.status.success(),
        "full render failed: {}",
        String::from_utf8_lossy(&full_run.stderr)
    );

    let intro = root.join("intro.png");
    let intro_run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            intro.to_str().unwrap(),
            "--clip",
            "intro",
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("clip render");
    assert!(
        intro_run.status.success(),
        "clip render failed: {}",
        String::from_utf8_lossy(&intro_run.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&intro_run.stdout).unwrap();
    assert_eq!(summary["data"]["clip"], "intro");
    let intro_frame = Frame::load_png(&intro).unwrap();
    let intro_pixel = intro_frame.pixel(4, 4).unwrap();
    assert!(intro_pixel[2] > 240 && intro_pixel[0] < 16, "{intro_pixel:?}");

    let badge = root.join("badge.png");
    let badge_run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            badge.to_str().unwrap(),
            "--clip",
            "badge",
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("badge render");
    assert!(badge_run.status.success());
    let full_frame = Frame::load_png(&full).unwrap();
    let badge_frame = Frame::load_png(&badge).unwrap();
    assert_eq!(
        full_frame.pixels(),
        badge_frame.pixels(),
        "single-clip export must match the full timeline frame"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn long_export_keeps_audio_synchronized() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_video::{AudioBuffer, Ffmpeg};

    let ffmpeg = match Ffmpeg::find() {
        Ok(ffmpeg) => ffmpeg,
        Err(error) => {
            eprintln!("FFmpeg unavailable, skipping sync test: {error}");
            return;
        }
    };
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-sync-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let tone = AssetId::new("tone").unwrap();
    AudioBuffer::tone(48_000, 2, 10.0, 440.0, 0.3)
        .unwrap()
        .write_wav(&root.join("tone.wav"))
        .unwrap();

    let rate = FrameRate::new(30, 1).unwrap();
    let mut project = Project::new("Sync", 8.0, 8.0).unwrap();
    project.assets.insert(tone.clone(), "tone.wav".to_string());
    let mut timeline = Timeline::new(rate, Time::new(11, 1).unwrap()).unwrap();
    let mut track = Track::new(TrackId::new("audio").unwrap(), "Audio", TrackKind::Audio);
    track.clips.push(
        TimelineClip::new(
            ClipId::new("music").unwrap(),
            "Music",
            ClipKind::Audio,
            Time::ZERO,
            Time::new(10, 1).unwrap(),
        )
        .with_asset(tone),
    );
    timeline.add_track(track).unwrap();
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let output = root.join("sync.mp4");
    let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project_path.to_str().unwrap(),
            "--output",
            output.to_str().unwrap(),
            "--frames",
            "0:300",
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("long export");
    assert!(
        run.status.success(),
        "long export failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let decoded = ffmpeg.decode_audio(&output, 48_000, 2).unwrap();
    let tolerance = 0.05 * 48_000.0;
    let first_sound = decoded
        .samples()
        .iter()
        .position(|sample| sample.abs() > 0.02)
        .expect("export has no audible samples");
    assert!(
        first_sound as f64 <= tolerance,
        "audio starts at sample {first_sound}, tolerance {tolerance}"
    );
    let expected = 10.0 * 48_000.0;
    let actual = decoded.frame_count() as f64;
    assert!(
        (actual - expected).abs() <= 0.1 * 48_000.0,
        "audio length {actual} differs from {expected}"
    );
    let tail = &decoded.samples()[decoded.samples().len().saturating_sub(4_800)..];
    assert!(
        tail.iter().any(|sample| sample.abs() > 0.01),
        "audio is silent at the end of the export"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn inspect_evidence_pack_crops_out_of_bounds_objects() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-evidence-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let scene_path = root.join("scene.json");
    let mut scene = Scene::new(64.0, 64.0, Color::BLACK).unwrap();
    let mut rect = Node::rect(NodeId::new("escape").unwrap(), Vec2::new(400.0, 400.0));
    rect.transform.position = ninocut_core::Vec3::new(4000.0, 4000.0, 0.0);
    rect.material.fill = Some(Color::WHITE);
    scene.add_node(rect).unwrap();
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let evidence_dir = root.join("evidence");

    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "inspect",
            "--project",
            scene_path.to_str().unwrap(),
            "--frame",
            "0",
            "--evidence",
            evidence_dir.to_str().unwrap(),
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("inspect evidence");
    assert!(
        output.status.success(),
        "evidence inspect failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let evidence = &response["data"]["evidence"];
    assert_eq!(evidence["frame_index"], 0);
    assert!(evidence["summary"]["issues"].as_u64().unwrap() >= 1);
    assert!(evidence["summary"]["errors"].as_u64().unwrap() >= 1);
    assert!(evidence["summary"]["crops"].as_u64().unwrap() >= 1);
    let manifest_path = std::path::PathBuf::from(evidence["manifest"].as_str().unwrap());
    assert!(manifest_path.is_file());
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "ninocut.evidence/v1");
    assert!(evidence_dir.join("frame.png").is_file());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn self_install_embeds_fonts_schemas_and_skills() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-self-install-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let install_root = root.join("install");
    let install = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "install",
            "--path",
            install_root.to_str().unwrap(),
            "--no-path",
            "--json",
        ])
        .output()
        .expect("self install");
    assert!(
        install.status.success(),
        "self install failed: {}",
        String::from_utf8_lossy(&install.stdout)
    );
    let response: serde_json::Value = serde_json::from_slice(&install.stdout).unwrap();
    assert!(response["data"]["embedded_assets"].as_u64().unwrap() >= 18);
    let version = env!("CARGO_PKG_VERSION");
    let app = install_root.join("app").join(version);
    assert!(app.join("fonts").join("NotoSans-Regular.ttf").is_file());
    assert!(app.join("fonts").join("OFL.txt").is_file());
    assert!(app.join("schemas").join("scene.schema.json").is_file());
    assert!(app.join("skills").join("rendering").join("SKILL.md").is_file());
    let bin = install_root.join("bin");
    if cfg!(windows) {
        let bin = install_root.join("bin");
        assert!(bin.join("ffmpeg.exe").is_file());
        assert!(bin.join("ffprobe.exe").is_file());
        assert!(app.join("FFMPEG-LICENSE.txt").is_file());
        assert!(std::fs::read_dir(&bin)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with("avcodec-")));

        // The installed engine must find and run its bundled FFmpeg without PATH.
        let project_root = root.join("video-project");
        std::fs::create_dir_all(&project_root).unwrap();
        let installed_engine = bin.join(ninocut_install::ENGINE_FILE);
        let session = root.join("session.json");
        let create = Command::new(&installed_engine)
            .args([
                "project",
                "create",
                "Bundled Codecs",
                "--path",
                project_root.to_str().unwrap(),
                "--json",
            ])
            .env("NINOCUT_SESSION_FILE", &session)
            .env("PATH", "")
            .output()
            .expect("installed project create");
        assert!(
            create.status.success(),
            "installed project create failed: {}",
            String::from_utf8_lossy(&create.stdout)
        );
        let video_project = std::fs::read_dir(&project_root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path().join("project.json"))
            .find(|path| path.is_file())
            .expect("installed project file");
        let video = root.join("bundled.mp4");
        let render = Command::new(&installed_engine)
            .args([
                "render",
                "start",
                video_project.to_str().unwrap(),
                "--output",
                video.to_str().unwrap(),
                "--frames",
                "0:3",
                "--backend",
                "cpu",
                "--json",
            ])
            .env("PATH", "")
            .output()
            .expect("installed render with bundled FFmpeg");
        assert!(
            render.status.success(),
            "installed render failed: {}",
            String::from_utf8_lossy(&render.stdout)
        );
        assert!(video.metadata().unwrap().len() > 0);
    }

    let uninstall = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "uninstall",
            "--path",
            install_root.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("uninstall self install");
    assert!(
        uninstall.status.success(),
        "uninstall failed: {}",
        String::from_utf8_lossy(&uninstall.stdout)
    );
    let _ = std::fs::remove_dir_all(root);
}
#[test]
fn project_state_forces_and_clears_html_hover_states() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{NodeId, Vec2};
    use ninocut_engine::Project;
    use ninocut_scene::{Node, NodeKind};

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-state-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let project_file = root.join("project.json");

    let markup = r#"<style>
        #card { width: 80px; height: 40px; background-color: #0000ff; }
        #card:hover { background-color: #ff0000; }
    </style><div id="card"></div>"#;
    let mut project = Project::new("State Test", 120.0, 60.0).unwrap();
    project
        .scene
        .add_node(Node::new(
            NodeId::new("hero").unwrap(),
            NodeKind::html(markup, Vec2::new(120.0, 60.0)),
        ))
        .unwrap();
    project.save(&project_file).unwrap();

    let render_pixels = |name: &str| -> Vec<u8> {
        let path = root.join(name);
        let render = Command::new(env!("CARGO_BIN_EXE_ninocut"))
            .args([
                "render",
                "start",
                project_file.to_str().unwrap(),
                "--output",
                path.to_str().unwrap(),
                "--frame",
                "0",
                "--backend",
                "cpu",
                "--json",
            ])
            .output()
            .expect("run render");
        assert!(
            render.status.success(),
            "render failed: {}",
            String::from_utf8_lossy(&render.stderr)
        );
        ninocut_render::Frame::load_png(&path)
            .expect("load rendered PNG")
            .pixels()
            .to_vec()
    };

    let default_pixels = render_pixels("default.png");
    let default_bytes = std::fs::read(root.join("default.png")).unwrap();
    let pixel = |pixels: &[u8], x: usize, y: usize| -> [u8; 4] {
        let offset = (y * 120 + x) * 4;
        [
            pixels[offset],
            pixels[offset + 1],
            pixels[offset + 2],
            pixels[offset + 3],
        ]
    };
    assert_eq!(pixel(&default_pixels, 10, 10), [0, 0, 255, 255]);

    let set = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "state",
            "--project",
            project_file.to_str().unwrap(),
            "--node",
            "hero",
            "--element",
            "card",
            "--state",
            "hover",
            "--json",
        ])
        .output()
        .expect("run project state");
    assert!(
        set.status.success(),
        "project state failed: {}",
        String::from_utf8_lossy(&set.stderr)
    );
    let envelope: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "project.state");
    assert_eq!(envelope["data"]["node"], "hero");
    assert_eq!(envelope["data"]["element"], "card");
    assert_eq!(envelope["data"]["state"], "hover");
    assert_eq!(envelope["data"]["changed"], true);
    assert_eq!(envelope["data"]["elements"], 1);
    assert_eq!(envelope["data"]["states"]["hero"]["card"][0], "hover");

    let hover_pixels = render_pixels("hover.png");
    let hover_bytes = std::fs::read(root.join("hover.png")).unwrap();
    assert_ne!(
        hover_pixels, default_pixels,
        "forcing :hover must change the rendered pixels"
    );
    assert_ne!(
        hover_bytes, default_bytes,
        "forcing :hover must change the rendered PNG bytes"
    );
    assert_eq!(pixel(&hover_pixels, 10, 10), [255, 0, 0, 255]);

    let clear = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "state",
            "--project",
            project_file.to_str().unwrap(),
            "--node",
            "hero",
            "--element",
            "card",
            "--clear",
            "--json",
        ])
        .output()
        .expect("run project state clear");
    assert!(
        clear.status.success(),
        "project state clear failed: {}",
        String::from_utf8_lossy(&clear.stderr)
    );
    let cleared: serde_json::Value = serde_json::from_slice(&clear.stdout).unwrap();
    assert_eq!(cleared["command"], "project.state");
    assert_eq!(cleared["data"]["cleared"], true);
    assert_eq!(cleared["data"]["changed"], true);
    assert_eq!(cleared["data"]["elements"], 0);
    assert_eq!(cleared["data"]["states"], serde_json::json!({}));
    let raw = std::fs::read_to_string(&project_file).unwrap();
    assert!(!raw.contains("html_states"), "cleared states must not persist");

    let cleared_pixels = render_pixels("cleared.png");
    let cleared_bytes = std::fs::read(root.join("cleared.png")).unwrap();
    assert_eq!(
        cleared_pixels, default_pixels,
        "clearing forced states must return the default pixels"
    );
    assert_eq!(
        cleared_bytes, default_bytes,
        "clearing forced states must return the default PNG bytes"
    );

    let missing = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "state",
            "--project",
            project_file.to_str().unwrap(),
            "--node",
            "hero",
            "--element",
            "missing",
            "--state",
            "focus",
            "--json",
        ])
        .output()
        .expect("run project state with an unknown element");
    assert_eq!(missing.status.code(), Some(20));
    let missing_envelope: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing_envelope["ok"], false);
    assert_eq!(missing_envelope["error"]["code"], "not_found");

    let _ = std::fs::remove_dir_all(root);
}

