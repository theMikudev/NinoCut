//! M35 CLI integration coverage for ALAC-in-MP4/M4A (alac sample entry +
//! alac magic cookie) codec alac/convert/probe/capabilities, audio
//! analyze/master, timeline audio asset decoding, and FLAC-in-MP4/HE-AAC M4A
//! regressions.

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

fn parse(output: &Output) -> Value {
    common::json(output)
}

fn ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session_output(session, args);
    let value = parse(&output);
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
    let value = parse(&output);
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
    let value = parse(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn create_project(session: &TestSession, name: &str) {
    ok(session, &["project", "create", name]);
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| ((index as f32 * 0.05).sin() * 9_000.0) as i16)
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn write_24bit_wav(path: &Path, frames: usize) -> ninocut_codec::FlacAudio {
    let audio = ninocut_codec::FlacAudio {
        sample_rate: 44_100,
        channels: 2,
        bits_per_sample: 24,
        samples_interleaved_i32: (0..2 * frames)
            .map(|index| ((index as f32 * 0.04).sin() * 2_000_000.0) as i32)
            .collect(),
    };
    std::fs::write(
        path,
        ninocut_codec::encode_wav_pcm_extended(&audio).expect("encode 24-bit wav"),
    )
    .expect("write 24-bit wav");
    audio
}

#[test]
fn codec_alac_m4a_convert_probe_decode_and_capabilities() {
    let session = TestSession::new("m35-alac-m4a-codec");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let original = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav).unwrap()).unwrap();

    // codec convert WAV -> .m4a ALAC (--codec alac) and deterministic output.
    let m4a = root.join("tone.m4a");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a),
            "--codec",
            "alac",
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "alac-m4a");
    assert_eq!(converted["codec"], "alac");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(converted["frames"], 12_000);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&m4a).expect("read alac m4a");
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"M4A ");
    assert!(bytes.windows(4).any(|window| window == b"alac"));
    assert!(bytes.windows(4).any(|window| window == b"moov"));
    assert!(bytes.windows(4).any(|window| window == b"mdat"));
    let m4a_again = root.join("tone-again.m4a");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a_again),
            "--codec",
            "alac",
        ],
    );
    assert_eq!(std::fs::read(&m4a_again).unwrap(), bytes);

    // codec convert WAV -> .mp4 ALAC (--codec alac required).
    let mp4 = root.join("tone.mp4");
    let converted_mp4 = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&mp4),
            "--codec",
            "alac",
        ],
    );
    assert_eq!(converted_mp4["output_format"], "alac-mp4");
    assert_eq!(converted_mp4["codec"], "alac");
    assert_eq!(converted_mp4["bits_per_sample"], 16);
    let mp4_bytes = std::fs::read(&mp4).expect("read alac mp4");
    assert_eq!(&mp4_bytes[8..12], b"isom");
    assert!(mp4_bytes.windows(4).any(|window| window == b"alac"));
    assert!(mp4_bytes.windows(4).any(|window| window == b"moov"));
    assert!(mp4_bytes.windows(4).any(|window| window == b"mdat"));

    let probed = ok(&session, &["codec", "probe", &path_str(&m4a)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["has_video"], false);
    assert_eq!(info["audio_codec"], "alac");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_bits_per_sample"], 16);
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);
    assert_eq!(info["duration_ms"], 250);
    assert!(info["audio_profile"].is_null());
    assert!(info["video_codec"].is_null());
    let probed_mp4 = ok(&session, &["codec", "probe", &path_str(&mp4)]);
    assert_eq!(probed_mp4["info"]["audio_codec"], "alac");
    assert_eq!(probed_mp4["info"]["audio_bits_per_sample"], 16);
    assert_eq!(probed_mp4["info"]["audio_sample_frames"], 12_000);

    // codec convert ALAC-in-MP4/M4A -> WAV.
    let decoded_wav = root.join("decoded.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&m4a),
            &path_str(&decoded_wav),
        ],
    );
    assert_eq!(decoded["input_format"], "alac-m4a");
    assert_eq!(decoded["output_format"], "wav");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["bits_per_sample"], 16);
    assert_eq!(decoded["frames"], 12_000);
    let roundtrip =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_wav).unwrap()).unwrap();
    assert_eq!(roundtrip, original);
    let decoded_from_mp4 = root.join("decoded-mp4.wav");
    let decoded_mp4_payload = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&mp4),
            &path_str(&decoded_from_mp4),
        ],
    );
    assert_eq!(decoded_mp4_payload["input_format"], "alac-mp4");
    assert_eq!(decoded_mp4_payload["output_format"], "wav");
    let roundtrip_mp4 =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_from_mp4).unwrap()).unwrap();
    assert_eq!(roundtrip_mp4, original);

    // Dedicated codec alac command WAV <-> .m4a/.mp4 preserving PCM bit depth.
    let direct_m4a = root.join("direct.m4a");
    let direct = ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&wav),
            &path_str(&direct_m4a),
        ],
    );
    assert_eq!(direct["direction"], "encode");
    assert_eq!(direct["sample_rate"], 48_000);
    assert_eq!(direct["channels"], 2);
    assert_eq!(direct["bits_per_sample"], 16);
    assert_eq!(direct["frames"], 12_000);
    assert_eq!(std::fs::read(&direct_m4a).unwrap(), bytes);
    let direct_wav = root.join("direct.wav");
    let direct_decode = ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&direct_m4a),
            &path_str(&direct_wav),
        ],
    );
    assert_eq!(direct_decode["direction"], "decode");
    assert_eq!(direct_decode["bits_per_sample"], 16);
    assert_eq!(direct_decode["frames"], 12_000);
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&direct_wav).unwrap()).unwrap(),
        original
    );
    let direct_mp4 = root.join("direct.mp4");
    ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&wav),
            &path_str(&direct_mp4),
        ],
    );
    let direct_mp4_wav = root.join("direct-mp4.wav");
    ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&direct_mp4),
            &path_str(&direct_mp4_wav),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&direct_mp4_wav).unwrap()).unwrap(),
        original
    );

    // Extended 24-bit stereo ALAC-in-MP4 preserves bit depth in codec alac WAV
    // decode and reports audio_bits_per_sample in probe/codec convert.
    let wav24 = root.join("tone24.wav");
    let alac24 = write_24bit_wav(&wav24, 1_000);
    let m4a24 = root.join("tone24.m4a");
    let encoded24 = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav24),
            &path_str(&m4a24),
            "--codec",
            "alac",
        ],
    );
    assert_eq!(encoded24["bits_per_sample"], 24);
    assert_eq!(encoded24["sample_rate"], 44_100);
    assert_eq!(encoded24["frames"], 1_000);
    let probed24 = ok(&session, &["codec", "probe", &path_str(&m4a24)]);
    assert_eq!(probed24["info"]["audio_codec"], "alac");
    assert_eq!(probed24["info"]["audio_sample_rate"], 44_100);
    assert_eq!(probed24["info"]["audio_channels"], 2);
    assert_eq!(probed24["info"]["audio_bits_per_sample"], 24);
    assert_eq!(probed24["info"]["audio_sample_frames"], 1_000);
    let decoded24 = root.join("tone24-out.wav");
    let decoded24_payload = ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&m4a24),
            &path_str(&decoded24),
        ],
    );
    assert_eq!(decoded24_payload["bits_per_sample"], 24);
    assert_eq!(decoded24_payload["frames"], 1_000);
    let decoded24_audio =
        ninocut_codec::decode_wav_pcm_extended(&std::fs::read(&decoded24).unwrap()).unwrap();
    assert_eq!(decoded24_audio, alac24);
    let mp4_24 = root.join("tone24.mp4");
    ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&wav24),
            &path_str(&mp4_24),
        ],
    );
    let mp4_24_wav = root.join("tone24-mp4-out.wav");
    ok(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&mp4_24),
            &path_str(&mp4_24_wav),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_wav_pcm_extended(&std::fs::read(&mp4_24_wav).unwrap()).unwrap(),
        alac24
    );
    let conv24_wav = root.join("converted24.wav");
    let conv24 = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&m4a24),
            &path_str(&conv24_wav),
        ],
    );
    assert_eq!(conv24["input_format"], "alac-m4a");
    assert_eq!(conv24["output_format"], "wav");
    assert_eq!(conv24["bits_per_sample"], 16);
    assert_eq!(conv24["frames"], 1_000);
    let conv24_pcm =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&conv24_wav).unwrap()).unwrap();
    assert_eq!(conv24_pcm.channels(), 2);
    assert_eq!(conv24_pcm.samples().len(), 2_000);

    // Strict flags and malformed inputs.
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("no-codec.mp4")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("no-codec.mp4").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-codec.m4a")),
            "--codec",
            "vorbis",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-codec.m4a").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-codec.mp4")),
            "--codec",
            "opus",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-codec.mp4").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-bitrate.m4a")),
            "--codec",
            "alac",
            "--bitrate",
            "64",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-bitrate.m4a").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-quality.m4a")),
            "--codec",
            "alac",
            "--quality",
            "50",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-quality.m4a").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-target.wav")),
            "--codec",
            "alac",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-target.wav").exists());
    err(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&wav),
            &path_str(&root.join("bad-pair.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-pair.wav").exists());
    err(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&m4a),
            &path_str(&root.join("bad-pair.m4a")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-pair.m4a").exists());
    let truncated = root.join("truncated.m4a");
    std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated),
            &path_str(&root.join("truncated.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("truncated.wav").exists());
    err(
        &session,
        &[
            "codec",
            "alac",
            &path_str(&truncated),
            &path_str(&root.join("truncated-alac.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("truncated-alac.wav").exists());

    // codec capabilities entry and --codec metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let alac_mp4 = formats
        .iter()
        .find(|entry| entry["name"] == "alac-mp4")
        .expect("alac-mp4 format capability");
    assert_eq!(alac_mp4["container_format"], "mp4");
    assert_eq!(alac_mp4["kind"], "audio");
    assert_eq!(alac_mp4["encode"], true);
    assert_eq!(alac_mp4["decode"], true);
    assert_eq!(alac_mp4["extensions"], json!(["m4a", "mp4"]));
    assert_eq!(alac_mp4["limits"]["bit_depth"], "16/24");
    assert_eq!(alac_mp4["limits"]["sample_rate"], "8000..=192000");
    assert_eq!(alac_mp4["limits"]["channels"], "mono/stereo");
    assert_eq!(alac_mp4["limits"]["legacy_bit_depth"], 16);
    assert_eq!(alac_mp4["limits"]["legacy_sample_rate"], "8000..=96000");
    assert_eq!(alac_mp4["limits"]["legacy_channels"], "mono/stereo");
    assert_eq!(alac_mp4["limits"]["max_bytes"], 268_435_456u64);
    assert_eq!(alac_mp4["limits"]["max_pcm_samples"], 32_000_000u64);
    assert_eq!(alac_mp4["limits"]["max_samples"], 1_000_000u64);
    assert_eq!(alac_mp4["limits"]["max_frame_length"], 65_536u64);
    let notes = alac_mp4["notes"].as_str().expect("alac-mp4 notes");
    assert!(notes.contains("alac"));
    assert!(notes.contains("ALACSpecificConfig"));
    assert!(notes.contains("One ALAC frame per MP4 sample"));
    assert!(notes.contains("audio_bits_per_sample"));
    assert!(notes.contains("no video track"));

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
    let convert_command = find("codec.convert");
    assert_eq!(
        flag(convert_command, "codec")["possible_values"],
        json!(["opus", "vorbis", "flac", "alac"])
    );
    let convert_help = flag(convert_command, "codec")["help"]
        .as_str()
        .unwrap_or("");
    assert!(convert_help.contains("FLAC-in-MP4"));
    assert!(convert_help.contains("ALAC-in-MP4"));
    let alac_summary = find("codec.alac")["summary"].as_str().unwrap_or("");
    assert!(alac_summary.contains(".m4a/.mp4"));
    assert!(alac_summary.contains("ALAC"));
}

#[test]
fn audio_analyze_master_and_timeline_accept_alac_mp4() {
    let session = TestSession::new("m35-alac-m4a-audio");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let m4a = root.join("tone.m4a");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a),
            "--codec",
            "alac",
        ],
    );
    let mp4 = root.join("tone.mp4");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&mp4),
            "--codec",
            "alac",
        ],
    );

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&m4a)]);
    assert_eq!(analyzed["format"], "alac-mp4");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);
    let analyzed_mp4 = ok(&session, &["audio", "analyze", &path_str(&mp4)]);
    assert_eq!(analyzed_mp4["format"], "alac-mp4");
    assert_eq!(analyzed_mp4["channels"], 2);

    let wav24 = root.join("tone24.wav");
    let _alac24 = write_24bit_wav(&wav24, 1_000);
    let m4a24 = root.join("tone24.m4a");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav24),
            &path_str(&m4a24),
            "--codec",
            "alac",
        ],
    );
    let analyzed24 = ok(&session, &["audio", "analyze", &path_str(&m4a24)]);
    assert_eq!(analyzed24["format"], "alac-mp4");
    assert_eq!(analyzed24["sample_rate"], 44_100);
    assert_eq!(analyzed24["channels"], 2);
    assert_eq!(analyzed24["analysis"]["frames"], 1_000);

    let mastered_wav = root.join("mastered.wav");
    let mastered = ok(
        &session,
        &[
            "audio",
            "master",
            &path_str(&m4a),
            &path_str(&mastered_wav),
        ],
    );
    assert_eq!(mastered["sample_rate"], 48_000);
    assert_eq!(mastered["channels"], 2);
    assert_eq!(mastered["frames"], 12_000);
    assert!(mastered_wav.is_file());

    create_project(&session, "AlacMp4Audio");
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "16",
            "--height",
            "16",
            "--fps",
            "30",
        ],
    );
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&m4a),
            "--id",
            "alac_m4a",
            "--filename",
            "tone.m4a",
        ],
    );
    assert_eq!(imported["kind"], "audio_m4a");
    let imported_mp4 = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&mp4),
            "--id",
            "alac_mp4",
            "--filename",
            "tone.mp4",
        ],
    );
    assert_eq!(imported_mp4["kind"], "video_mp4");
    ok(&session, &["timeline", "create", "--duration", "0.25"]);
    ok(
        &session,
        &[
            "timeline",
            "track",
            "add",
            "--id",
            "audio.main",
            "--kind",
            "audio",
        ],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "audio.main",
            "--id",
            "bed_m4a",
            "--kind",
            "audio",
            "--asset",
            "alac_m4a",
            "--start",
            "0",
            "--duration",
            "0.25",
        ],
    );
    ok(
        &session,
        &[
            "timeline",
            "track",
            "add",
            "--id",
            "audio.second",
            "--kind",
            "audio",
        ],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "audio.second",
            "--id",
            "bed_mp4",
            "--kind",
            "audio",
            "--asset",
            "alac_mp4",
            "--start",
            "0",
            "--duration",
            "0.25",
        ],
    );
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["clip_count"], 2);
    assert!(report["missing_assets"].as_array().unwrap().is_empty());
    for clip in report["clips"].as_array().unwrap() {
        assert_eq!(clip["asset_available"], true);
    }
    let warnings = report["warnings"].as_array().unwrap();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "ALAC-in-MP4 timeline audio must decode: {warnings:?}"
    );
}

