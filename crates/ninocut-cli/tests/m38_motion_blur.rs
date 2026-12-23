//! M38 CLI surface coverage for native motion blur: flags, typed bounds,
//! dry-run effective settings, capture/inspect forwarding, schema updates, and
//! split-worker forwarding.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_scene::{MotionBlurSettings, Node, Scene};
use serde_json::{json, Value};

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn session_output(session: &TestSession, args: &[String]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut session command")
}

fn ok(session: &TestSession, args: &[String]) -> Value {
    let output = session_output(session, args);
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn err(session: &TestSession, args: &[String], code: &str) -> Value {
    let output = session_output(session, args);
    let value = common::json(&output);
    assert!(
        !output.status.success(),
        "command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn sv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn moving_scene(settings: Option<MotionBlurSettings>) -> Scene {
    let mut scene = Scene::new(16.0, 4.0, Color::BLACK).expect("scene");
    let id = NodeId::new("mover").expect("id");
    let mut node = Node::rect(id.clone(), Vec2::new(4.0, 4.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("node");
    let duration = Time::new(1, 1).expect("duration");
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0))),
            Keyframe::new(duration, AnimValue::vec3(Vec3::new(12.0, 0.0, 0.0))),
        ],
    )
    .expect("channel");
    let mut clip = AnimationClip::new(ClipId::new("move").expect("clip"), "move", duration)
        .expect("clip");
    clip.add_channel(channel).expect("channel");
    scene.attach_animation(&id, clip).expect("animation");
    scene.set_motion_blur(settings).expect("motion blur");
    scene
}

