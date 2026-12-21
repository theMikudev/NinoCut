//! M31 CLI integration coverage: HE-AAC v1 in M4A/MP4 through codec
//! heaac/convert/h264, render --audio-codec heaac, probe profile reporting,
//! and capabilities.

mod common;

use std::path::Path;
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

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| {
            let channel = index % usize::from(channels);
            let frame = index / usize::from(channels);
            let time = frame as f32 / sample_rate as f32;
            let frequency = 220.0 + 110.0 * channel as f32;
            ((std::f32::consts::TAU * frequency * time).sin() * 12_000.0) as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn write_frames(directory: &Path, frames: &[ninocut_codec::Frame]) {
    ninocut_codec::write_png_sequence(frames, directory).expect("write png sequence");
}

fn two_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    let first = ninocut_codec::Frame::new(
        width,
        height,
        [220u8, 40, 30, 255].repeat((width * height) as usize),
    )
    .expect("frame");
    let second = ninocut_codec::Frame::new(
        width,
        height,
        [20u8, 60, 220, 255].repeat((width * height) as usize),
    )
    .expect("frame");
    vec![first, second]
}

fn create_project(session: &TestSession, name: &str) {
    ok(session, &["project", "create", name]);
}

#[test]
fn m31_heaac_m4a_codec_probe_decode_and_convert_round_trip() {
    let session = TestSession::new("m31-m4a");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);
    let m4a = root.join("tone.m4a");

    let encoded = ok(
        &session,
        &[
            "codec", "heaac", &path_str(&wav), &path_str(&m4a), "--bitrate", "64",
        ],
    );
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["codec"], "aac");
    assert_eq!(encoded["profile"], "heaac_v1");
    assert_eq!(encoded["container"], "m4a");
    assert_eq!(encoded["bitrate_kbps"], 64);
    assert_eq!(encoded["sample_rate"], 48_000);
    assert_eq!(encoded["channels"], 2);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&m4a).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"M4A ");
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));

    let m4a_repeat = root.join("tone-repeat.m4a");
    ok(
        &session,
        &[
            "codec", "heaac", &path_str(&wav), &path_str(&m4a_repeat), "--bitrate", "64",
        ],
    );
    assert_eq!(
        std::fs::read(&m4a).unwrap(),
        std::fs::read(&m4a_repeat).unwrap(),
        "CLI HE-AAC M4A encoding must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&m4a)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["has_video"], false);
    assert_eq!(info["audio_codec"], "aac");
    assert_eq!(info["audio_profile"], "heaac_v1");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    let sample_frames = info["audio_sample_frames"].as_u64().unwrap();
    assert!(sample_frames > 0);
    assert!(info["audio_duration_ms"].as_u64().unwrap() > 0);

    let decoded_wav = root.join("decoded.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "heaac", &path_str(&m4a), &path_str(&decoded_wav),
        ],
    );
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["codec"], "aac");
    assert_eq!(decoded["profile"], "heaac_v1");
    assert_eq!(decoded["container"], "m4a");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["frames"], sample_frames);
    assert!(std::fs::read(&decoded_wav).unwrap().starts_with(b"RIFF"));
    let decoded_probe = ok(&session, &["codec", "probe", &path_str(&decoded_wav)]);
    assert_eq!(decoded_probe["info"]["audio_sample_frames"], sample_frames);

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&m4a)]);
    assert_eq!(analyzed["format"], "mp4");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);

    let converted_m4a = root.join("converted.m4a");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&wav), &path_str(&converted_m4a),
            "--bitrate", "64",
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "m4a");
    assert_eq!(converted["profile"], "heaac_v1");
    assert_eq!(converted["bitrate_kbps"], 64);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let converted_probe = ok(&session, &["codec", "probe", &path_str(&converted_m4a)]);
    assert_eq!(converted_probe["info"]["audio_profile"], "heaac_v1");

    let converted_wav = root.join("converted-from-m4a.wav");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&converted_m4a), &path_str(&converted_wav),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "mp4");
    assert_eq!(converted["output_format"], "wav");
    assert!(converted["frames"].as_u64().unwrap() > 0);

    err(
        &session,
        &[
            "codec", "heaac", &path_str(&wav), &path_str(&root.join("bad-bitrate.m4a")),
            "--bitrate", "7",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "heaac", &path_str(&wav), &path_str(&root.join("bad.mp4")),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "convert", &path_str(&wav), &path_str(&root.join("bad-quality.m4a")),
            "--quality", "50",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "convert", &path_str(&wav), &path_str(&root.join("bad-codec.m4a")),
            "--codec", "vorbis",
        ],
        "invalid_argument",
    );
    let corrupt = root.join("corrupt.m4a");
    std::fs::write(&corrupt, b"not an mp4 stream").unwrap();
    let failure = err(
        &session,
        &[
            "codec", "heaac", &path_str(&corrupt), &path_str(&root.join("corrupt.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"));
    assert!(!root.join("corrupt.wav").exists());
}

#[test]
fn m31_h264_heaac_mp4_cli_round_trip_and_default_aac_lc_unchanged() {
    let session = TestSession::new("m31-h264");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir, &two_frames(16, 16));
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 1, 4_800);
    let mp4 = root.join("heaac.mp4");

    let encoded = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&mp4),
            "--fps", "30", "--audio", &path_str(&wav),
            "--audio-codec", "heaac", "--audio-bitrate", "32",
        ],
    );
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "heaac");
    assert_eq!(encoded["audio_profile"], "heaac_v1");
    assert_eq!(encoded["audio_bitrate_kbps"], 32);
    assert_eq!(encoded["codec"], "h264");
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&mp4).unwrap();
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));

    let probed = ok(&session, &["codec", "probe", &path_str(&mp4)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["video_codec"], "h264");
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["audio_codec"], "aac");
    assert_eq!(info["audio_profile"], "heaac_v1");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 1);
    let sample_frames = info["audio_sample_frames"].as_u64().unwrap();
    assert!(sample_frames > 0);

    let extracted = root.join("extracted");
    let extracted_wav = root.join("extracted.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&mp4), &path_str(&extracted),
            "--audio", &path_str(&extracted_wav),
        ],
    );
    assert_eq!(decoded["frames"], 2);
    assert!(extracted.join("frame-000000.png").is_file());
    assert!(std::fs::read(&extracted_wav).unwrap().starts_with(b"RIFF"));
    let wav_probe = ok(&session, &["codec", "probe", &path_str(&extracted_wav)]);
    assert_eq!(wav_probe["info"]["audio_sample_frames"], sample_frames);

    let mp4_wav = root.join("mp4-audio.wav");
    let extracted_audio = ok(
        &session,
        &[
            "codec", "heaac", &path_str(&mp4), &path_str(&mp4_wav),
        ],
    );
    assert_eq!(extracted_audio["direction"], "decode");
    assert_eq!(extracted_audio["profile"], "heaac_v1");
    assert_eq!(extracted_audio["container"], "mp4");
    assert_eq!(extracted_audio["sample_rate"], 48_000);
    assert_eq!(extracted_audio["frames"], sample_frames);

    // AAC-LC remains the default and still round-trips.
    let aac_mp4 = root.join("aac.mp4");
    let encoded_aac = ok(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&aac_mp4),
            "--fps", "30", "--audio", &path_str(&wav),
        ],
    );
    assert_eq!(encoded_aac["audio_codec"], "aac");
    assert_eq!(encoded_aac["audio_profile"], "aac_lc");
    let aac_probe = ok(&session, &["codec", "probe", &path_str(&aac_mp4)]);
    assert_eq!(aac_probe["info"]["audio_profile"], "aac_lc");
    let aac_extracted = root.join("aac-extracted");
    let aac_wav = root.join("aac-extracted.wav");
    let aac_decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&aac_mp4), &path_str(&aac_extracted),
            "--audio", &path_str(&aac_wav),
        ],
    );
    assert_eq!(aac_decoded["frames"], 2);
    assert!(aac_wav.is_file());

    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&root.join("bad-rate.mp4")),
            "--fps", "30", "--audio", &path_str(&wav),
            "--audio-codec", "heaac", "--audio-bitrate", "7",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&root.join("bad-pcm.mp4")),
            "--fps", "30", "--audio", &path_str(&wav),
            "--audio-codec", "pcm", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "h264", &path_str(&frames_dir), &path_str(&root.join("bad-noaudio.mp4")),
            "--fps", "30", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
}

