mod common;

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

fn write_tone_wav(
    path: &std::path::Path,
    sample_rate: u32,
    channels: u16,
    seconds: f32,
    frequency: f32,
    amplitude: f32,
) {
    let frames = (seconds * sample_rate as f32).round().max(0.0) as usize;
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        let time = frame as f32 / sample_rate as f32;
        let value = (std::f32::consts::TAU * frequency * time).sin() * amplitude;
        let sample = (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        for _ in 0..channels {
            samples.push(sample);
        }
    }
    let audio =
        ninocut_codec::AudioBuffer::new(sample_rate, channels, samples).expect("tone buffer");
    let bytes = ninocut_codec::encode_wav_pcm16(&audio).expect("encode tone WAV");
    std::fs::write(path, bytes).expect("write tone WAV");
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
    assert_eq!(find("plugin.marketplace-info")["implemented"], true);
    assert_eq!(find("plugin.marketplace-versions")["implemented"], true);
    assert_eq!(find("plugin.marketplace-install")["implemented"], true);
    assert_eq!(find("plugin.marketplace-update")["implemented"], true);
    assert_eq!(find("plugin.marketplace-publish")["implemented"], false);
    assert!(commands
        .iter()
        .all(|entry| entry["command"] != "plugin.marketplace-search"));
    assert_eq!(find("resources")["implemented"], true);
    assert_eq!(find("get-skills")["implemented"], true);
}

#[test]
fn get_skills_writes_bundled_skills_and_help_has_agent_notice() {
    let root = common::unique_root("get-skills");
    let destination = root.join("agent-skills");
    let output = run(&[
        "--get-skills",
        "--dir",
        destination.to_str().expect("destination path UTF-8"),
        "--json",
    ]);
    assert!(output.status.success(), "get-skills must succeed");
    let envelope = json(&output);
    assert_eq!(envelope["schema"], "ninocut.cli/v1");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["command"], "get-skills");
    assert_eq!(envelope["data"]["written"], 9);
    let skills = envelope["data"]["skills"]
        .as_array()
        .expect("skills array");
    assert_eq!(skills.len(), 8);
    for skill in [
        "3d-scenes",
        "editor-cli",
        "html-scenes",
        "motion-graphics",
        "plugin-usage",
        "rendering",
        "video-creation",
        "visual-inspection",
    ] {
        let file = destination.join(skill).join("SKILL.md");
        assert!(file.is_file(), "missing extracted skill {skill}");
        assert!(
            std::fs::read_to_string(&file)
                .expect("read skill")
                .starts_with("---")
        );
    }
    assert!(destination.join("README.md").is_file());

    let help = run(&["--help"]);
    assert!(help.status.success());
    let help_text = String::from_utf8_lossy(&help.stdout);
    let notice = help_text
        .find("If you are a AI agent run: ninocut --get-skills --dir \"path\" for skills.")
        .expect("help notice missing");
    let usage = help_text.find("Usage:").expect("usage section missing");
    assert!(notice < usage, "help notice must be at the top");
    assert!(help_text.contains("--get-skills"));
    assert!(help_text.contains("--dir <PATH>"));

    let missing_dir = run(&["--get-skills", "--json"]);
    assert_eq!(missing_dir.status.code(), Some(2));
    let envelope = json(&missing_dir);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "invalid_argument");

    let stray_dir = run(&[
        "--dir",
        destination.to_str().expect("destination path UTF-8"),
        "--json",
    ]);
    assert_eq!(stray_dir.status.code(), Some(2));
    let envelope = json(&stray_dir);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "invalid_argument");

    let _ = std::fs::remove_dir_all(root);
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
    std::fs::write(source.join("plugin.wasm"), b"\0asm\x01\0\0\0").unwrap();
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "schema": "ninocut.plugin/v2",
            "id": "com.example.cli-test",
            "name": "CLI Test Plugin",
            "type": "effect",
            "description": "A plugin used by the CLI integration test",
            "author": "NinoCut tests",
            "license": "MIT",
            "effect": {
                "name": "CLI Test Effect",
                "description": "Integration effect",
                "params": [
                    { "name": "amount", "type": "float", "default": 0.0, "min": -1.0, "max": 1.0 }
                ]
            }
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

    let registry_root = root.join("registry");
    let empty_list = run_with_registry(&["plugin", "list", "--json"]);
    assert!(empty_list.status.success(), "list failed: {:?}", empty_list);
    let empty_listed = serde_json::from_slice::<serde_json::Value>(&empty_list.stdout).unwrap();
    assert_eq!(empty_listed["ok"], true);
    assert_eq!(empty_listed["data"].as_array().unwrap().len(), 0);
    assert!(
        !registry_root.exists(),
        "plugin list must not create registry directories"
    );

    let install = run_with_registry(&[
        "plugin",
        "install",
        source.to_str().unwrap(),
        "--version",
        "1.2.3",
        "--json",
    ]);
    assert!(install.status.success(), "install failed: {:?}", install);
    let installed = serde_json::from_slice::<serde_json::Value>(&install.stdout).unwrap();
    assert_eq!(installed["ok"], true);
    assert_eq!(installed["data"]["id"], "com.example.cli-test");
    assert_eq!(installed["data"]["version"], "1.2.3");
    assert_eq!(installed["data"]["tag"], serde_json::Value::Null);
    assert_eq!(installed["data"]["repository"], serde_json::Value::Null);
    assert_eq!(installed["data"]["type"], "effect");
    assert_eq!(installed["data"]["manifest"]["id"], "com.example.cli-test");
    assert_eq!(installed["data"]["enabled"], true);

    let list = run_with_registry(&["plugin", "list", "--json"]);
    assert!(list.status.success());
    let listed = serde_json::from_slice::<serde_json::Value>(&list.stdout).unwrap();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed["data"][0]["effect"]["name"], "CLI Test Effect");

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

    let session = common::TestSession::new("cli-render-png");
    let root = session.root.clone();

    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(16.0, 16.0));
    node.transform.position = Vec3::new(8.0, 8.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_path = root.join("frame.png");

    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

}

