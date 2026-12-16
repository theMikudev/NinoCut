//! End-to-end coverage that media input decoding (scene video, timeline video
//! overlays, timeline audio mixing, and video references) is fully native and
//! works with no FFmpeg binary discoverable through PATH or NINOCUT_FFMPEG.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
use ninocut_core::{AssetId, Color, FrameRate, NodeId, Time, Vec2};
use ninocut_engine::Project;
use ninocut_scene::{Node, NodeKind, Scene};

fn unique_root(label: &str) -> (PathBuf, PathBuf) {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock must be after 1970")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("create test root");
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    (root, empty_path)
}

fn run_without_ffmpeg(session: &common::TestSession, empty_path: &Path, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .env("PATH", empty_path)
        .env_remove("NINOCUT_FFMPEG")
        .output()
        .expect("run ninocut without FFmpeg")
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "stdout must be valid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&pixel);
    }
    ninocut_codec::Frame::new(width, height, rgba).expect("solid frame")
}

fn assert_success(output: &Output, context: &str) {
    assert!(
        output.status.success(),
        "{context} failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn tone_audio(sample_rate: u32, channels: u16, seconds: f32) -> ninocut_codec::AudioBuffer {
    let frames = (seconds * sample_rate as f32).round() as usize;
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        let time = frame as f32 / sample_rate as f32;
        let value = (std::f32::consts::TAU * 440.0 * time).sin() * 0.3;
        let sample = (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        for _ in 0..channels {
            samples.push(sample);
        }
    }
    ninocut_codec::AudioBuffer::new(sample_rate, channels, samples).expect("tone audio")
}

#[test]
fn scene_video_h264_renders_without_ffmpeg() {
    let session = common::TestSession::new("native-media-scene-video");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    let clip_path = root.join("clip.mp4");
    let frames = vec![
        solid_frame(16, 16, [255, 0, 0, 255]),
        solid_frame(16, 16, [0, 255, 0, 255]),
        solid_frame(16, 16, [0, 0, 255, 255]),
        solid_frame(16, 16, [255, 255, 0, 255]),
    ];
    let clip_bytes =
        ninocut_codec::encode_h264_mp4(&frames, 30, 1, 85, None).expect("encode H.264 fixture");
    std::fs::write(&clip_path, clip_bytes).expect("write H.264 fixture");

    let asset = AssetId::new("clip").expect("valid asset id");
    let mut project = Project::new("NativeMediaScene", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(asset.clone(), "clip.mp4".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("valid node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let first = root.join("frame-0.png");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            first.to_str().expect("output path must be UTF-8"),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert_success(&render, "native scene video frame 0");
    let envelope = json(&render);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["frames"], 1);
    assert_eq!(envelope["data"]["width"], 16);
    assert_eq!(envelope["data"]["height"], 16);
    let warnings = envelope["data"]["warnings"]
        .as_array()
        .expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert_ne!(code, "scene_video_probe", "unexpected warning: {warning}");
        assert_ne!(code, "scene_video_decode", "unexpected warning: {warning}");
        assert_ne!(code, "unsupported_video", "unexpected warning: {warning}");
        assert_ne!(code, "missing_video_asset", "unexpected warning: {warning}");
    }
    let frame = ninocut_render::Frame::load_png(&first).expect("load frame 0");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[0] > 150 && pixel[2] < 100,
        "frame 0 should show the decoded red source frame, got {pixel:?}"
    );

    let second = root.join("frame-2.png");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            second.to_str().expect("output path must be UTF-8"),
            "--frame",
            "2",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert_success(&render, "native scene video frame 2");
    let frame = ninocut_render::Frame::load_png(&second).expect("load frame 2");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[2] > 150 && pixel[0] < 100,
        "frame 2 should show the decoded blue source frame, got {pixel:?}"
    );
    assert_ne!(
        std::fs::read(&first).expect("read frame 0"),
        std::fs::read(&second).expect("read frame 2"),
        "video frames at different source times must differ"
    );

}

