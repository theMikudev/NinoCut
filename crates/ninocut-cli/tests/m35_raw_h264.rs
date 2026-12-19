//! M35 CLI integration coverage: raw H.264 Annex-B encode/probe/decode,
//! audio-flag rejection, capabilities, and .h264 scene assets.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use ninocut_core::{AssetId, FrameRate, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_render::Frame as RenderFrame;
use ninocut_scene::{Node, NodeKind};
use serde_json::{json, Value};

fn session_output(session: &TestSession, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut session command")
}

fn ok(session: &TestSession, args: &[&str]) -> Value {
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

fn err(session: &TestSession, args: &[&str], code: &str) -> Value {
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

fn global_ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session
        .command()
        .args(args)
        .arg("--json")
        .output()
        .expect("run global ninocut");
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> ninocut_codec::Frame {
    ninocut_codec::Frame::new(width, height, pixel.repeat((width * height) as usize))
        .expect("source frame")
}

fn write_frames(directory: &Path, frames: &[ninocut_codec::Frame]) {
    ninocut_codec::write_png_sequence(frames, directory).expect("write png sequence");
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| {
            let phase = index as f32 * 0.05;
            (phase.sin() * 9_000.0) as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn rgb_mae(left: &ninocut_codec::Frame, right: &ninocut_codec::Frame) -> f64 {
    assert_eq!((left.width(), left.height()), (right.width(), right.height()));
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in left.rgba().chunks_exact(4).zip(right.rgba().chunks_exact(4)) {
        for channel in 0..3 {
            total += u64::from(a[channel].abs_diff(b[channel]));
            count += 1;
        }
    }
    total as f64 / count.max(1) as f64
}

#[test]
fn m35_raw_h264_cli_roundtrip_probe_frames_and_capabilities() {
    let session = TestSession::new("m35-raw-h264");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = vec![
        solid_frame(16, 16, [220, 40, 30, 255]),
        solid_frame(16, 16, [20, 60, 220, 255]),
    ];
    write_frames(&frames_dir, &frames);
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 8_000, 1, 800);

    let output = root.join("clip.h264");
    let encoded = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&output),
            "--fps", "10", "--quality", "85",
        ],
    );
    assert_eq!(encoded["codec"], "h264");
    assert_eq!(encoded["container"], "h264");
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "10/1");
    assert_eq!(encoded["quality"], 85);
    assert_eq!(encoded["audio"], false);
    assert!(encoded["audio_codec"].is_null());
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&output).expect("read raw h264");
    assert_eq!(encoded["bytes"], bytes.len());
    assert!(bytes.starts_with(&[0, 0, 0, 1]));
    assert_eq!(bytes[4] & 0x1f, 7, "raw H.264 must start with SPS");
    assert!(bytes.windows(4).any(|window| window == [0, 0, 0, 1]));

    let output_again = root.join("clip-again.h264");
    ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&output_again),
            "--fps", "10", "--quality", "85",
        ],
    );
    assert_eq!(
        bytes,
        std::fs::read(&output_again).unwrap(),
        "RAW H.264 output must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&output)]);
    assert_eq!(probed["format"], "h264");
    let info = &probed["info"];
    assert_eq!(info["container"], "h264");
    assert_eq!(info["video_codec"], "h264");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([10, 1]));
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["duration_ms"], 200);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);

    let extracted = root.join("extracted");
    let decoded = ok(&session, &["codec", "frames", &path_str(&output), &path_str(&extracted)]);
    assert_eq!(decoded["format"], "h264");
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["width"], 16);
    assert_eq!(decoded["height"], 16);
    assert!(decoded["audio"].is_null());
    for (index, source) in frames.iter().enumerate() {
        let decoded_frame = ninocut_codec::decode_png(
            &std::fs::read(extracted.join(format!("frame-{index:06}.png"))).unwrap(),
        )
        .unwrap();
        assert_eq!((decoded_frame.width(), decoded_frame.height()), (16, 16));
        assert!(rgb_mae(&decoded_frame, source) < 15.0);
    }

    let odd_dir = root.join("odd-frames");
    let odd_frames = vec![
        solid_frame(17, 13, [210, 50, 40, 255]),
        solid_frame(17, 13, [30, 70, 210, 255]),
    ];
    write_frames(&odd_dir, &odd_frames);
    let odd_output = root.join("odd.h264");
    let odd_encoded = ok(
        &session,
        &[
            "codec", "h264", &path_str(&odd_dir), &path_str(&odd_output),
            "--fps", "24", "--quality", "85",
        ],
    );
    assert_eq!(odd_encoded["width"], 17);
    assert_eq!(odd_encoded["height"], 13);
    let odd_probed = ok(&session, &["codec", "probe", &path_str(&odd_output)]);
    assert_eq!(odd_probed["format"], "h264");
    assert_eq!(odd_probed["info"]["width"], 17);
    assert_eq!(odd_probed["info"]["height"], 13);
    assert_eq!(odd_probed["info"]["frame_count"], 2);
    let odd_extracted = root.join("odd-extracted");
    let odd_decoded = ok(
        &session,
        &["codec", "frames", &path_str(&odd_output), &path_str(&odd_extracted)],
    );
    assert_eq!(odd_decoded["frames"], 2);
    assert_eq!(odd_decoded["width"], 17);
    assert_eq!(odd_decoded["height"], 13);

    // Audio flags are rejected for raw .h264 output and leave no partial file.
    let bad_cases: Vec<(&str, Vec<String>)> = vec![
        ("bad-audio.h264", vec!["--audio".into(), path_str(&wav)]),
        ("bad-codec-aac.h264", vec!["--audio-codec".into(), "aac".into()]),
        ("bad-codec-heaac.h264", vec!["--audio-codec".into(), "heaac".into()]),
        ("bad-bitrate.h264", vec!["--audio-bitrate".into(), "64".into()]),
        (
            "bad-all.h264",
            vec![
                "--audio".into(),
                path_str(&wav),
                "--audio-codec".into(),
                "heaac".into(),
                "--audio-bitrate".into(),
                "32".into(),
            ],
        ),
    ];
    for (name, flags) in &bad_cases {
        let bad_output = root.join(name);
        let mut args: Vec<String> = vec![
            "codec".into(),
            "h264".into(),
            path_str(&frames_dir),
            path_str(&bad_output),
            "--fps".into(),
            "10".into(),
        ];
        args.extend(flags.iter().cloned());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        assert!(
            failure["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("audio")),
            "unexpected error: {failure}"
        );
        assert!(!bad_output.exists(), "failed .h264 output must not be left behind");
    }
    err(
        &session,
        &[
            "codec", "frames", &path_str(&output), &path_str(&root.join("bad-audio-frames")),
            "--audio", &path_str(&wav),
        ],
        "invalid_argument",
    );

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats");
    let raw = formats
        .iter()
        .find(|entry| entry["name"] == "h264-annexb")
        .unwrap_or_else(|| panic!("missing h264-annexb format: {formats:?}"));
    assert_eq!(raw["container_format"], "h264");
    assert_eq!(raw["kind"], "video");
    assert_eq!(raw["extensions"], json!(["h264"]));
    assert_eq!(raw["encode"], true);
    assert_eq!(raw["decode"], true);
    assert_eq!(raw["limits"]["max_frames"], 100_000);
    assert_eq!(raw["limits"]["max_side"], 16_384);
    assert_eq!(raw["limits"]["max_nals"], 2_000_000);
    assert_eq!(raw["limits"]["max_bytes"], 1_073_741_824u64);
    assert!(raw["notes"].as_str().is_some_and(|notes| notes.contains("NINOCUT-H264DIM1")));

    let commands = global_ok(&session, &["capabilities"]);
    let entries = commands.as_array().expect("capabilities array");
    let h264_command = entries
        .iter()
        .find(|entry| entry["command"] == "codec.h264")
        .expect("codec.h264 capability");
    assert!(h264_command.to_string().contains("Annex-B"));
    let frames_command = entries
        .iter()
        .find(|entry| entry["command"] == "codec.frames")
        .expect("codec.frames capability");
    assert!(frames_command.to_string().contains("H.264"));
}

