//! CLI coverage for current-frame HTML export.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{Color, NodeId, Time, Vec2, Vec3};
use ninocut_scene::{Node, Scene};
use serde_json::Value;

fn unique_root(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create root");
    root
}

fn run(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON stdout: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn animated_scene() -> Scene {
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let id = NodeId::new("box").expect("node id");
    let mut node = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("add node");
    let duration = Time::new(1, 1).expect("duration");
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0))),
            Keyframe::new(
                duration,
                AnimValue::vec3(Vec3::new(16.0, 8.0, 0.0)),
            ),
        ],
    )
    .expect("channel");
    let mut clip = AnimationClip::new(ClipId::new("move").expect("clip id"), "move", duration)
        .expect("clip");
    clip.add_channel(channel).expect("add channel");
    scene.attach_animation(&id, clip).expect("attach");
    scene
}

fn write_scene(root: &Path) -> PathBuf {
    let path = root.join("scene.json");
    std::fs::write(
        &path,
        animated_scene().to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    path
}

#[test]
fn export_html_exports_requested_frame_with_animation_metadata() {
    let root = unique_root("html-frame");
    let scene = write_scene(&root);
    let output = root.join("frame-15.html");
    let result = run(&[
        "project",
        "export-html",
        "--project",
        scene.to_str().expect("scene path"),
        "--output",
        output.to_str().expect("output path"),
        "--frame",
        "15",
        "--fps",
        "30",
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    let data = &result["data"];
    assert_eq!(data["schema"], "ninocut.htmlframe/v1");
    assert_eq!(data["frame"], 15);
    assert_eq!(data["fps"], "30/1");
    assert_eq!(data["time"]["numerator"], 1);
    assert_eq!(data["time"]["denominator"], 2);
    assert_eq!(data["width"], 32);
    assert_eq!(data["height"], 32);
    assert_eq!(data["backend"], "cpu");
    assert_eq!(data["nodes"], 1);
    assert_eq!(data["overlays"], 0);
    assert_eq!(data["scene_hash"], animated_scene().content_hash_hex().expect("hash"));
    assert!(data["bytes"].as_u64().expect("bytes") > 0);
    assert_eq!(data["parity"]["exact"], 1);
    assert_eq!(data["parity"]["raster_fallback"], 0);
    assert!(data["warnings"].is_array());
    let html = std::fs::read_to_string(&output).expect("export file");
    assert!(html.contains("data-node-id=\"box\""));
    assert!(html.contains("data-frame=\"15\""));
    assert!(!html.contains("<script"));
    assert!(html.contains("\"property\":\"transform.position\""));
    assert!(html.contains("\"linear_progress\":0.5"));
    assert!(html.contains("\"frame\":30"));
    assert_eq!(data["bytes"].as_u64().expect("bytes"), html.len() as u64);
}

#[test]
fn export_html_defaults_to_frame_zero_and_default_frame_rate() {
    let root = unique_root("html-frame-default");
    let scene = write_scene(&root);
    let output = root.join("frame-0.html");
    let result = run(&[
        "project",
        "export-html",
        "--project",
        scene.to_str().expect("scene path"),
        "--output",
        output.to_str().expect("output path"),
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    assert_eq!(result["data"]["frame"], 0);
    assert_eq!(result["data"]["fps"], "30/1");
    assert_eq!(result["data"]["time"]["numerator"], 0);
    assert_eq!(result["data"]["time"]["denominator"], 1);
    assert!(output.is_file());
}
