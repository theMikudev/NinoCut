//! M35 CLI integration coverage: AV1 WebM encode/probe/frames/audio,
//! codec av1 .webm output, render .webm --video-codec av1, and capabilities.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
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

fn global_output(session: &TestSession, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--json")
        .output()
        .expect("run global ninocut")
}

fn global_ok(session: &TestSession, args: &[&str]) -> Value {
    let output = global_output(session, args);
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

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn three_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    let mut frames = Vec::new();
    for phase in 0..3u32 {
        let mut pixels = vec![0u8; (width * height) as usize * 4];
        for y in 0..height {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                pixels[index] = ((x * 255 / width.max(1)) as u8).wrapping_add((phase * 40) as u8);
                pixels[index + 1] =
                    ((y * 255 / height.max(1)) as u8).wrapping_add((phase * 20) as u8);
                pixels[index + 2] = if (x + y + phase) % 2 == 0 { 190 } else { 60 };
                pixels[index + 3] = 255;
            }
        }
        frames.push(ninocut_codec::Frame::new(width, height, pixels).expect("frame"));
    }
    frames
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

fn create_project(session: &TestSession) -> PathBuf {
    let created = ok(session, &["project", "create", "M35AV1WebM"]);
    let project = PathBuf::from(created["project"].as_str().unwrap());
    ok(
        session,
        &[
            "project",
            "update",
            "--width",
            "8",
            "--height",
            "8",
            "--fps",
            "10",
        ],
    );
    ok(
        session,
        &[
            "node",
            "create",
            "--kind",
            "rect",
            "--id",
            "box",
            "--size",
            "4,4",
            "--fill",
            "#ffffff",
        ],
    );
    project
}

