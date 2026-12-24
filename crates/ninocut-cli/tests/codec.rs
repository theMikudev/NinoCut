//! CLI integration tests for the native codec commands.

mod common;

use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

fn temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "ninocut-codec-cli-{label}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn run_global(args: &[&str]) -> Value {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn run(session: &common::TestSession, args: &[&str]) -> Value {
    let output: Output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run ninocut");
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid JSON: {error}\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

fn ok(value: &Value) -> &Value {
    assert_eq!(value["ok"], true, "command failed: {value}");
    &value["data"]
}

#[test]
fn codec_probe_and_apng_round_trip() {
    let session = common::TestSession::new("codec-apng");
    let root = session.root.clone();
    let input = root.join("frames");
    let frames = vec![
        ninocut_codec::Frame::black(4, 3).unwrap(),
        ninocut_codec::Frame::black(4, 3).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &input).unwrap();

    let probed = ok(&run(&session, &["codec", "probe", input.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "png-sequence");

    let output = root.join("clip.apng");
    let encoded = ok(&run(&session, &[
        "codec",
        "apng",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--fps",
        "30",
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["fps"], "30/1");
    let bytes = std::fs::read(&output).unwrap();
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(bytes.windows(4).any(|window| window == b"acTL"));

    let probed = ok(&run(&session, &["codec", "probe", output.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "png");
}

#[test]
fn codec_commands_are_advertised() {
    let capabilities = run_global(&["capabilities", "--json"]);
    let commands = ok(&capabilities).as_array().expect("capabilities");
    for name in [
        "codec.probe",
        "codec.avi",
        "codec.apng",
        "codec.mp4",
        "codec.h264",
        "codec.webm",
        "codec.frames",
    ] {
        let entry = commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"));
        assert_eq!(entry["implemented"], true, "{name} must be implemented");
    }
}

#[test]
fn codec_avi_encodes_a_motion_jpeg_container() {
    let session = common::TestSession::new("codec-avi");
    let root = session.root.clone();
    let input = root.join("frames");
    let frames = vec![
        ninocut_codec::Frame::black(8, 8).unwrap(),
        ninocut_codec::Frame::black(8, 8).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &input).unwrap();
    let output = root.join("clip.avi");
    let encoded = ok(&run(&session, &[
        "codec",
        "avi",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--fps",
        "30",
        "--quality",
        "75",
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["fps"], "30/1");
    assert_eq!(encoded["audio"], false);
    let bytes = std::fs::read(&output).unwrap();
    assert!(bytes.starts_with(b"RIFF"));
    assert_eq!(&bytes[8..12], b"AVI ");
    let probed = ok(&run(&session, &["codec", "probe", output.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "avi");

    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 8000]).unwrap();
    let wav = root.join("audio.wav");
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let output_with_audio = root.join("clip-audio.avi");
    let encoded = ok(&run(&session, &[
        "codec",
        "avi",
        input.to_str().unwrap(),
        output_with_audio.to_str().unwrap(),
        "--fps",
        "30",
        "--audio",
        wav.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["audio"], true);
    let bytes = std::fs::read(&output_with_audio).unwrap();
    assert!(bytes.windows(4).any(|window| window == b"auds"));
    assert!(bytes.windows(4).any(|window| window == b"01wb"));

    let extracted = root.join("extracted");
    let wav_path = root.join("extracted.wav");
    let decoded = ok(&run(&session, &[
        "codec",
        "frames",
        output_with_audio.to_str().unwrap(),
        extracted.to_str().unwrap(),
        "--audio",
        wav_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["audio"], common::display_canonical(&wav_path));
    assert!(std::fs::read(&wav_path).unwrap().starts_with(b"RIFF"));
}

#[test]
fn codec_mp4_encodes_a_native_mjpeg_container() {
    let session = common::TestSession::new("codec-mp4");
    let root = session.root.clone();
    let input = root.join("frames");
    let frames = vec![
        ninocut_codec::Frame::new(16, 16, vec![255; 16 * 16 * 4]).unwrap(),
        ninocut_codec::Frame::black(16, 16).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &input).unwrap();
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 4000]).unwrap();
    let wav = root.join("audio.wav");
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let output = root.join("clip.mp4");
    let encoded = ok(&run(&session, &[
        "codec",
        "mp4",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--fps",
        "30",
        "--audio",
        wav.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["audio"], true);
    let bytes = std::fs::read(&output).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    let probed = ok(&run(&session, &["codec", "probe", output.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "mp4");

    let extracted = root.join("extracted");
    let wav_path = root.join("extracted.wav");
    let decoded = ok(&run(&session, &[
        "codec",
        "frames",
        output.to_str().unwrap(),
        extracted.to_str().unwrap(),
        "--audio",
        wav_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["audio"], common::display_canonical(&wav_path));
    assert_eq!(
        std::fs::read(extracted.join("frame-000000.png"))
            .unwrap()
            .get(..8),
        Some(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..])
    );
    assert_eq!(
        std::fs::read(extracted.join("frame-000001.png"))
            .unwrap()
            .get(..8),
        Some(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..])
    );
    assert!(std::fs::read(&wav_path).unwrap().starts_with(b"RIFF"));
}

#[test]
fn codec_h264_encodes_and_decodes_a_native_mp4() {
    let session = common::TestSession::new("codec-h264");
    let root = session.root.clone();
    let input = root.join("frames");
    let mut pixels = vec![0u8; 16 * 16 * 4];
    for y in 0..16usize {
        for x in 0..16usize {
            let index = (y * 16 + x) * 4;
            pixels[index] = (x * 16) as u8;
            pixels[index + 1] = (y * 16) as u8;
            pixels[index + 2] = 120;
            pixels[index + 3] = 255;
        }
    }
    let frames = vec![
        ninocut_codec::Frame::new(16, 16, pixels).unwrap(),
        ninocut_codec::Frame::black(16, 16).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &input).unwrap();
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    let wav = root.join("audio.wav");
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let output = root.join("clip-h264.mp4");
    let encoded = ok(&run(&session, &[
        "codec",
        "h264",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--fps",
        "30",
        "--audio",
        wav.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "aac");
    assert_eq!(encoded["codec"], "h264");
    let bytes = std::fs::read(&output).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"avc1"));
    assert!(bytes.windows(4).any(|window| window == b"avcC"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));
    let probed = ok(&run(&session, &["codec", "probe", output.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "mp4");

    let extracted = root.join("extracted");
    let wav_path = root.join("extracted.wav");
    let decoded = ok(&run(&session, &[
        "codec",
        "frames",
        output.to_str().unwrap(),
        extracted.to_str().unwrap(),
        "--audio",
        wav_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["audio"], common::display_canonical(&wav_path));
    assert!(extracted.join("frame-000000.png").is_file());
    assert!(extracted.join("frame-000001.png").is_file());
    assert!(std::fs::read(&wav_path).unwrap().starts_with(b"RIFF"));
}

#[test]
fn codec_webm_encodes_and_decodes_native_vp9_opus() {
    let session = common::TestSession::new("codec-webm");
    let root = session.root.clone();
    let input = root.join("frames");
    let mut pixels = vec![0u8; 32 * 32 * 4];
    for y in 0..32usize {
        for x in 0..32usize {
            let index = (y * 32 + x) * 4;
            pixels[index] = (x * 8) as u8;
            pixels[index + 1] = (y * 8) as u8;
            pixels[index + 2] = 140;
            pixels[index + 3] = 255;
        }
    }
    let frames = vec![
        ninocut_codec::Frame::new(32, 32, pixels).unwrap(),
        ninocut_codec::Frame::black(32, 32).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &input).unwrap();
    let samples = (0..9_600)
        .map(|index| ((index as f32 * 0.05).sin() * 8_000.0) as i16)
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(48_000, 1, samples).unwrap();
    let wav = root.join("audio.wav");
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let output = root.join("clip.webm");
    let encoded = ok(&run(&session, &[
        "codec",
        "webm",
        input.to_str().unwrap(),
        output.to_str().unwrap(),
        "--fps",
        "30",
        "--audio",
        wav.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "opus");
    assert_eq!(encoded["codec"], "vp9");
    let bytes = std::fs::read(&output).unwrap();
    assert!(bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
    assert!(bytes.windows(4).any(|window| window == b"webm"));
    assert!(bytes.windows(5).any(|window| window == b"V_VP9"));
    assert!(bytes.windows(6).any(|window| window == b"A_OPUS"));
    let probed = ok(&run(&session, &["codec", "probe", output.to_str().unwrap(), "--json"])).clone();
    assert_eq!(probed["format"], "webm");

    let extracted = root.join("extracted");
    let wav_path = root.join("extracted.wav");
    let decoded = ok(&run(&session, &[
        "codec",
        "frames",
        output.to_str().unwrap(),
        extracted.to_str().unwrap(),
        "--audio",
        wav_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["audio"], common::display_canonical(&wav_path));
    assert!(extracted.join("frame-000000.png").is_file());
    assert!(extracted.join("frame-000001.png").is_file());
    assert!(std::fs::read(&wav_path).unwrap().starts_with(b"RIFF"));
}

#[test]
fn codec_probe_handles_large_header_only_unknown_and_truncated_files() {
    let session = common::TestSession::new("codec-probe-large");
    let root = session.root.clone();
    let frame = ninocut_codec::Frame::black(2, 2).unwrap();
    let mut png = ninocut_codec::encode_png(&frame).unwrap();
    png.resize(8192, 0);
    let png_path = root.join("large.png");
    std::fs::write(&png_path, &png).unwrap();
    let probed = ok(&run(&session, &[
        "codec",
        "probe",
        png_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(probed["format"], "png");
    assert_eq!(probed["info"]["width"], 2);
    assert_eq!(probed["info"]["height"], 2);

    let mut unknown = vec![0u8; 16 * 1024];
    unknown[..21].copy_from_slice(b"not a media container");
    let unknown_path = root.join("unknown.bin");
    std::fs::write(&unknown_path, &unknown).unwrap();
    let probed = ok(&run(&session, &[
        "codec",
        "probe",
        unknown_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(probed["format"], "unknown");
    assert!(probed["info"].is_null());

    let truncated_path = root.join("truncated.png");
    std::fs::write(&truncated_path, &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).unwrap();
    let probed = ok(&run(&session, &[
        "codec",
        "probe",
        truncated_path.to_str().unwrap(),
        "--json",
    ]))
    .clone();
    assert_eq!(probed["format"], "png");
    assert!(probed["info"].is_null());
}

