//! M35 CLI integration coverage: FLV encode/probe/frames/audio/convert/
//! capabilities/typed errors and .flv scene assets.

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
            let phase = index as f32 * 0.07;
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

fn assert_flv_file(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).expect("read flv");
    assert!(bytes.len() >= 13, "flv header must be at least 13 bytes");
    assert_eq!(&bytes[0..3], b"FLV");
    assert_eq!(bytes[3], 1);
    assert_eq!(bytes[4] & 0xFA, 0);
    assert_eq!(u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]), 9);
    assert_eq!(u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]), 0);
    assert!(bytes.len() > 13);
    bytes
}

fn solid_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    vec![
        solid_frame(width, height, [255, 0, 0, 255]),
        solid_frame(width, height, [0, 255, 0, 255]),
        solid_frame(width, height, [0, 0, 255, 255]),
        solid_frame(width, height, [255, 255, 0, 255]),
    ]
}

#[test]
fn m35_flv_h264_aac_cli_encode_probe_frames_convert_and_capabilities() {
    let session = TestSession::new("m35-flv-h264");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = solid_frames(16, 16);
    write_frames(&frames_dir, &frames);
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4096);
    let output_flv = root.join("out.flv");

    let encoded = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&output_flv),
            "--fps", "30", "--quality", "85",
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "96",
        ],
    );
    assert_eq!(encoded["codec"], "h264");
    assert_eq!(encoded["container"], "flv");
    assert_eq!(encoded["frames"], 4);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "30/1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "aac");
    assert_eq!(encoded["audio_profile"], "aac_lc");
    assert_eq!(encoded["audio_bitrate_kbps"], 96);
    let bytes = assert_flv_file(&output_flv);
    assert_eq!(encoded["bytes"], bytes.len());

    let repeated = root.join("out-again.flv");
    ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&repeated),
            "--fps", "30", "--quality", "85",
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "96",
        ],
    );
    assert_eq!(
        bytes,
        std::fs::read(&repeated).expect("read repeated flv"),
        "CLI FLV H.264/AAC encoding must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&output_flv)]);
    assert_eq!(probed["format"], "flv");
    let info = &probed["info"];
    assert_eq!(info["container"], "flv");
    assert_eq!(info["video_codec"], "h264");
    assert_eq!(info["audio_codec"], "aac");
    assert_eq!(info["audio_profile"], "aac_lc");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([30, 1]));
    assert_eq!(info["frame_count"], 4);
    assert_eq!(info["duration_ms"], 133);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert!(info["audio_sample_frames"].as_u64().is_some_and(|value| value > 0));
    assert!(info["audio_duration_ms"].as_u64().is_some_and(|value| value > 0));

    let decoded_dir = root.join("decoded");
    let audio_wav = root.join("extracted.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&output_flv), &path_str(&decoded_dir),
            "--audio", &path_str(&audio_wav),
        ],
    );
    assert_eq!(decoded["format"], "flv");
    assert_eq!(decoded["frames"], 4);
    assert_eq!(decoded["width"], 16);
    assert_eq!(decoded["height"], 16);
    assert_eq!(
        std::fs::canonicalize(decoded["audio"].as_str().expect("audio path")).unwrap(),
        std::fs::canonicalize(&audio_wav).unwrap()
    );
    for (index, source) in frames.iter().enumerate() {
        let frame_path = decoded_dir.join(format!("frame-{index:06}.png"));
        let decoded_frame = ninocut_codec::decode_png(&std::fs::read(&frame_path).unwrap())
            .expect("decode png frame");
        let mae = rgb_mae(&decoded_frame, source);
        assert!(mae < 15.0, "decoded H.264 FLV frame {index} MAE {mae} is too high");
    }
    let extracted = ninocut_codec::decode_wav_pcm16(&std::fs::read(&audio_wav).unwrap())
        .expect("decode extracted wav");
    assert_eq!(extracted.sample_rate(), 48_000);
    assert_eq!(extracted.channels(), 2);
    assert!(!extracted.samples().is_empty());

    let decoded_again = root.join("decoded-again");
    ok(
        &session,
        &[
            "codec", "frames", &path_str(&output_flv), &path_str(&decoded_again),
        ],
    );
    for index in 0..frames.len() {
        let name = format!("frame-{index:06}.png");
        assert_eq!(
            std::fs::read(decoded_dir.join(&name)).unwrap(),
            std::fs::read(decoded_again.join(&name)).unwrap(),
            "FLV frame decode must be deterministic"
        );
    }

    let converted_wav = root.join("converted.wav");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&output_flv), &path_str(&converted_wav),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "flv");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert!(converted["frames"].as_u64().is_some_and(|value| value > 0));
    let converted_audio =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&converted_wav).unwrap())
            .expect("decode converted wav");
    assert_eq!(converted_audio.samples().len(), extracted.samples().len());

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&output_flv)]);
    assert_eq!(analyzed["format"], "flv");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);

    // Silent FLV output and audio extraction errors.
    let silent_flv = root.join("silent.flv");
    let silent = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&silent_flv),
            "--fps", "30",
        ],
    );
    assert_eq!(silent["container"], "flv");
    assert_eq!(silent["audio"], false);
    assert_flv_file(&silent_flv);
    let silent_probe = ok(&session, &["codec", "probe", &path_str(&silent_flv)]);
    assert_eq!(silent_probe["format"], "flv");
    assert_eq!(silent_probe["info"]["video_codec"], "h264");
    assert_eq!(silent_probe["info"]["has_audio"], false);
    err(
        &session,
        &[
            "codec", "frames", &path_str(&silent_flv), &path_str(&root.join("silent-frames")),
            "--audio", &path_str(&root.join("missing.wav")),
        ],
        "not_found",
    );
    err(
        &session,
        &[
            "codec", "convert", &path_str(&silent_flv), &path_str(&root.join("silent.wav")),
        ],
        "invalid_argument",
    );

    // Unsupported audio codecs, bitrate ranges, and malformed input are typed.
    let bad_pcm = root.join("bad-pcm.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_pcm),
            "--audio", &path_str(&wav), "--audio-codec", "pcm",
        ],
        "invalid_argument",
    );
    assert!(!bad_pcm.exists());
    let bad_aac_rate = root.join("bad-aac-rate.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_aac_rate),
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "200",
        ],
        "invalid_argument",
    );
    assert!(!bad_aac_rate.exists());
    let bad_heaac_rate = root.join("bad-heaac-rate.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_heaac_rate),
            "--audio", &path_str(&wav), "--audio-codec", "heaac", "--audio-bitrate", "4",
        ],
        "invalid_argument",
    );
    assert!(!bad_heaac_rate.exists());
    let bad_bitrate_no_audio = root.join("bad-noaudio.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_bitrate_no_audio),
            "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    assert!(!bad_bitrate_no_audio.exists());
    let truncated = root.join("truncated.flv");
    std::fs::write(&truncated, &bytes[..bytes.len() - 1]).unwrap();
    err(
        &session,
        &[
            "codec", "frames", &path_str(&truncated), &path_str(&root.join("truncated-frames")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("truncated-frames").join("frame-000000.png").exists());

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let flv = formats
        .iter()
        .find(|entry| entry["name"] == "flv")
        .unwrap_or_else(|| panic!("missing flv capability: {formats:?}"));
    assert_eq!(flv["container_format"], "flv");
    assert_eq!(flv["kind"], "video");
    assert_eq!(flv["extensions"], json!(["flv"]));
    assert_eq!(flv["encode"], true);
    assert_eq!(flv["decode"], true);
    let notes = flv["notes"].as_str().expect("flv notes");
    assert!(notes.contains("FLV"));
    assert!(notes.contains("AVC"));
    assert!(notes.contains("AAC"));
    assert!(notes.contains("onMetaData"));
    assert_eq!(flv["limits"]["max_input_bytes"], 536_870_912u64);
    assert_eq!(flv["limits"]["max_output_bytes"], 268_435_456u64);
    let capability_notes = capabilities["notes"].to_string();
    assert!(capability_notes.contains("FLV (.flv)"));

    let all_commands = global_ok(&session, &["capabilities"]);
    let commands = all_commands.as_array().expect("capabilities array");
    let h264_command = commands
        .iter()
        .find(|entry| entry["command"] == "codec.h264")
        .expect("codec.h264 capability");
    assert!(h264_command.to_string().contains(".flv"));
    let frames_command = commands
        .iter()
        .find(|entry| entry["command"] == "codec.frames")
        .expect("codec.frames capability");
    assert!(frames_command.to_string().contains("FLV"));
}
#[test]
fn m35_flv_h264_heaac_cli_encode_probe_frames_audio_and_errors() {
    let session = TestSession::new("m35-flv-heaac");
    let root = session.root.clone();
    let frames_dir = root.join("heaac-frames");
    let frames = solid_frames(32, 24);
    write_frames(&frames_dir, &frames);
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 2048);
    let output_flv = root.join("heaac.flv");

    let encoded = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&output_flv),
            "--fps", "24", "--quality", "80",
            "--audio", &path_str(&wav), "--audio-codec", "heaac", "--audio-bitrate", "64",
        ],
    );
    assert_eq!(encoded["codec"], "h264");
    assert_eq!(encoded["container"], "flv");
    assert_eq!(encoded["frames"], 4);
    assert_eq!(encoded["width"], 32);
    assert_eq!(encoded["height"], 24);
    assert_eq!(encoded["fps"], "24/1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "heaac");
    assert_eq!(encoded["audio_profile"], "heaac_v1");
    assert_eq!(encoded["audio_bitrate_kbps"], 64);
    let bytes = assert_flv_file(&output_flv);
    assert_eq!(encoded["bytes"], bytes.len());

    let repeated = root.join("heaac-again.flv");
    ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&repeated),
            "--fps", "24", "--quality", "80",
            "--audio", &path_str(&wav), "--audio-codec", "heaac", "--audio-bitrate", "64",
        ],
    );
    assert_eq!(
        bytes,
        std::fs::read(&repeated).expect("read repeated flv"),
        "CLI FLV HE-AAC encoding must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&output_flv)]);
    assert_eq!(probed["format"], "flv");
    let info = &probed["info"];
    assert_eq!(info["container"], "flv");
    assert_eq!(info["video_codec"], "h264");
    assert_eq!(info["audio_codec"], "aac");
    assert_eq!(info["audio_profile"], "heaac_v1");
    assert_eq!(info["width"], 32);
    assert_eq!(info["height"], 24);
    assert_eq!(info["frame_rate"], json!([24, 1]));
    assert_eq!(info["frame_count"], 4);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert!(info["audio_sample_frames"].as_u64().is_some_and(|value| value > 0));
    assert!(info["audio_duration_ms"].as_u64().is_some_and(|value| value > 0));

    let decoded_dir = root.join("heaac-decoded");
    let audio_wav = root.join("heaac-audio.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&output_flv), &path_str(&decoded_dir),
            "--audio", &path_str(&audio_wav),
        ],
    );
    assert_eq!(decoded["format"], "flv");
    assert_eq!(decoded["frames"], 4);
    assert_eq!(decoded["width"], 32);
    assert_eq!(decoded["height"], 24);
    assert_eq!(
        std::fs::canonicalize(decoded["audio"].as_str().expect("audio path")).unwrap(),
        std::fs::canonicalize(&audio_wav).unwrap()
    );
    for (index, source) in frames.iter().enumerate() {
        let frame_path = decoded_dir.join(format!("frame-{index:06}.png"));
        let decoded_frame = ninocut_codec::decode_png(&std::fs::read(&frame_path).unwrap())
            .expect("decode flv png frame");
        let mae = rgb_mae(&decoded_frame, source);
        assert!(mae < 15.0, "decoded H.264 FLV frame {index} MAE {mae} is too high");
    }
    let extracted = ninocut_codec::decode_wav_pcm16(&std::fs::read(&audio_wav).unwrap())
        .expect("decode heaac extracted wav");
    assert_eq!(extracted.sample_rate(), 48_000);
    assert_eq!(extracted.channels(), 2);
    assert!(!extracted.samples().is_empty());

    let bad_pcm = root.join("bad-flv-pcm.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_pcm),
            "--audio", &path_str(&wav), "--audio-codec", "pcm",
        ],
        "invalid_argument",
    );
    assert!(!bad_pcm.exists());
    let bad_rate = root.join("bad-flv-rate.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_rate),
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "200",
        ],
        "invalid_argument",
    );
    assert!(!bad_rate.exists());
    let bad_no_audio = root.join("bad-flv-noaudio.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_no_audio),
            "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    assert!(!bad_no_audio.exists());
    let bad_quality = root.join("bad-flv-quality.flv");
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&bad_quality),
            "--quality", "0",
        ],
        "invalid_argument",
    );
    assert!(!bad_quality.exists());

    let silent_flv = root.join("silent-heaac.flv");
    let silent = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&silent_flv),
            "--fps", "24",
        ],
    );
    assert_eq!(silent["container"], "flv");
    assert_eq!(silent["audio"], false);
    assert_flv_file(&silent_flv);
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
fn m35_flv_asset_import_and_scene_render() {
    let session = TestSession::new("m35-flv-asset");
    let root = session.root.clone();
    let frames_dir = root.join("asset-frames");
    let frames = solid_frames(16, 16);
    write_frames(&frames_dir, &frames);
    let wav = root.join("asset-tone.wav");
    write_tone_wav(&wav, 48_000, 2, 1024);
    let clip = root.join("clip.flv");
    ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&clip),
            "--fps", "30", "--quality", "85",
            "--audio", &path_str(&wav), "--audio-codec", "aac",
        ],
    );

    ok(&session, &["project", "create", "M35FlvAsset"]);
    let imported = ok(
        &session,
        &[
            "asset", "import", &path_str(&clip), "--id", "clip", "--filename", "clip.flv",
        ],
    );
    assert_eq!(imported["kind"], "video_flv");
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().expect("diagnostics");
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "unsupported_asset_extension"
            || entry["code"] == "invalid_asset_content"),
        "unexpected asset diagnostics: {diagnostics:?}"
    );

    let asset = AssetId::new("clip").expect("asset id");
    let mut project = Project::new("SceneFlv", 16.0, 16.0).expect("project");
    project.fps = FrameRate::new(30, 1).expect("rate");
    project.assets.insert(asset.clone(), "clip.flv".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let scene_project = root.join("scene-flv.json");
    project.save(&scene_project).expect("save scene project");

    for (frame_index, dominant, label) in [(0u64, 0usize, "red"), (2u64, 2usize, "blue")] {
        let output = root.join(format!("scene-{label}.png"));
        let rendered = run_project_render(&session, &scene_project, frame_index, &output);
        assert_no_video_warnings(&rendered);
        assert_center_dominant(&output, dominant, label);
    }
}