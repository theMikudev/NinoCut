//! M35 phase 5 CLI integration coverage: Matroska encode/probe/frames/audio/
//! convert/render/capabilities/assets, all video/audio codecs, and typed errors.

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

fn solid_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    vec![
        solid_frame(width, height, [255, 0, 0, 255]),
        solid_frame(width, height, [0, 255, 0, 255]),
        solid_frame(width, height, [0, 0, 255, 255]),
        solid_frame(width, height, [255, 255, 0, 255]),
    ]
}

fn write_frames(directory: &Path, frames: &[ninocut_codec::Frame]) {
    ninocut_codec::write_png_sequence(frames, directory).expect("write png sequence");
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| ((index as f32 * 0.07).sin() * 9_000.0) as i16)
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
fn m35_matroska_cli_encode_probe_frames_convert_and_capabilities() {
    let session = TestSession::new("m35-matroska-h264");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = solid_frames(16, 16);
    write_frames(&frames_dir, &frames);
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_096);
    let output_mkv = root.join("out.mkv");

    let encoded = ok(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&output_mkv),
            "--fps", "30", "--quality", "85",
            "--video-codec", "h264",
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "96",
        ],
    );
    assert_eq!(encoded["codec"], "h264");
    assert_eq!(encoded["video_codec"], "h264");
    assert_eq!(encoded["container"], "matroska");
    assert_eq!(encoded["frames"], 4);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "30/1");
    assert_eq!(encoded["quality"], 85);
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "aac");
    assert_eq!(encoded["audio_profile"], "aac_lc");
    assert_eq!(encoded["audio_bitrate_kbps"], 96);
    let bytes = std::fs::read(&output_mkv).expect("read mkv");
    assert_eq!(encoded["bytes"], bytes.len());
    assert!(bytes.windows(8).any(|window| window == b"matroska"));

    let repeated = root.join("out-again.mkv");
    ok(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&repeated),
            "--fps", "30", "--quality", "85",
            "--video-codec", "h264",
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "96",
        ],
    );
    assert_eq!(
        bytes,
        std::fs::read(&repeated).expect("read repeated mkv"),
        "CLI Matroska H.264/AAC encoding must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&output_mkv)]);
    assert_eq!(probed["format"], "matroska");
    let info = &probed["info"];
    assert_eq!(info["container"], "matroska");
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
            "codec", "frames", &path_str(&output_mkv), &path_str(&decoded_dir),
            "--audio", &path_str(&audio_wav),
        ],
    );
    assert_eq!(decoded["format"], "matroska");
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
        assert!(mae < 20.0, "decoded H.264 MKV frame {index} MAE {mae} is too high");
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
            "codec", "frames", &path_str(&output_mkv), &path_str(&decoded_again),
        ],
    );
    for index in 0..frames.len() {
        let name = format!("frame-{index:06}.png");
        assert_eq!(
            std::fs::read(decoded_dir.join(&name)).unwrap(),
            std::fs::read(decoded_again.join(&name)).unwrap(),
            "Matroska frame decode must be deterministic"
        );
    }

    let converted_wav = root.join("converted.wav");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&output_mkv), &path_str(&converted_wav),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "matroska");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert!(converted["frames"].as_u64().is_some_and(|value| value > 0));
    let converted_audio =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&converted_wav).unwrap())
            .expect("decode converted wav");
    assert_eq!(converted_audio.samples().len(), extracted.samples().len());

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&output_mkv)]);
    assert_eq!(analyzed["format"], "matroska");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);

    // Silent VP9 Matroska and audio extraction errors.
    let silent_mkv = root.join("silent.mkv");
    let silent = ok(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&silent_mkv),
            "--fps", "30", "--video-codec", "vp9",
        ],
    );
    assert_eq!(silent["container"], "matroska");
    assert_eq!(silent["codec"], "vp9");
    assert_eq!(silent["audio"], false);
    assert_eq!(silent["audio_codec"], Value::Null);
    let silent_probe = ok(&session, &["codec", "probe", &path_str(&silent_mkv)]);
    assert_eq!(silent_probe["format"], "matroska");
    assert_eq!(silent_probe["info"]["video_codec"], "vp9");
    assert_eq!(silent_probe["info"]["has_audio"], false);
    err(
        &session,
        &[
            "codec", "frames", &path_str(&silent_mkv), &path_str(&root.join("silent-frames")),
            "--audio", &path_str(&root.join("missing.wav")),
        ],
        "not_found",
    );
    err(
        &session,
        &[
            "codec", "convert", &path_str(&silent_mkv), &path_str(&root.join("silent.wav")),
        ],
        "invalid_argument",
    );

    // Capabilities entry, flags, render outputs, and notes.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let matroska = formats
        .iter()
        .find(|entry| entry["name"] == "matroska" || entry["container_format"] == "matroska")
        .unwrap_or_else(|| panic!("missing matroska capability: {formats:?}"));
    assert_eq!(matroska["container_format"], "matroska");
    assert_eq!(matroska["kind"], "video");
    assert_eq!(matroska["extensions"], json!(["mkv"]));
    assert_eq!(matroska["encode"], true);
    assert_eq!(matroska["decode"], true);
    let notes = matroska["notes"].as_str().expect("matroska notes");
    assert!(notes.contains("Matroska"));
    assert!(notes.contains("V_MPEG4/ISO/AVC"));
    assert!(notes.contains("V_MPEGH/ISO/HEVC"));
    assert!(notes.contains("A_AAC"));
    assert!(notes.contains("A_FLAC"));
    assert_eq!(matroska["limits"]["max_input_bytes"], 536_870_912u64);
    assert_eq!(matroska["limits"]["max_output_bytes"], 536_870_912u64);
    let render_outputs = capabilities["render_outputs"].as_array().unwrap();
    assert!(render_outputs.contains(&json!("mkv")));
    let capability_notes = capabilities["notes"].to_string();
    assert!(capability_notes.contains("Matroska (.mkv)"));

    let all_commands = global_ok(&session, &["capabilities"]);
    let commands = all_commands.as_array().expect("capabilities array");
    let mkv_command = commands
        .iter()
        .find(|entry| entry["command"] == "codec.mkv")
        .expect("codec.mkv capability");
    assert_eq!(mkv_command["requires_session"], true);
    let mkv_video_flag = mkv_command["flags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flag| flag["long"] == "video-codec")
        .expect("codec.mkv --video-codec");
    assert_eq!(mkv_video_flag["possible_values"], json!(["h264", "hevc", "av1", "vp9"]));
    let mkv_audio_flag = mkv_command["flags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flag| flag["long"] == "audio-codec")
        .expect("codec.mkv --audio-codec");
    assert_eq!(mkv_audio_flag["possible_values"], json!(["aac", "heaac", "opus", "flac"]));
    let render_command = commands
        .iter()
        .find(|entry| entry["command"] == "render.start")
        .expect("render.start capability");
    let render_video = render_command["flags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flag| flag["long"] == "video-codec")
        .unwrap();
    let render_video_values = render_video["possible_values"].as_array().unwrap();
    for value in ["h264", "hevc", "av1", "vp9"] {
        assert!(render_video_values.contains(&json!(value)), "render video codec {value}");
    }
    let render_audio = render_command["flags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flag| flag["long"] == "audio-codec")
        .unwrap();
    let render_audio_values = render_audio["possible_values"].as_array().unwrap();
    for value in ["aac", "heaac", "opus", "flac"] {
        assert!(render_audio_values.contains(&json!(value)), "render audio codec {value}");
    }
    for command_name in ["codec.h264", "codec.hevc", "codec.av1"] {
        let command = commands
            .iter()
            .find(|entry| entry["command"] == command_name)
            .unwrap_or_else(|| panic!("missing {command_name}"));
        let flag = command["flags"]
            .as_array()
            .unwrap()
            .iter()
            .find(|flag| flag["long"] == "audio-codec")
            .unwrap();
        for value in ["opus", "flac"] {
            assert!(
                flag["possible_values"].as_array().unwrap().contains(&json!(value)),
                "{command_name} audio codec {value}"
            );
        }
    }
}

#[test]
fn m35_matroska_cli_errors_and_codec_commands() {
    let session = TestSession::new("m35-matroska-errors");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = solid_frames(16, 16);
    write_frames(&frames_dir, &frames);
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 2_048);

    // Invalid output extension, video codec, bitrate ranges, opus/flac bitrate, and audio flags without audio.
    let bad_ext = root.join("bad.mp4");
    err(
        &session,
        &["codec", "mkv", &path_str(&frames_dir), &path_str(&bad_ext)],
        "invalid_argument",
    );
    assert!(!bad_ext.exists());
    let bad_bitrate = root.join("bad-aac-rate.mkv");
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&bad_bitrate),
            "--audio", &path_str(&wav), "--audio-codec", "aac", "--audio-bitrate", "200",
        ],
        "invalid_argument",
    );
    assert!(!bad_bitrate.exists());
    let bad_heaac = root.join("bad-heaac-rate.mkv");
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&bad_heaac),
            "--audio", &path_str(&wav), "--audio-codec", "heaac", "--audio-bitrate", "4",
        ],
        "invalid_argument",
    );
    let opus_bitrate = root.join("bad-opus-rate.mkv");
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&opus_bitrate),
            "--audio", &path_str(&wav), "--audio-codec", "opus", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    let flac_bitrate = root.join("bad-flac-rate.mkv");
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&flac_bitrate),
            "--audio", &path_str(&wav), "--audio-codec", "flac", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    let no_audio_flags = root.join("bad-noaudio.mkv");
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&no_audio_flags),
            "--audio-codec", "aac",
        ],
        "invalid_argument",
    );
    assert!(!no_audio_flags.exists());
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&root.join("pcm.mkv")),
            "--audio", &path_str(&wav), "--audio-codec", "pcm",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&root.join("vp8.mkv")),
            "--video-codec", "vp8",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&root.join("bad-quality.mkv")),
            "--quality", "0",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&root.join("bad-fps.mkv")),
            "--fps", "0",
        ],
        "invalid_argument",
    );

    // Truncated and corrupted Matroska input fail typed with no output frames.
    let valid = root.join("valid.mkv");
    let encoded = ok(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&valid),
            "--fps", "30", "--video-codec", "h264",
        ],
    );
    assert_eq!(encoded["frames"], 4);
    let valid_bytes = std::fs::read(&valid).unwrap();
    let truncated = root.join("truncated.mkv");
    std::fs::write(&truncated, &valid_bytes[..valid_bytes.len() / 2]).unwrap();
    err(
        &session,
        &[
            "codec", "frames", &path_str(&truncated), &path_str(&root.join("truncated-frames")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("truncated-frames").join("frame-000000.png").exists());
    let mut corrupted = valid_bytes.clone();
    let doc = corrupted
        .windows(8)
        .position(|window| window == b"matroska")
        .unwrap();
    corrupted[doc] = b'Z';
    let bad_doc = root.join("bad-doc.mkv");
    std::fs::write(&bad_doc, &corrupted).unwrap();
    let probed = session_output(&session, &["codec", "probe", &path_str(&bad_doc)]);
    let probed_value = common::json(&probed);
    assert_eq!(probed_value["ok"], true);
    assert!(probed_value["data"]["info"].is_null());

    // codec h264/hevc/av1 .mkv output with audio codec support.
    let h264_mkv = root.join("h264.mkv");
    let h264 = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&h264_mkv),
            "--fps", "30", "--audio", &path_str(&wav), "--audio-codec", "flac",
        ],
    );
    assert_eq!(h264["container"], "matroska");
    assert_eq!(h264["codec"], "h264");
    assert_eq!(h264["audio"], true);
    assert_eq!(h264["audio_codec"], "flac");
    let h264_probe = ok(&session, &["codec", "probe", &path_str(&h264_mkv)]);
    assert_eq!(h264_probe["format"], "matroska");
    assert_eq!(h264_probe["info"]["video_codec"], "h264");
    assert_eq!(h264_probe["info"]["audio_codec"], "flac");
    assert_eq!(h264_probe["info"]["audio_bits_per_sample"], 16);

    let hevc_mkv = root.join("hevc.mkv");
    let hevc = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&hevc_mkv),
            "--fps", "30", "--audio", &path_str(&wav), "--audio-codec", "heaac",
            "--audio-bitrate", "48",
        ],
    );
    assert_eq!(hevc["container"], "matroska");
    assert_eq!(hevc["audio_profile"], "heaac_v1");
    let hevc_probe = ok(&session, &["codec", "probe", &path_str(&hevc_mkv)]);
    assert_eq!(hevc_probe["format"], "matroska");
    assert_eq!(hevc_probe["info"]["video_codec"], "hevc");
    assert_eq!(hevc_probe["info"]["audio_codec"], "heaac");

    let av1_mkv = root.join("av1.mkv");
    let av1 = ok(
        &session,
        &[
            "codec", "av1", &path_str(&frames_dir), &path_str(&av1_mkv),
            "--fps", "30", "--audio", &path_str(&wav), "--audio-codec", "opus",
        ],
    );
    assert_eq!(av1["container"], "matroska");
    assert_eq!(av1["audio_codec"], "opus");
    let av1_probe = ok(&session, &["codec", "probe", &path_str(&av1_mkv)]);
    assert_eq!(av1_probe["format"], "matroska");
    assert_eq!(av1_probe["info"]["video_codec"], "av1");
    assert_eq!(av1_probe["info"]["audio_codec"], "opus");

    // codec av1/hevc audio codec combos rejected for mp4/ts as before.
    err(
        &session,
        &[
            "codec", "av1", &path_str(&frames_dir), &path_str(&root.join("bad-audio.mp4")),
            "--audio", &path_str(&wav), "--audio-codec", "opus",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad-audio.ts")),
            "--audio", &path_str(&wav), "--audio-codec", "flac",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&root.join("bad-audio.mp4")),
            "--audio", &path_str(&wav), "--audio-codec", "flac",
        ],
        "invalid_argument",
    );
}