#[test]
fn m35_av1_webm_codec_encode_probe_frames_and_audio() {
    let session = TestSession::new("m35-av1-webm-codec");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = three_frames(17, 9);
    ninocut_codec::write_png_sequence(&frames, &frames_dir).expect("write png sequence");
    let wav = root.join("audio.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);

    let silent = root.join("silent.webm");
    let encoded = ok(
        &session,
        &[
            "codec",
            "webm",
            path_str(&frames_dir).as_str(),
            path_str(&silent).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--video-codec",
            "av1",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["frames"], 3);
    assert_eq!(encoded["audio"], false);
    assert_eq!(encoded["fps"], "24/1");
    let bytes = std::fs::read(&silent).unwrap();
    assert!(bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
    assert!(find_subslice(&bytes, b"webm").is_some());
    assert!(find_subslice(&bytes, b"V_AV1").is_some());
    assert!(find_subslice(&bytes, b"V_VP9").is_none());
    assert!(find_subslice(&bytes, &[0x63, 0xA2, 0x84, 0x81]).is_some());

    // Deterministic byte output for identical inputs.
    let silent_again = root.join("silent-again.webm");
    ok(
        &session,
        &[
            "codec",
            "webm",
            path_str(&frames_dir).as_str(),
            path_str(&silent_again).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--video-codec",
            "av1",
        ],
    );
    assert_eq!(bytes, std::fs::read(&silent_again).unwrap());

    let probed = ok(&session, &["codec", "probe", path_str(&silent).as_str()]);
    assert_eq!(probed["format"], "webm");
    assert_eq!(probed["info"]["container"], "webm");
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["width"], 17);
    assert_eq!(probed["info"]["height"], 9);
    assert_eq!(probed["info"]["frame_count"], 3);
    assert_eq!(probed["info"]["frame_rate"], json!([24, 1]));
    assert_eq!(probed["info"]["duration_ms"], 125);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert!(probed["info"]["audio_codec"].is_null());

    let decode_dir = root.join("decoded");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&decode_dir).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert!(decode_dir.join("frame-000000.png").is_file());
    assert!(decode_dir.join("frame-000002.png").is_file());
    err(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&root.join("decoded-audio-err")).as_str(),
            "--audio",
            path_str(&root.join("none.wav")).as_str(),
        ],
        "not_found",
    );

    // AV1 + Opus WebM with audio extraction.
    let with_audio = root.join("av1-opus.webm");
    let encoded = ok(
        &session,
        &[
            "codec",
            "webm",
            path_str(&frames_dir).as_str(),
            path_str(&with_audio).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-quality",
            "70",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "opus");
    let audio_bytes = std::fs::read(&with_audio).unwrap();
    assert!(find_subslice(&audio_bytes, b"V_AV1").is_some());
    assert!(find_subslice(&audio_bytes, b"A_OPUS").is_some());
    let probed = ok(&session, &["codec", "probe", path_str(&with_audio).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_codec"], "opus");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);

    let audio_dir = root.join("decoded-audio");
    let extracted = root.join("extracted.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&with_audio).as_str(),
            path_str(&audio_dir).as_str(),
            "--audio",
            path_str(&extracted).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert_eq!(decoded["audio"], common::display_canonical(&extracted));
    let wav_bytes = std::fs::read(&extracted).unwrap();
    assert!(wav_bytes.starts_with(b"RIFF"));
    let decoded_wav = ninocut_codec::decode_wav_pcm16(&wav_bytes).unwrap();
    assert_eq!(decoded_wav.sample_rate(), 48_000);
    assert_eq!(decoded_wav.channels(), 2);
    assert_eq!(decoded_wav.samples().len(), 4_800 * 2);

    // codec av1 PNG sequence -> silent AV1 WebM (.webm) and existing IVF.
    let av1_webm = root.join("av1-direct.webm");
    let encoded = ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&av1_webm).as_str(),
            "--fps",
            "24",
            "--quality",
            "60",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["frames"], 3);
    let direct = std::fs::read(&av1_webm).unwrap();
    assert!(find_subslice(&direct, b"V_AV1").is_some());
    let probed = ok(&session, &["codec", "probe", path_str(&av1_webm).as_str()]);
    assert_eq!(probed["format"], "webm");
    assert_eq!(probed["info"]["video_codec"], "av1");
    let av1_ivf = root.join("av1-direct.ivf");
    ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&av1_ivf).as_str(),
            "--fps",
            "24",
            "--quality",
            "60",
        ],
    );
    let probed = ok(&session, &["codec", "probe", path_str(&av1_ivf).as_str()]);
    assert_eq!(probed["format"], "ivf-av1");
    // .mp4 is now a valid AV1-in-MP4 target (covered by m35_av1_mp4.rs).
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad.avi")).as_str(),
        ],
        "invalid_argument",
    );
    // Existing VP9 default behavior remains unchanged.
    let vp9 = root.join("vp9.webm");
    let encoded = ok(
        &session,
        &[
            "codec",
            "webm",
            path_str(&frames_dir).as_str(),
            path_str(&vp9).as_str(),
            "--fps",
            "24",
        ],
    );
    assert_eq!(encoded["codec"], "vp9");
    let vp9_bytes = std::fs::read(&vp9).unwrap();
    assert!(find_subslice(&vp9_bytes, b"V_VP9").is_some());
}