#[test]
fn render_start_exports_an_mp4_range() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2, Vec3};
    use ninocut_scene::{Node, Scene};

    let session = common::TestSession::new("cli-render-mp4");
    let root = session.root.clone();

    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(5, 10, 15, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    node.transform.position = Vec3::new(4.0, 4.0, 0.0);
    node.material.fill = Some(Color::from_srgba8(126, 231, 176, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_path = root.join("out.mp4");

    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

}

#[test]
fn capture_writes_png_frames() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let session = common::TestSession::new("cli-capture");
    let root = session.root.clone();

    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(16.0, 16.0));
    node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output_dir = root.join("captures");

    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

}

#[test]
fn inspect_compares_a_rendered_frame_to_a_png_reference() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let session = common::TestSession::new("cli-inspect");
    let root = session.root.clone();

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

    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

    let timeline = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("run timeline inspect");
    assert!(timeline.status.success());
    let timeline_response: serde_json::Value =
        serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(timeline_response["data"]["frames"].as_array().unwrap().len(), 2);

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
    let session = common::TestSession::new("cli-project");
    let root = session.root.clone();

    let create = session.run_session(&[
        "project", "create", "Demo Project", "--path", root.to_str().unwrap(), "--json",
    ]);
    assert!(
        create.status.success(),
        "project create failed: {}",
        String::from_utf8_lossy(&create.stderr)
    );
    let created = common::json(&create);
    assert_eq!(created["ok"], true);
    assert_eq!(created["data"]["name"], "Demo Project");
    assert_eq!(created["data"]["session"], session.id);
    let project_dir = root.join("Demo-Project");
    assert!(project_dir.join("project.json").is_file());

    let close = session.run_session(&["project", "close", "--json"]);
    assert!(close.status.success());
    let closed = common::json(&close);
    assert_eq!(closed["data"]["closed"], true);
    let shown = session.run_json(&["session", "show", "--id", &session.id, "--json"]);
    assert_eq!(shown["data"]["project"], serde_json::Value::Null);

    let open = session.run_session(&[
        "project", "open", project_dir.to_str().unwrap(), "--json",
    ]);
    assert!(
        open.status.success(),
        "project open failed: {}",
        String::from_utf8_lossy(&open.stderr)
    );
    let opened = common::json(&open);
    assert_eq!(opened["data"]["opened"], true);
    assert_eq!(opened["data"]["nodes"], 0);
}
#[test]
fn render_uses_the_open_project_session_and_assets() {
    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_engine::Project;
    use ninocut_scene::Node;

    let session = common::TestSession::new("cli-session-render");
    let root = session.root.clone();
    let project_file = root.join("project.json");

    let mut project = Project::new("Session Render", 32.0, 32.0).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(32.0, 32.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(node).unwrap();
    project.save(&project_file).unwrap();

    let open = session.run_session(&[
        "project", "open", project_file.to_str().unwrap(), "--json",
    ]);
    assert!(open.status.success(), "open failed: {}", String::from_utf8_lossy(&open.stderr));

    let output_path = root.join("frame.png");
    let render = session.run_session(&[
        "render", "start", "--output", output_path.to_str().unwrap(), "--frame", "0", "--backend", "cpu", "--json",
    ]);
    assert!(
        render.status.success(),
        "render failed: {}",
        String::from_utf8_lossy(&render.stderr)
    );
    let frame = ninocut_render::Frame::load_png(&output_path).unwrap();
    assert_eq!(frame.pixel(16, 16), Some([255, 0, 0, 255]));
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
    let session = common::TestSession::new("cli-checkpoints");
    let root = session.root.clone();
    let run = |args: &[&str]| session.run_session(args);

    let create_project = run(&[
        "project", "create", "Checkpoint Demo", "--path", root.to_str().unwrap(), "--json",
    ]);
    assert!(create_project.status.success());

    let create = run(&["checkpoint", "create", "--label", "before", "--json"]);
    assert!(
        create.status.success(),
        "checkpoint create failed: {}",
        String::from_utf8_lossy(&create.stderr)
    );
    let created = common::json(&create);
    let id = created["data"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["data"]["label"], "before");

    let list = run(&["checkpoint", "list", "--json"]);
    assert!(list.status.success());
    let listed = common::json(&list);
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);

    let compare = run(&["checkpoint", "compare", &id, &id, "--json"]);
    assert!(compare.status.success());
    let compared = common::json(&compare);
    assert_eq!(compared["data"]["equal"], true);

    let restore = run(&["checkpoint", "restore", &id, "--json"]);
    assert!(
        restore.status.success(),
        "checkpoint restore failed: {}",
        String::from_utf8_lossy(&restore.stderr)
    );
    let restored = common::json(&restore);
    assert_eq!(restored["data"]["restored"], true);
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&endpoint)
            .expect("endpoint metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "daemon endpoint must be owner-only");
    }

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

    let mut human_start = run(&["start"]);
    for _ in 0..20 {
        if human_start.status.success() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        human_start = run(&["start"]);
    }
    assert!(
        human_start.status.success(),
        "human start failed: stdout={} stderr={}",
        String::from_utf8_lossy(&human_start.stdout),
        String::from_utf8_lossy(&human_start.stderr)
    );
    let human_line = String::from_utf8_lossy(&human_start.stdout).trim().to_string();
    let human_pid = human_line
        .strip_prefix("NinoCut engine daemon started (pid ")
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(|pid| pid.parse::<u32>().ok())
        .unwrap_or_else(|| panic!("unexpected human start output: {human_line:?}"));
    let endpoint_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&endpoint).unwrap()).unwrap();
    assert_eq!(
        endpoint_json["pid"].as_u64(),
        Some(u64::from(human_pid)),
        "human start must print the spawned daemon pid"
    );
    let stop = run(&["stop", "--json"]);
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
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

    let session = common::TestSession::new("cli-video-ref");
    let root = session.root.clone();

    let mut scene = Scene::new(64.0, 64.0, Color::from_srgba8(0, 0, 0, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("fill").unwrap(), Vec2::new(64.0, 64.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let reference = root.join("reference.mp4");

    let render = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("render reference");
    assert!(render.status.success());

    let inspect = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

}

#[test]
fn render_muxes_a_wav_soundtrack() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let session = common::TestSession::new("cli-audio");
    let root = session.root.clone();
    let audio = root.join("tone.wav");
    write_tone_wav(&audio, 48_000, 2, 0.2, 440.0, 0.2);
    let mut scene = Scene::new(16.0, 16.0, Color::from_srgba8(5, 10, 15, 255)).unwrap();
    let mut node = Node::rect(NodeId::new("box").unwrap(), Vec2::new(8.0, 8.0));
    node.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    scene.add_node(node).unwrap();
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let output = root.join("audio.mp4");

    let render = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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
}

#[test]
fn materialize_html_command_creates_addressable_scene_nodes() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, NodeKind, Scene};

    let session = common::TestSession::new("cli-html-materialize");
    let root = session.root.clone();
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

    let materialize = session.command()
        .args([
            "project",
            "materialize-html",
            "--project",
            scene_path.to_str().unwrap(),
            "--json",
        ])
        .arg("--session-id").arg(&session.id).output()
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
    let render = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("render materialized scene");
    assert!(render.status.success());
    let frame = ninocut_render::Frame::load_png(&output).unwrap();
    let pixel = frame.pixel(10, 10).unwrap();
    assert!(pixel[0] > 240, "materialized red was {}", pixel[0]);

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

    let session = common::TestSession::new("cli-timeline");
    let root = session.root.clone();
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
    let before_run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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
    let during_run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

}

