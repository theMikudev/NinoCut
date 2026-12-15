//! End-to-end coverage for scene `NodeKind::Video` nodes: the CLI decodes the
//! current source frame through FFmpeg, the engine composites it like an image,
//! and repeated renders are byte-identical.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{AssetId, Color, FrameRate, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_render::Frame;
use ninocut_scene::{Node, NodeKind};
use ninocut_video::{ExportProfile, Ffmpeg, VideoEncoder};

fn run_render(project: &Path, frame: u64, output: &Path) -> serde_json::Value {
    let result = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "render",
            "start",
            project.to_str().expect("project path is UTF-8"),
            "--output",
            output.to_str().expect("output path is UTF-8"),
            "--frame",
            &frame.to_string(),
            "--backend",
            "cpu",
            "--json",
        ])
        .output()
        .expect("run render");
    assert!(
        result.status.success(),
        "render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).expect("render JSON envelope")
}

#[test]
fn renders_scene_video_nodes_and_repeats_byte_identically() {
    let ffmpeg = match Ffmpeg::find() {
        Ok(ffmpeg) => ffmpeg,
        Err(error) => {
            eprintln!("FFmpeg unavailable, skipping scene video test: {error}");
            return;
        }
    };

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after the Unix epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-scene-video-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(root.join("assets")).expect("create asset directory");

    let rate = FrameRate::new(30, 1).expect("valid frame rate");
    let video_path = root.join("assets").join("clip.mp4");
    let profile = ExportProfile::new(16, 16, rate);
    let mut encoder = VideoEncoder::start(&ffmpeg, &profile, &video_path)
        .expect("start video encoder");
    for index in 0..30u32 {
        let color = if (12..30).contains(&index) {
            Color::from_srgba8(255, 0, 0, 255)
        } else {
            Color::from_srgba8(0, 0, 255, 255)
        };
        let frame = Frame::filled(16, 16, color).expect("filled source frame");
        encoder.write_frame(&frame).expect("write source frame");
    }
    encoder.finish().expect("finish source video");

    let asset = AssetId::new("clip").expect("valid asset id");
    let mut project = Project::new("SceneVideo", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(asset.clone(), "assets/clip.mp4".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("valid node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let first = root.join("frame-15-a.png");
    let response = run_render(&project_path, 15, &first);
    assert_eq!(response["ok"], true, "render envelope: {response}");
    let warnings = response["data"]["warnings"]
        .as_array()
        .expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert_ne!(code, "unsupported_video", "unexpected warning: {warning}");
        assert_ne!(code, "missing_video_asset", "unexpected warning: {warning}");
    }

    let frame = Frame::load_png(&first).expect("load rendered frame");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60,
        "frame 15 should show the decoded red source frame, got {pixel:?}"
    );
    assert_eq!(pixel[3], 255);

    let second = root.join("frame-15-b.png");
    let again = run_render(&project_path, 15, &second);
    assert_eq!(again["ok"], true, "second render envelope: {again}");
    let first_bytes = std::fs::read(&first).expect("read first render");
    let second_bytes = std::fs::read(&second).expect("read second render");
    assert_eq!(
        first_bytes, second_bytes,
        "two renders of the same video frame must be byte-identical"
    );

    let _ = std::fs::remove_dir_all(root);
}