#[test]
fn timeline_aac_audio_renders_without_ffmpeg() {
    let session = common::TestSession::new("native-media-timeline-audio");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    let clip_path = root.join("clip-aac.mp4");
    let video_frames = vec![
        solid_frame(16, 16, [20, 160, 40, 255]),
        solid_frame(16, 16, [20, 160, 40, 255]),
    ];
    let audio = tone_audio(48_000, 2, 0.5);
    let clip_bytes = ninocut_codec::encode_h264_aac_mp4(&video_frames, 30, 1, 85, &audio)
        .expect("encode H.264/AAC fixture");
    std::fs::write(&clip_path, clip_bytes).expect("write H.264/AAC fixture");

    let audio_asset = AssetId::new("clip-audio").expect("valid asset id");
    let rate = FrameRate::new(30, 1).expect("valid frame rate");
    let mut project = Project::new("NativeMediaTimelineAudio", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(audio_asset.clone(), "clip-aac.mp4".to_string());
    let mut timeline = Timeline::new(rate, Time::new(2, 1).expect("valid timeline")).expect("timeline");
    let mut track = Track::new(TrackId::new("audio").expect("track id"), "Audio", TrackKind::Audio);
    track.clips.push(
        TimelineClip::new(
            ClipId::new("music").expect("clip id"),
            "Music",
            ClipKind::Audio,
            Time::ZERO,
            Time::new(1, 2).expect("clip duration"),
        )
        .with_asset(audio_asset),
    );
    timeline.add_track(track).expect("add audio track");
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let output = root.join("out.mp4");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            output.to_str().expect("output path must be UTF-8"),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert_success(&render, "native timeline audio render");
    let envelope = json(&render);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["frames"], 1);
    let warnings = envelope["data"]["warnings"]
        .as_array()
        .expect("warnings array");
    assert!(warnings.is_empty(), "timeline audio warnings: {warnings:?}");

    let bytes = std::fs::read(&output).expect("read rendered MP4");
    let (frames, decoded_audio) =
        ninocut_codec::decode_native_mp4(&bytes).expect("decode rendered MP4 natively");
    assert_eq!(frames.len(), 1);
    let audio = decoded_audio.expect("rendered MP4 must contain AAC audio");
    assert_eq!(audio.sample_rate(), 48_000);
    assert_eq!(audio.channels(), 2);
    let sample_frames = (audio.samples().len() / 2) as f64;
    let expected_frames = 48_000.0 / 30.0;
    assert!(
        (sample_frames - expected_frames).abs() <= 120.0,
        "timeline audio length {sample_frames} differs from expected {expected_frames}"
    );
    assert!(
        audio
            .samples()
            .iter()
            .any(|sample| i32::from(*sample).abs() > 300),
        "timeline audio output is silent"
    );

}

#[test]
fn inspect_video_reference_works_without_ffmpeg() {
    let session = common::TestSession::new("native-media-reference");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("fill").expect("node id"), Vec2::new(32.0, 32.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("add node");
    let scene_path = root.join("scene.json");
    std::fs::write(&scene_path, scene.to_json_pretty().expect("serialize scene"))
        .expect("write scene");

    let reference = root.join("reference.mp4");
    let reference_frames = vec![
        solid_frame(32, 32, [255, 0, 0, 255]),
        solid_frame(32, 32, [255, 0, 0, 255]),
    ];
    let reference_bytes =
        ninocut_codec::encode_h264_mp4(&reference_frames, 30, 1, 85, None)
            .expect("encode reference video");
    std::fs::write(&reference, reference_bytes).expect("write reference video");

    let inspect = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "inspect",
            "--project",
            scene_path.to_str().expect("scene path must be UTF-8"),
            "--frame",
            "0",
            "--reference",
            reference.to_str().expect("reference path must be UTF-8"),
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert_success(&inspect, "native video reference inspect");
    let report = json(&inspect);
    assert_eq!(report["ok"], true);
    let ssim = report["data"]["reference"]["comparison"]["ssim"]
        .as_f64()
        .expect("reference SSIM");
    assert!(ssim > 0.9, "video reference SSIM was {ssim}");

}