fn write_scene(session: &TestSession, name: &str, scene: &Scene) -> PathBuf {
    let path = session.root.join(name);
    std::fs::write(
        &path,
        scene.to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    path
}

fn assert_motion_blur(
    value: &Value,
    enabled: bool,
    active: bool,
    shutter: f64,
    samples: u64,
    subframes: u64,
) {
    assert_eq!(value["enabled"], json!(enabled), "motion_blur: {value}");
    assert_eq!(value["active"], json!(active), "motion_blur: {value}");
    assert_eq!(
        value["shutter_angle_degrees"].as_f64(),
        Some(shutter),
        "motion_blur: {value}"
    );
    assert_eq!(value["samples"], json!(samples), "motion_blur: {value}");
    assert_eq!(
        value["subframes_per_frame"],
        json!(subframes),
        "motion_blur: {value}"
    );
}

#[test]
fn m38_motion_blur_cli_flags_precedence_capture_inspect_and_schemas() {
    let session = TestSession::new("m38-motion-blur");
    let plain_scene = write_scene(&session, "plain.scene.json", &moving_scene(None));
    let scene_blur = MotionBlurSettings {
        enabled: true,
        shutter_angle_degrees: 90.0,
        samples: 5,
    };
    let configured_scene = write_scene(&session, "configured.scene.json", &moving_scene(Some(scene_blur)));

    // Capabilities and help expose the additive flags on all three commands.
    let capabilities_output = session
        .command()
        .args(["capabilities", "--json"])
        .output()
        .expect("run capabilities");
    assert!(capabilities_output.status.success());
    let capabilities = common::json(&capabilities_output);
    let commands = capabilities["data"].as_array().expect("capabilities array");
    for command_name in ["render.start", "capture", "inspect"] {
        let entry = commands
            .iter()
            .find(|entry| entry["command"] == command_name)
            .unwrap_or_else(|| panic!("missing capability {command_name}"));
        let flags = entry["flags"].as_array().expect("flags");
        for long in ["motion-blur", "no-motion-blur", "shutter-angle", "motion-blur-samples"] {
            assert!(
                flags.iter().any(|flag| flag["long"] == long),
                "{command_name} missing capability flag --{long}: {entry}"
            );
        }
    }
    for args in [
        sv(&["render", "start", "--help"]),
        sv(&["capture", "--help"]),
        sv(&["inspect", "--help"]),
    ] {
        let output = session.command().args(&args).output().expect("run help");
        assert!(output.status.success(), "help failed: {args:?}");
        let text = String::from_utf8_lossy(&output.stdout);
        for flag in ["--motion-blur", "--no-motion-blur", "--shutter-angle", "--motion-blur-samples"] {
            assert!(text.contains(flag), "{args:?} help missing {flag}");
        }
    }

    // Dry-run defaults: disabled/180/8, one subframe per frame.
    let dry_output = path_str(&session.root.join("dry.png"));
    let dry_args = |scene: &Path, extra: &[&str]| {
        let mut args = sv(&[
            "render",
            "start",
            &path_str(scene),
            "--output",
            &dry_output,
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--dry-run",
        ]);
        args.extend(extra.iter().map(|value| (*value).to_owned()));
        args
    };
    let default_dry = ok(&session, &dry_args(&plain_scene, &[]));
    assert_motion_blur(&default_dry["motion_blur"], false, false, 180.0, 8, 1);
    let enabled_dry = ok(
        &session,
        &dry_args(
            &plain_scene,
            &[
                "--motion-blur",
                "--shutter-angle",
                "180",
                "--motion-blur-samples",
                "4",
            ],
        ),
    );
    assert_motion_blur(&enabled_dry["motion_blur"], true, true, 180.0, 4, 4);

    // Scene settings apply when no flag overrides them; CLI wins on conflict.
    let scene_dry = ok(&session, &dry_args(&configured_scene, &[]));
    assert_motion_blur(&scene_dry["motion_blur"], true, true, 90.0, 5, 5);
    let disabled_dry = ok(
        &session,
        &dry_args(
            &configured_scene,
            &[
                "--no-motion-blur",
                "--shutter-angle",
                "240",
                "--motion-blur-samples",
                "6",
            ],
        ),
    );
    assert_motion_blur(&disabled_dry["motion_blur"], false, false, 240.0, 6, 1);
    let zero_shutter_dry = ok(
        &session,
        &dry_args(
            &configured_scene,
            &["--motion-blur", "--shutter-angle", "0", "--motion-blur-samples", "4"],
        ),
    );
    assert_motion_blur(&zero_shutter_dry["motion_blur"], true, false, 0.0, 4, 1);

    // Bounds/types fail typed invalid_argument.
    for (extra, needle) in [
        (vec!["--shutter-angle", "361"], "--shutter-angle"),
        (vec!["--shutter-angle", "-1"], "--shutter-angle"),
        (vec!["--shutter-angle", "NaN"], "--shutter-angle"),
        (vec!["--motion-blur-samples", "0"], "--motion-blur-samples"),
        (vec!["--motion-blur-samples", "33"], "--motion-blur-samples"),
    ] {
        let error = err(&session, &dry_args(&plain_scene, &extra), "invalid_argument");
        let message = error["error"]["message"].as_str().unwrap_or_default();
        assert!(message.contains(needle), "error for {extra:?} unclear: {message}");
    }

    // Real renders: blur changes the motion trail; inactive/override matches sharp.
    let sharp_png = session.root.join("sharp.png");
    let sharp_data = ok(
        &session,
        &sv(&[
            "render",
            "start",
            &path_str(&plain_scene),
            "--output",
            &path_str(&sharp_png),
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
        ]),
    );
    assert_motion_blur(&sharp_data["motion_blur"], false, false, 180.0, 8, 1);
    let blurred_png = session.root.join("blurred.png");
    let blurred_data = ok(
        &session,
        &sv(&[
            "render",
            "start",
            &path_str(&plain_scene),
            "--output",
            &path_str(&blurred_png),
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--motion-blur",
            "--shutter-angle",
            "180",
            "--motion-blur-samples",
            "2",
        ]),
    );
    assert_motion_blur(&blurred_data["motion_blur"], true, true, 180.0, 2, 2);
    let sharp = ninocut_render::Frame::load_png(&sharp_png).expect("load sharp");
    let blurred = ninocut_render::Frame::load_png(&blurred_png).expect("load blurred");
    assert_eq!(sharp.pixel(5, 1), Some([0, 0, 0, 255]));
    let trail = blurred.pixel(5, 1).expect("trail pixel");
    assert!(trail[0] > 0 && trail[0] < 255, "trail pixel {trail:?}");
    let expected = Color::new(0.375, 0.0, 0.0, 1.0).to_srgba8();
    assert!(
        trail[0].abs_diff(expected[0]) <= 3,
        "hand-checked linear trail: actual {trail:?}, expected {expected:?}"
    );

    let no_blur_scene_png = session.root.join("scene-disabled.png");
    ok(
        &session,
        &sv(&[
            "render",
            "start",
            &path_str(&configured_scene),
            "--output",
            &path_str(&no_blur_scene_png),
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--no-motion-blur",
        ]),
    );
    let scene_disabled =
        ninocut_render::Frame::load_png(&no_blur_scene_png).expect("load scene-disabled");
    assert_eq!(scene_disabled.pixels(), sharp.pixels());

    // Capture honors the same flags and reports effective settings.
    let captures = session.root.join("captures");
    let capture_data = ok(
        &session,
        &sv(&[
            "capture",
            "--project",
            &path_str(&plain_scene),
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--motion-blur",
            "--shutter-angle",
            "180",
            "--motion-blur-samples",
            "2",
            "--output",
            &path_str(&captures),
        ]),
    );
    assert_motion_blur(&capture_data["motion_blur"], true, true, 180.0, 2, 2);
    let captured = ninocut_render::Frame::load_png(&captures.join("frame-000001.png"))
        .expect("load captured");
    assert_eq!(captured.pixels(), blurred.pixels());

    // Inspect honors flags, emits effective settings, and matches its schema.
    let inspect_data = ok(
        &session,
        &sv(&[
            "inspect",
            "--project",
            &path_str(&plain_scene),
            "--frame",
            "1",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--motion-blur",
            "--shutter-angle",
            "180",
            "--motion-blur-samples",
            "2",
        ]),
    );
    assert_motion_blur(&inspect_data["motion_blur"], true, true, 180.0, 2, 2);
    ninocut_schemas::validate_document("inspection-report", &inspect_data)
        .expect("inspect report schema");

    // Schema compatibility: legacy and motion-blur documents validate.
    let mut scene = moving_scene(Some(scene_blur));
    scene
        .update_node(&NodeId::new("mover").expect("id"), |node| {
            node.motion_blur = Some(false);
            Ok(())
        })
        .expect("node update");
    let scene_document: Value =
        serde_json::from_str(&scene.to_json().expect("scene json")).expect("scene value");
    assert_eq!(scene_document["motion_blur"]["enabled"], json!(true));
    assert_eq!(scene_document["nodes"]["mover"]["motion_blur"], json!(false));
    ninocut_schemas::validate_document("scene", &scene_document).expect("scene schema");

    let mut legacy_document = scene_document.clone();
    legacy_document
        .as_object_mut()
        .expect("scene object")
        .remove("motion_blur");
    legacy_document["nodes"]["mover"]
        .as_object_mut()
        .expect("node object")
        .remove("motion_blur");
    ninocut_schemas::validate_document("scene", &legacy_document).expect("legacy scene schema");

    let mut project = ninocut_engine::Project::new("MotionBlur", 16.0, 4.0).expect("project");
    project.scene = scene.clone();
    let project_document: Value = serde_json::from_str(
        &project.to_json_pretty().expect("project json"),
    )
    .expect("project value");
    ninocut_schemas::validate_document("project", &project_document).expect("project schema");

    let snapshot = serde_json::to_value(scene.snapshot().expect("snapshot")).expect("snapshot");
    let checkpoint = json!({
        "schema": "ninocut.checkpoint/v1",
        "id": "cp",
        "label": "cp",
        "created": 0,
        "snapshot": snapshot
    });
    ninocut_schemas::validate_document("checkpoint", &checkpoint).expect("checkpoint schema");
}

#[test]
fn split_render_forwards_motion_blur_flags_byte_identically() {
    let session = TestSession::new("m38-motion-blur-split");
    let scene = write_scene(&session, "moving.scene.json", &moving_scene(None));
    let single_path = session.root.join("single.mp4");
    let split_path = session.root.join("split.mp4");
    let args = |output: &Path, split: bool| {
        let mut args = sv(&[
            "render",
            "start",
            &path_str(&scene),
            "--output",
            &path_str(output),
            "--frames",
            "0:4",
            "--fps",
            "2",
            "--backend",
            "cpu",
            "--motion-blur",
            "--shutter-angle",
            "180",
            "--motion-blur-samples",
            "4",
        ]);
        if split {
            args.extend_from_slice(&sv(&["--split", "2"]));
        }
        args
    };
    let single = ok(&session, &args(&single_path, false));
    assert_eq!(single["frames"], 4);
    assert_eq!(single["motion_blur"]["subframes_per_frame"], 4);
    let split = ok(&session, &args(&split_path, true));
    assert_eq!(split["split_jobs"], 2);
    assert_eq!(split["motion_blur"]["subframes_per_frame"], 4);
    let single_bytes = std::fs::read(&single_path).expect("read single");
    let split_bytes = std::fs::read(&split_path).expect("read split");
    assert!(!single_bytes.is_empty());
    assert_eq!(
        single_bytes, split_bytes,
        "split motion blur output must match single-process output byte-identically"
    );
}