#[test]
fn m31_render_heaac_mp4_and_capabilities() {
    let session = TestSession::new("m31-render");
    create_project(&session, "HeaacRender");
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "30"],
    );
    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill", "#ffffff"],
    );
    let root = session.root.clone();
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 9_600);

    let plan_path = root.join("plan.mp4");
    let plan = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&plan_path), "--frames", "0:2",
            "--audio", &path_str(&tone), "--audio-codec", "heaac",
            "--audio-bitrate", "64", "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "mp4");
    assert_eq!(plan["audio_codec"], "heaac");
    assert_eq!(plan["audio_plan"]["codec"], "heaac");
    assert_eq!(plan["encoding"]["audio_bitrate_kbps"], 64);

    let plan_min = root.join("plan-min.mp4");
    let plan = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&plan_min), "--frames", "0:2",
            "--audio", &path_str(&tone), "--audio-codec", "heaac",
            "--audio-bitrate", "8", "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(plan["audio_codec"], "heaac");
    assert_eq!(plan["encoding"]["audio_bitrate_kbps"], 8);

    let mp4 = root.join("out.mp4");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&mp4), "--frames", "0:2",
            "--audio", &path_str(&tone), "--audio-codec", "heaac",
            "--audio-bitrate", "64", "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["video_codec"], "h264");
    assert_eq!(rendered["audio_codec"], "heaac");
    assert_eq!(rendered["frames"], 2);
    assert!(mp4.is_file());
    let probed = ok(&session, &["codec", "probe", &path_str(&mp4)]);
    assert_eq!(probed["info"]["video_codec"], "h264");
    assert_eq!(probed["info"]["audio_codec"], "aac");
    assert_eq!(probed["info"]["audio_profile"], "heaac_v1");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);

    let extract_dir = root.join("render-frames");
    let render_wav = root.join("render-audio.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&mp4), &path_str(&extract_dir),
            "--audio", &path_str(&render_wav),
        ],
    );
    assert_eq!(decoded["frames"], 2);
    assert!(std::fs::read(&render_wav).unwrap().starts_with(b"RIFF"));

    let silent = root.join("silent.mp4");
    let rendered_default = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&silent), "--frames", "0:2",
            "--backend", "cpu",
        ],
    );
    assert!(rendered_default["audio_codec"].is_null());

    for (name, extra) in [
        ("bad-codec.webm", vec!["--audio-codec", "heaac"]),
        ("bad-codec.png", vec!["--audio-codec", "heaac"]),
        ("bad-bitrate.mp4", vec!["--audio-codec", "heaac", "--audio-bitrate", "7"]),
        ("bad-high.mp4", vec!["--audio-codec", "heaac", "--audio-bitrate", "193"]),
        ("bad-aac-low.mp4", vec!["--audio-codec", "aac", "--audio-bitrate", "8"]),
    ] {
        let output = root.join(name);
        let mut owned: Vec<String> = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&output),
            "--frame".to_string(),
            "0".to_string(),
            "--audio".to_string(),
            path_str(&tone),
            "--backend".to_string(),
            "cpu".to_string(),
            "--dry-run".to_string(),
        ];
        owned.extend(extra.into_iter().map(str::to_string));
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(
            message.contains("audio-codec") || message.contains("audio-bitrate"),
            "unexpected error message: {message}"
        );
        assert!(!output.exists());
    }

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats");
    for name in ["heaac-m4a", "h264-heaac-mp4"] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing codec format {name}"));
        assert_eq!(entry["encode"], true, "{name}");
        assert_eq!(entry["decode"], true, "{name}");
        assert_eq!(entry["container_format"], "mp4", "{name}");
        assert!(entry["notes"].as_str().is_some_and(|notes| notes.contains("HE-AAC")));
        assert!(entry["limits"].is_object(), "{name}");
    }
    let m4a = formats.iter().find(|entry| entry["name"] == "heaac-m4a").unwrap();
    assert_eq!(m4a["extensions"], json!(["m4a"]));
    assert_eq!(m4a["kind"], "audio");
    let h264_heaac = formats.iter().find(|entry| entry["name"] == "h264-heaac-mp4").unwrap();
    assert_eq!(h264_heaac["extensions"], json!(["mp4"]));

    let commands = global_ok(&session, &["capabilities"]);
    let entries = commands.as_array().expect("capabilities array");
    let find = |name: &str| {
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
    let heaac = find("codec.heaac");
    assert_eq!(flag(heaac, "bitrate")["default"], "96");
    let h264 = find("codec.h264");
    assert_eq!(
        flag(h264, "audio-codec")["possible_values"],
        json!(["aac", "heaac", "pcm", "opus", "flac"])
    );
    assert_eq!(flag(h264, "audio-bitrate")["takes_value"], true);
    let render = find("render.start");
    assert_eq!(flag(render, "audio-codec")["default"], "auto");
    assert_eq!(
        flag(render, "audio-codec")["possible_values"],
        json!(["auto", "aac", "heaac", "pcm", "opus", "flac"])
    );
}