fn run_project_render(
    session: &TestSession,
    project: &Path,
    frame_index: u64,
    output: &Path,
) -> Value {
    let output_result = session
        .command()
        .args([
            "render",
            "start",
            project.to_str().expect("project path UTF-8"),
            "--output",
            output.to_str().expect("output path UTF-8"),
            "--frame",
            &frame_index.to_string(),
            "--backend",
            "cpu",
            "--json",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run render");
    let value = common::json(&output_result);
    assert!(
        output_result.status.success(),
        "render failed: {value}\nstderr: {}",
        String::from_utf8_lossy(&output_result.stderr)
    );
    assert_eq!(value["ok"], true, "render envelope: {value}");
    value["data"].clone()
}

fn assert_no_video_warnings(rendered: &Value) {
    let warnings = rendered["warnings"].as_array().expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert!(
            !code.contains("video") && !code.contains("missing"),
            "unexpected video warning: {warning}"
        );
    }
}

fn assert_center_dominant(frame_path: &Path, dominant: usize, label: &str) {
    let frame = RenderFrame::load_png(frame_path).expect("load rendered frame");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    let other_high = (0..3)
        .filter(|channel| *channel != dominant)
        .any(|channel| pixel[channel] > 110);
    assert!(
        pixel[dominant] > 150 && !other_high && pixel[3] == 255,
        "{label} frame center pixel should be channel {dominant}, got {pixel:?}"
    );
}

#[test]
fn m35_raw_h264_asset_import_and_scene_render() {
    let session = TestSession::new("m35-h264-asset");
    let root = session.root.clone();
    let frames_dir = root.join("asset-frames");
    let frames = vec![
        solid_frame(16, 16, [255, 0, 0, 255]),
        solid_frame(16, 16, [0, 255, 0, 255]),
        solid_frame(16, 16, [0, 0, 255, 255]),
        solid_frame(16, 16, [255, 255, 0, 255]),
    ];
    write_frames(&frames_dir, &frames);
    let clip = root.join("clip.h264");
    ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&clip),
            "--fps", "30", "--quality", "85",
        ],
    );

    ok(&session, &["project", "create", "M35RawH264Asset"]);
    let imported = ok(
        &session,
        &[
            "asset", "import", &path_str(&clip), "--id", "clip", "--filename",
            "clip.h264",
        ],
    );
    assert_eq!(imported["kind"], "video_h264");
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().expect("diagnostics");
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "unsupported_asset_extension"
            || entry["code"] == "invalid_asset_content"),
        "unexpected asset diagnostics: {diagnostics:?}"
    );

    let asset = AssetId::new("clip").expect("asset id");
    let mut project = Project::new("SceneRawH264", 16.0, 16.0).expect("project");
    project.fps = FrameRate::new(30, 1).expect("rate");
    project.assets.insert(asset.clone(), "clip.h264".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let scene_project = root.join("scene-h264.json");
    project.save(&scene_project).expect("save scene project");

    for (frame_index, dominant, label) in [(0u64, 0usize, "red"), (2u64, 2usize, "blue")] {
        let output = root.join(format!("scene-{label}.png"));
        let rendered = run_project_render(&session, &scene_project, frame_index, &output);
        assert_no_video_warnings(&rendered);
        assert_center_dominant(&output, dominant, label);
    }
}