#[test]
fn m35_av1_webm_render_probe_dry_run_split_and_capabilities() {
    let session = TestSession::new("m35-av1-webm-render");
    create_project(&session);
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats");
    for name in ["av1-webm", "av1-opus-webm", "vp9-webm", "vp9-opus-webm"] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing format {name}"));
        assert_eq!(entry["container_format"], "webm");
        assert_eq!(entry["encode"], true);
        assert_eq!(entry["decode"], true);
        let notes = entry["notes"].as_str().unwrap();
        if name.starts_with("av1") {
            assert!(notes.contains("V_AV1"), "{name}: {notes}");
            assert!(notes.contains("av1C"), "{name}: {notes}");
        }
    }
    let commands = global_ok(&session, &["capabilities"]);
    let entries = commands.as_array().expect("capabilities array");
    let find_command = |name: &str| {
        entries
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    let flag = |entry: &Value, name: &str| -> Value {
        entry["flags"]
            .as_array()
            .expect("flags")
            .iter()
            .find(|flag| flag["long"] == name || flag["name"] == name)
            .unwrap_or_else(|| panic!("missing flag {name} in {entry}"))
            .clone()
    };
    let webm_command = find_command("codec.webm");
    let webm_codec = flag(webm_command, "video-codec");
    assert_eq!(webm_codec["default"], "vp9");
    assert_eq!(webm_codec["possible_values"], json!(["vp9", "av1"]));
    let render = find_command("render.start");
    let render_codec = flag(render, "video-codec");
    assert_eq!(
        render_codec["possible_values"],
        json!(["auto", "vp8", "av1", "hevc", "h264", "vp9"])
    );
    let help = render_codec["help"].as_str().unwrap();
    assert!(help.contains(".ivf"), "{help}");
    assert!(help.contains("webm"), "{help}");

    // Render silent AV1 WebM and verify via probe + frames.
    let silent = root.join("render-av1.webm");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&silent).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "webm");
    assert_eq!(rendered["video_codec"], "av1");
    assert_eq!(rendered["frames"], 3);
    assert!(rendered["audio_codec"].is_null());
    let silent_bytes = std::fs::read(&silent).unwrap();
    assert!(find_subslice(&silent_bytes, b"V_AV1").is_some());
    assert!(find_subslice(&silent_bytes, b"V_VP9").is_none());
    let probed = ok(&session, &["codec", "probe", path_str(&silent).as_str()]);
    assert_eq!(probed["format"], "webm");
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["width"], 8);
    assert_eq!(probed["info"]["height"], 8);
    assert_eq!(probed["info"]["frame_count"], 3);
    assert_eq!(probed["info"]["frame_rate"], json!([10, 1]));
    assert_eq!(probed["info"]["duration_ms"], 300);
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&root.join("render-decoded")).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);

    // Split worker output matches single-process bytes.
    let split = root.join("render-av1-split.webm");
    let split_rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&split).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(split_rendered["video_codec"], "av1");
    assert_eq!(split_rendered["split_jobs"], 2);
    assert_eq!(silent_bytes, std::fs::read(&split).unwrap());

    // AV1 + Opus render with audio and dry-run plan.
    let with_audio = root.join("render-av1-opus.webm");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&with_audio).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-bitrate",
            "64",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "webm");
    assert_eq!(rendered["video_codec"], "av1");
    assert_eq!(rendered["audio_codec"], "opus");
    assert!(rendered["encoding"]["audio_quality"].is_number());
    let probed = ok(&session, &["codec", "probe", path_str(&with_audio).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_codec"], "opus");
    assert_eq!(probed["info"]["has_audio"], true);

    let plan_path = root.join("plan-av1.webm");
    let plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&plan_path).as_str(),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--dry-run",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "webm");
    assert_eq!(plan["video_codec"], "av1");
    assert_eq!(plan["audio_plan"]["codec"], "opus");
    assert!(!plan_path.exists());

    // Invalid codec/extension combinations remain typed invalid_argument.
    // (.mp4 + av1 is now valid AV1-in-MP4; covered by m35_av1_mp4.rs.)
    for (extension, value) in [("webm", "vp8"), ("mov", "av1"), ("mp4", "vp8")] {
        let output_path = root.join(format!("bad-{extension}-{value}.{extension}"));
        let failure = err(
            &session,
            &[
                "render",
                "start",
                "--output",
                path_str(&output_path).as_str(),
                "--frames",
                "0:2",
                "--fps",
                "10",
                "--video-codec",
                value,
                "--backend",
                "cpu",
            ],
            "invalid_argument",
        );
        assert!(failure["error"]["message"].as_str().is_some());
        assert!(!output_path.exists());
    }
}