#[test]
fn alac_changes_preserve_flac_mp4_and_plain_heaac_m4a() {
    let session = TestSession::new("m35-alac-m4a-regressions");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let original = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav).unwrap()).unwrap();

    // FLAC-in-M4A with --codec flac remains available and decodable.
    let flac_m4a = root.join("flac.m4a");
    let flac_converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&flac_m4a),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(flac_converted["output_format"], "flac-m4a");
    assert_eq!(flac_converted["codec"], "flac");
    let flac_probed = ok(&session, &["codec", "probe", &path_str(&flac_m4a)]);
    assert_eq!(flac_probed["info"]["audio_codec"], "flac");
    assert_eq!(flac_probed["info"]["audio_bits_per_sample"], 16);
    let flac_wav = root.join("flac-out.wav");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&flac_m4a),
            &path_str(&flac_wav),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&flac_wav).unwrap()).unwrap(),
        original
    );

    // Plain .m4a without --codec stays HE-AAC v1 and still decodes.
    let heaac_m4a = root.join("heaac.m4a");
    let heaac_converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&heaac_m4a),
        ],
    );
    assert_eq!(heaac_converted["output_format"], "m4a");
    assert_eq!(heaac_converted["profile"], "heaac_v1");
    let heaac_probed = ok(&session, &["codec", "probe", &path_str(&heaac_m4a)]);
    assert_eq!(heaac_probed["info"]["audio_codec"], "aac");
    assert_eq!(heaac_probed["info"]["audio_profile"], "heaac_v1");
    let heaac_wav = root.join("heaac-out.wav");
    let heaac_decoded = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&heaac_m4a),
            &path_str(&heaac_wav),
        ],
    );
    assert_eq!(heaac_decoded["input_format"], "mp4");
    assert_eq!(heaac_decoded["output_format"], "wav");
    assert!(heaac_decoded["frames"].as_u64().unwrap() > 0);
    assert!(heaac_wav.is_file());
}