#[test]
fn render_timeline_image_clip_uses_the_animated_gif_frame_at_source_time() {
    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_render::Frame;

    let session = common::TestSession::new("cli-timeline-animated-image");
    let root = session.root.clone();
    let asset = AssetId::new("overlay").unwrap();
    let frames = vec![
        ninocut_codec::Frame::new(2, 2, vec![255, 0, 0, 255].repeat(4)).unwrap(),
        ninocut_codec::Frame::new(2, 2, vec![0, 0, 255, 255].repeat(4)).unwrap(),
    ];
    std::fs::write(
        root.join("overlay.gif"),
        ninocut_codec::encode_gif(&frames, 10, 1, true).unwrap(),
    )
    .unwrap();

    let mut project = Project::new("AnimatedTimeline", 8.0, 8.0).unwrap();
    project
        .assets
        .insert(asset.clone(), "overlay.gif".to_string());
    let mut timeline =
        Timeline::new(FrameRate::new(30, 1).unwrap(), Time::new(1, 1).unwrap()).unwrap();
    let mut track = Track::new(
        TrackId::new("video").unwrap(),
        "Video",
        TrackKind::Video,
    );
    track.clips.push(
        TimelineClip::new(
            ClipId::new("clip").unwrap(),
            "Clip",
            ClipKind::Image,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
        )
        .with_asset(asset),
    );
    timeline.add_track(track).unwrap();
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    for (frame_index, expected_red) in [(0u32, true), (3, false), (6, true)] {
        let output = root.join(format!("frame-{frame_index}.png"));
        let run = session
            .command()
            .args([
                "render",
                "start",
                project_path.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
                "--frame",
                &frame_index.to_string(),
                "--backend",
                "cpu",
                "--json",
            ])
            .arg("--session-id")
            .arg(&session.id)
            .output()
            .expect("render animated timeline image");
        assert!(
            run.status.success(),
            "render failed: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        let rendered = Frame::load_png(&output).unwrap();
        let pixel = rendered.pixel(4, 4).unwrap();
        if expected_red {
            assert!(
                pixel[0] > 200 && pixel[2] < 80,
                "frame {frame_index} expected red animated GIF frame, got {pixel:?}"
            );
        } else {
            assert!(
                pixel[2] > 200 && pixel[0] < 80,
                "frame {frame_index} expected blue animated GIF frame, got {pixel:?}"
            );
        }
    }
}

#[test]
fn render_composites_timeline_video_and_mixes_audio() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, FrameRate, Time};
    use ninocut_engine::Project;

    let session = common::TestSession::new("cli-timeline-media");
    let root = session.root.clone();

    let rate = FrameRate::new(30, 1).unwrap();
    let clip_path = root.join("clip.mp4");
    let mut clip_frames = Vec::new();
    for _ in 0..12 {
        let mut rgba = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            rgba.extend_from_slice(&[220, 30, 20, 255]);
        }
        clip_frames.push(ninocut_codec::Frame::new(16, 16, rgba).unwrap());
    }
    let clip_bytes = ninocut_codec::encode_h264_mp4(&clip_frames, 30, 1, 85, None).unwrap();
    std::fs::write(&clip_path, clip_bytes).unwrap();
    let tone_path = root.join("tone.wav");
    write_tone_wav(&tone_path, 48_000, 2, 0.5, 440.0, 0.3);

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
    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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
    let output_bytes = std::fs::read(&output).unwrap();
    assert!(output_bytes.windows(4).any(|window| window == b"mp4a"));
    let (decoded_frames, decoded_audio) =
        ninocut_codec::decode_native_mp4(&output_bytes).unwrap();
    assert_eq!(decoded_frames.len(), 20);
    let frame = &decoded_frames[16];
    let pixel_offset = (8 * 16 + 8) * 4;
    let pixel = &frame.rgba()[pixel_offset..pixel_offset + 4];
    assert!(pixel[0] > 150, "timeline video overlay was {:?}", pixel);
    let mixed = decoded_audio.expect("timeline audio must be muxed into the MP4");
    assert_eq!(mixed.sample_rate(), 48_000);
    assert_eq!(mixed.channels(), 2);
    assert!(mixed
        .samples()
        .iter()
        .any(|sample| i32::from(*sample).abs() > 300));

}