#[test]
fn m35_matroska_cli_all_video_and_audio_codecs() {
    let session = TestSession::new("m35-matroska-matrix");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let all_frames = solid_frames(16, 16);
    let frames = &all_frames[..2];
    write_frames(&frames_dir, frames);
    let wav48 = root.join("tone48.wav");
    write_tone_wav(&wav48, 48_000, 2, 2_048);

    for video_codec in ["h264", "hevc", "av1", "vp9"] {
        let output = root.join(format!("silent-{video_codec}.mkv"));
        let encoded = ok(
            &session,
            &[
                "codec", "mkv", &path_str(&frames_dir), &path_str(&output),
                "--fps", "24", "--video-codec", video_codec,
            ],
        );
        assert_eq!(encoded["codec"], video_codec);
        assert_eq!(encoded["container"], "matroska");
        assert_eq!(encoded["frames"], 2);
        assert_eq!(encoded["audio"], false);
        let probe = ok(&session, &["codec", "probe", &path_str(&output)]);
        assert_eq!(probe["format"], "matroska");
        assert_eq!(probe["info"]["video_codec"], video_codec);
        assert_eq!(probe["info"]["frame_count"], 2);
        assert_eq!(probe["info"]["frame_rate"], json!([24, 1]));
        assert_eq!(probe["info"]["has_audio"], false);
        let decoded_dir = root.join(format!("decoded-{video_codec}"));
        let decoded = ok(
            &session,
            &["codec", "frames", &path_str(&output), &path_str(&decoded_dir)],
        );
        assert_eq!(decoded["format"], "matroska");
        assert_eq!(decoded["frames"], 2);
        assert!(decoded_dir.join("frame-000001.png").is_file());
    }

    for (audio_codec, expected_profile) in [
        ("aac", Some("aac_lc")),
        ("heaac", Some("heaac_v1")),
        ("opus", None),
        ("flac", None),
    ] {
        let output = root.join(format!("audio-{audio_codec}.mkv"));
        let frames_str = path_str(&frames_dir);
        let output_str = path_str(&output);
        let wav_str = path_str(&wav48);
        let mut args = vec![
            "codec",
            "mkv",
            &frames_str,
            &output_str,
            "--fps",
            "30",
            "--video-codec",
            "vp9",
            "--audio",
            &wav_str,
            "--audio-codec",
            audio_codec,
        ];
        let audio_bitrate = match audio_codec {
            "aac" => Some("64"),
            "heaac" => Some("48"),
            _ => None,
        };
        if let Some(bitrate) = audio_bitrate {
            args.push("--audio-bitrate");
            args.push(bitrate);
        }
        if audio_codec == "opus" {
            args.push("--audio-quality");
            args.push("70");
        }
        let encoded = ok(&session, &args);
        assert_eq!(encoded["codec"], "vp9");
        assert_eq!(encoded["container"], "matroska");
        assert_eq!(encoded["audio"], true);
        assert_eq!(encoded["audio_codec"], audio_codec);
        if let Some(profile) = expected_profile {
            assert_eq!(encoded["audio_profile"], profile);
        } else {
            assert!(encoded.get("audio_profile").is_none());
        }
        assert_eq!(encoded["width"], 16);
        assert_eq!(encoded["height"], 16);
        let probe = ok(&session, &["codec", "probe", &path_str(&output)]);
        assert_eq!(probe["format"], "matroska");
        assert_eq!(probe["info"]["video_codec"], "vp9");
        assert_eq!(probe["info"]["audio_codec"], audio_codec);
        if let Some(profile) = expected_profile {
            assert_eq!(probe["info"]["audio_profile"], profile);
        }
        assert_eq!(probe["info"]["audio_sample_rate"], 48_000);
        assert_eq!(probe["info"]["audio_channels"], 2);
        assert_eq!(probe["info"]["has_audio"], true);
        if audio_codec == "flac" {
            assert_eq!(probe["info"]["audio_bits_per_sample"], 16);
        }
        let decoded_dir = root.join(format!("decoded-audio-{audio_codec}"));
        let decoded_wav = root.join(format!("decoded-audio-{audio_codec}.wav"));
        let decoded = ok(
            &session,
            &[
                "codec", "frames", &path_str(&output), &path_str(&decoded_dir),
                "--audio", &path_str(&decoded_wav),
            ],
        );
        assert_eq!(decoded["frames"], 2);
        let extracted = ninocut_codec::decode_wav_pcm16(
            &std::fs::read(&decoded_wav).expect("read extracted wav"),
        )
        .expect("decode extracted wav");
        assert_eq!(extracted.sample_rate(), 48_000);
        assert_eq!(extracted.channels(), 2);
        assert!(!extracted.samples().is_empty());
        if audio_codec == "flac" {
            let original =
                ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav48).unwrap()).unwrap();
            assert_eq!(extracted.samples(), original.samples());
        }
    }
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
fn m35_matroska_asset_import_and_scene_render() {
    let session = TestSession::new("m35-matroska-asset");
    let root = session.root.clone();
    let frames_dir = root.join("asset-frames");
    let frames = solid_frames(16, 16);
    write_frames(&frames_dir, &frames);
    let wav = root.join("asset-tone.wav");
    write_tone_wav(&wav, 48_000, 2, 1024);
    let clip = root.join("clip.mkv");
    ok(
        &session,
        &[
            "codec", "mkv", &path_str(&frames_dir), &path_str(&clip),
            "--fps", "30", "--quality", "85", "--video-codec", "h264",
            "--audio", &path_str(&wav), "--audio-codec", "aac",
        ],
    );

    ok(&session, &["project", "create", "M35MatroskaAsset"]);
    let imported = ok(
        &session,
        &[
            "asset", "import", &path_str(&clip), "--id", "clip", "--filename", "clip.mkv",
        ],
    );
    assert_eq!(imported["kind"], "video_mkv");
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().expect("diagnostics");
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "unsupported_asset_extension"
            || entry["code"] == "invalid_asset_content"),
        "unexpected asset diagnostics: {diagnostics:?}"
    );

    let asset = AssetId::new("clip").expect("asset id");
    let mut project = Project::new("SceneMatroska", 16.0, 16.0).expect("project");
    project.fps = FrameRate::new(30, 1).expect("rate");
    project.assets.insert(asset.clone(), "clip.mkv".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let scene_project = root.join("scene-mkv.json");
    project.save(&scene_project).expect("save scene project");

    for (frame_index, dominant, label) in [(0u64, 0usize, "red"), (2u64, 2usize, "blue")] {
        let output = root.join(format!("scene-{label}.png"));
        let rendered = run_project_render(&session, &scene_project, frame_index, &output);
        assert_no_video_warnings(&rendered);
        assert_center_dominant(&output, dominant, label);
    }
}