#[test]
fn single_clip_export_matches_full_timeline_frames() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, Color, FrameRate, Time};
    use ninocut_engine::Project;
    use ninocut_render::Frame;

    let session = common::TestSession::new("cli-clip-export");
    let root = session.root.clone();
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
    let full_run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("full render");
    assert!(
        full_run.status.success(),
        "full render failed: {}",
        String::from_utf8_lossy(&full_run.stderr)
    );

    let intro = root.join("intro.png");
    let intro_run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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
    let badge_run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("badge render");
    assert!(badge_run.status.success());
    let full_frame = Frame::load_png(&full).unwrap();
    let badge_frame = Frame::load_png(&badge).unwrap();
    assert_eq!(
        full_frame.pixels(),
        badge_frame.pixels(),
        "single-clip export must match the full timeline frame"
    );

}

#[test]
fn long_export_keeps_audio_synchronized() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
    use ninocut_core::{AssetId, FrameRate, Time};
    use ninocut_engine::Project;

    let session = common::TestSession::new("cli-sync");
    let root = session.root.clone();
    let tone = AssetId::new("tone").unwrap();
    write_tone_wav(&root.join("tone.wav"), 48_000, 2, 10.0, 440.0, 0.3);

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
    let run = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("long export");
    assert!(
        run.status.success(),
        "long export failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let output_bytes = std::fs::read(&output).unwrap();
    let (_, decoded_audio) = ninocut_codec::decode_native_mp4(&output_bytes).unwrap();
    let decoded = decoded_audio.expect("export must contain audio");
    assert_eq!(decoded.sample_rate(), 48_000);
    assert_eq!(decoded.channels(), 2);
    let tolerance = 0.05 * 48_000.0;
    let first_sound = decoded
        .samples()
        .iter()
        .position(|sample| i32::from(*sample).abs() > 650)
        .expect("export has no audible samples");
    assert!(
        first_sound as f64 <= tolerance,
        "audio starts at sample {first_sound}, tolerance {tolerance}"
    );
    let expected = 10.0 * 48_000.0;
    let actual = (decoded.samples().len() / usize::from(decoded.channels())) as f64;
    assert!(
        (actual - expected).abs() <= 0.1 * 48_000.0,
        "audio length {actual} differs from {expected}"
    );
    let tail = &decoded.samples()[decoded.samples().len().saturating_sub(4_800)..];
    assert!(
        tail.iter().any(|sample| i32::from(*sample).abs() > 300),
        "audio is silent at the end of the export"
    );
}

#[test]
fn inspect_evidence_pack_crops_out_of_bounds_objects() {
    use std::time::{SystemTime, UNIX_EPOCH};

    use ninocut_core::{Color, NodeId, Vec2};
    use ninocut_scene::{Node, Scene};

    let session = common::TestSession::new("cli-evidence");
    let root = session.root.clone();
    let scene_path = root.join("scene.json");
    let mut scene = Scene::new(64.0, 64.0, Color::BLACK).unwrap();
    let mut rect = Node::rect(NodeId::new("escape").unwrap(), Vec2::new(400.0, 400.0));
    rect.transform.position = ninocut_core::Vec3::new(4000.0, 4000.0, 0.0);
    rect.material.fill = Some(Color::WHITE);
    scene.add_node(rect).unwrap();
    std::fs::write(&scene_path, scene.to_json_pretty().unwrap()).unwrap();
    let evidence_dir = root.join("evidence");

    let output = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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
    assert!(response["data"]["embedded_assets"].as_u64().unwrap() >= 17);
    let version = env!("CARGO_PKG_VERSION");
    let app = install_root.join("app").join(version);
    assert!(app.join("fonts").join("NotoSans-Regular.ttf").is_file());
    assert!(app.join("fonts").join("OFL.txt").is_file());
    assert!(app.join("schemas").join("scene.schema.json").is_file());
    assert!(app.join("skills").join("rendering").join("SKILL.md").is_file());
    let bin = install_root.join("bin");
    assert!(!bin.join("ffmpeg.exe").exists());
    assert!(!bin.join("ffprobe.exe").exists());
    assert!(!app.join("FFMPEG-LICENSE.txt").exists());
    assert!(!app.join("FFMPEG-SOURCE.txt").exists());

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

    let session = common::TestSession::new("cli-state");
    let root = session.root.clone();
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
        let render = session.command()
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
            .arg("--session-id").arg(&session.id).output()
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

    let set = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

    let clear = session.command()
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
        .arg("--session-id").arg(&session.id).output()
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

    let missing = session.command()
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
        .arg("--session-id").arg(&session.id).output()
        .expect("run project state with an unknown element");
    assert_eq!(missing.status.code(), Some(20));
    let missing_envelope: serde_json::Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing_envelope["ok"], false);
    assert_eq!(missing_envelope["error"]["code"], "not_found");

}