#[test]
fn m35_matroska_render_all_codecs_split_dry_run_and_errors() {
    let session = TestSession::new("m35-matroska-render");
    let root = session.root.clone();
    ok(&session, &["project", "create", "MatroskaRender"]);
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "10"],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill",
            "#ff0000",
        ],
    );
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 8_192);

    // Silent H.264 MKV default and deterministic split render.
    let normal = root.join("normal.mkv");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&normal), "--frames", "0:4",
            "--fps", "10", "--video-quality", "60", "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mkv");
    assert_eq!(rendered["video_codec"], "h264");
    assert_eq!(rendered["frames"], 4);
    assert_eq!(rendered["audio_codec"], Value::Null);
    let probed = ok(&session, &["codec", "probe", &path_str(&normal)]);
    assert_eq!(probed["format"], "matroska");
    assert_eq!(probed["info"]["video_codec"], "h264");
    assert_eq!(probed["info"]["frame_count"], 4);
    assert_eq!(probed["info"]["has_audio"], false);
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&normal), &path_str(&root.join("normal-frames")),
        ],
    );
    assert_eq!(decoded["frames"], 4);
    let split = root.join("split.mkv");
    let split_rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&split), "--frames", "0:4",
            "--fps", "10", "--video-quality", "60", "--backend", "cpu", "--split", "2",
        ],
    );
    assert_eq!(split_rendered["format"], "mkv");
    assert_eq!(split_rendered["split_jobs"], 2);
    assert_eq!(
        std::fs::read(&normal).unwrap(),
        std::fs::read(&split).unwrap(),
        "split MKV render must match single-process output"
    );

    // Every supported render video codec with a short range.
    for video_codec in ["h264", "hevc", "av1", "vp9"] {
        let output = root.join(format!("video-{video_codec}.mkv"));
        let rendered = ok(
            &session,
            &[
                "render", "start", "--output", &path_str(&output), "--frames", "0:2",
                "--fps", "10", "--video-quality", "55", "--video-codec", video_codec,
                "--backend", "cpu",
            ],
        );
        assert_eq!(rendered["format"], "mkv");
        assert_eq!(rendered["video_codec"], video_codec);
        let probed = ok(&session, &["codec", "probe", &path_str(&output)]);
        assert_eq!(probed["format"], "matroska");
        assert_eq!(probed["info"]["video_codec"], video_codec);
        assert_eq!(probed["info"]["frame_count"], 2);
    }

    // Every supported render audio codec in MKV.
    for (audio_codec, expected_profile) in [
        ("aac", Some("aac_lc")),
        ("heaac", Some("heaac_v1")),
        ("opus", None),
        ("flac", None),
    ] {
        let output = root.join(format!("audio-{audio_codec}.mkv"));
        let output_str = path_str(&output);
        let tone_str = path_str(&tone);
        let args = vec![
            "render",
            "start",
            "--output",
            &output_str,
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--video-quality",
            "55",
            "--video-codec",
            "vp9",
            "--audio",
            &tone_str,
            "--audio-codec",
            audio_codec,
            "--backend",
            "cpu",
        ];
        let rendered = ok(&session, &args);
        assert_eq!(rendered["format"], "mkv");
        assert_eq!(rendered["video_codec"], "vp9");
        assert_eq!(rendered["audio_codec"], audio_codec);
        let probed = ok(&session, &["codec", "probe", &path_str(&output)]);
        assert_eq!(probed["format"], "matroska");
        assert_eq!(probed["info"]["video_codec"], "vp9");
        assert_eq!(probed["info"]["audio_codec"], audio_codec);
        if let Some(profile) = expected_profile {
            assert_eq!(probed["info"]["audio_profile"], profile);
        }
        let extracted = root.join(format!("audio-{audio_codec}.wav"));
        let frames_dir = root.join(format!("audio-{audio_codec}-frames"));
        ok(
            &session,
            &[
                "codec", "frames", &path_str(&output), &path_str(&frames_dir),
                "--audio", &path_str(&extracted),
            ],
        );
        assert!(extracted.is_file());
    }

    // Opus render with bitrate maps to quality in the encoding summary.
    let opus_map = root.join("opus-map.mkv");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&opus_map), "--frames", "0:2",
            "--fps", "10", "--video-codec", "vp9", "--audio", &path_str(&tone),
            "--audio-codec", "opus", "--audio-bitrate", "64", "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["audio_codec"], "opus");
    assert!(rendered["encoding"]["audio_quality"].is_number());
    assert!(rendered["encoding"]["audio_bitrate_effective_kbps"].is_number());

    // Dry-run reports MKV plan and validates combinations without writing output.
    let dry_output = root.join("dry.mkv");
    let dry = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&dry_output), "--frames", "0:2",
            "--fps", "10", "--video-codec", "hevc", "--audio-codec", "opus",
            "--audio", &path_str(&tone), "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["format"], "mkv");
    assert_eq!(dry["video_codec"], "hevc");
    assert_eq!(dry["audio_codec"], "opus");
    assert!(dry["encoding"]["audio_quality"].is_number());
    assert!(!dry_output.exists());

    let bad_vp8 = root.join("bad-vp8.mkv");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&bad_vp8), "--frames", "0:2",
            "--fps", "10", "--video-codec", "vp8", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    assert!(!bad_vp8.exists());
    let bad_flac = root.join("bad-flac.mkv");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&bad_flac), "--frames", "0:2",
            "--fps", "10", "--video-codec", "vp9", "--audio", &path_str(&tone),
            "--audio-codec", "flac", "--audio-bitrate", "64", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    assert!(!bad_flac.exists());
}
