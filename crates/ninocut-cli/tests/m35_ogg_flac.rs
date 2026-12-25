//! M35 CLI integration coverage for Ogg FLAC (mapping version 1.0) codec
//! encode/decode/probe/convert/capabilities, audio analyze/master, and
//! timeline audio asset decoding.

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
fn codec_ogg_flac_encode_probe_decode_convert_and_capabilities() {
    let session = TestSession::new("m35-ogg-flac-codec");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let ogg = root.join("tone.ogg");
    let encoded = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&ogg),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["codec"], "flac");
    assert_eq!(encoded["sample_rate"], 48_000);
    assert_eq!(encoded["channels"], 2);
    assert_eq!(encoded["bits_per_sample"], 16);
    assert_eq!(encoded["frames"], 12_000);
    assert_eq!(encoded["quality"], 80);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&ogg).expect("read ogg flac");
    assert!(bytes.starts_with(b"OggS"));
    assert_eq!(bytes[28], 0x7f);
    assert_eq!(&bytes[29..33], b"FLAC");
    assert!(bytes.len() >= 79);

    // Deterministic output and .oga extension support.
    let ogg_again = root.join("tone-again.ogg");
    ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&ogg_again),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(std::fs::read(&ogg_again).unwrap(), bytes);
    let oga = root.join("tone.oga");
    let encoded_oga = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&oga),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(encoded_oga["codec"], "flac");
    assert_eq!(std::fs::read(&oga).unwrap(), bytes);

    let probed = ok(&session, &["codec", "probe", &path_str(&ogg)]);
    assert_eq!(probed["format"], "ogg");
    let info = &probed["info"];
    assert_eq!(info["container"], "ogg");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["has_video"], false);
    assert_eq!(info["audio_codec"], "flac");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);
    assert_eq!(info["stream_count"], 1);
    assert!(info["video_codec"].is_null());

    let decoded_wav = root.join("decoded.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&ogg),
            &path_str(&decoded_wav),
        ],
    );
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["codec"], "flac");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["bits_per_sample"], 16);
    assert_eq!(decoded["frames"], 12_000);
    assert!(decoded.get("quality").is_none());
    let original = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav).unwrap()).unwrap();
    let roundtrip =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_wav).unwrap()).unwrap();
    assert_eq!(roundtrip, original);

    let decoded_oga = root.join("decoded-oga.wav");
    ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&oga),
            &path_str(&decoded_oga),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_oga).unwrap()).unwrap(),
        original
    );

    // Extended 24-bit PCM round-trips through codec ogg --codec flac and
    // preserves its bit depth in the decoded WAV.
    let wav24 = root.join("tone24.wav");
    let flac24 = write_24bit_wav(&wav24, 1_000);
    let ogg24 = root.join("tone24.ogg");
    let encoded24 = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav24),
            &path_str(&ogg24),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(encoded24["bits_per_sample"], 24);
    assert_eq!(encoded24["sample_rate"], 44_100);
    assert_eq!(encoded24["frames"], 1_000);
    let probed24 = ok(&session, &["codec", "probe", &path_str(&ogg24)]);
    assert_eq!(probed24["info"]["audio_codec"], "flac");
    assert_eq!(probed24["info"]["audio_sample_rate"], 44_100);
    assert_eq!(probed24["info"]["audio_channels"], 2);
    assert_eq!(probed24["info"]["audio_sample_frames"], 1_000);
    let decoded24 = root.join("tone24-out.wav");
    let decoded24_payload = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&ogg24),
            &path_str(&decoded24),
        ],
    );
    assert_eq!(decoded24_payload["bits_per_sample"], 24);
    let decoded24_audio =
        ninocut_codec::decode_wav_pcm_extended(&std::fs::read(&decoded24).unwrap()).unwrap();
    assert_eq!(decoded24_audio, flac24);

    // codec convert source and target support.
    let converted_ogg = root.join("converted.ogg");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&converted_ogg),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "ogg-flac");
    assert_eq!(converted["codec"], "flac");
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(converted["frames"], 12_000);
    let converted_oga = root.join("converted.oga");
    let converted_oga_payload = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&converted_oga),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(converted_oga_payload["output_format"], "ogg-flac");

    let converted_from_ogg = root.join("from-ogg.wav");
    let converted_from_ogg = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&ogg),
            &path_str(&converted_from_ogg),
        ],
    );
    assert_eq!(converted_from_ogg["input_format"], "ogg-flac");
    assert_eq!(converted_from_ogg["output_format"], "wav");
    assert_eq!(converted_from_ogg["sample_rate"], 48_000);
    assert_eq!(converted_from_ogg["channels"], 2);
    assert_eq!(converted_from_ogg["frames"], 12_000);
    let converted_flac = root.join("from-ogg.flac");
    let converted_flac = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&ogg),
            &path_str(&converted_flac),
        ],
    );
    assert_eq!(converted_flac["input_format"], "ogg-flac");
    assert_eq!(converted_flac["output_format"], "flac");
    assert_eq!(converted_flac["frames"], 12_000);
    let converted_24_oga = root.join("converted24.oga");
    let converted_24 = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav24),
            &path_str(&converted_24_oga),
            "--codec",
            "flac",
        ],
    );
    assert_eq!(converted_24["output_format"], "ogg-flac");
    assert_eq!(converted_24["bits_per_sample"], 24);
    assert_eq!(converted_24["frames"], 1_000);
    let converted_24_flac_path = root.join("converted24.flac");
    let converted_24_flac = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&converted_24_oga),
            &path_str(&converted_24_flac_path),
        ],
    );
    assert_eq!(converted_24_flac["input_format"], "ogg-flac");
    assert_eq!(converted_24_flac["output_format"], "flac");
    assert_eq!(converted_24_flac["bits_per_sample"], 24);
    let roundtrip24 = ninocut_codec::decode_flac_extended(
        &std::fs::read(&converted_24_flac_path).unwrap(),
    )
    .unwrap();
    assert_eq!(roundtrip24, flac24);

    // Strict extension and malformed-input errors.
    err(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&root.join("bad-flac.opus")),
            "--codec",
            "flac",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-flac.opus").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-convert.opus")),
            "--codec",
            "flac",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-convert.opus").exists());
    let truncated = root.join("truncated.ogg");
    std::fs::write(&truncated, &bytes[..bytes.len() / 2]).unwrap();
    err(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&truncated),
            &path_str(&root.join("truncated.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("truncated.wav").exists());

    // codec capabilities and flag metadata include Ogg FLAC.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let ogg_flac = formats
        .iter()
        .find(|entry| entry["name"] == "ogg-flac")
        .expect("ogg-flac format capability");
    assert_eq!(ogg_flac["container_format"], "ogg");
    assert_eq!(ogg_flac["kind"], "audio");
    assert_eq!(ogg_flac["encode"], true);
    assert_eq!(ogg_flac["decode"], true);
    assert_eq!(ogg_flac["extensions"], json!(["ogg", "oga"]));
    assert_eq!(ogg_flac["limits"]["bit_depth"], "8/16/24/32");
    assert_eq!(ogg_flac["limits"]["sample_rate"], "8000..=192000");
    assert_eq!(ogg_flac["limits"]["channels"], "1..=8");
    assert_eq!(ogg_flac["limits"]["max_bytes"], 268_435_456u64);
    assert_eq!(ogg_flac["limits"]["max_pages"], 2_000_000u64);
    assert_eq!(ogg_flac["limits"]["max_packets"], 1_000_000u64);
    assert_eq!(ogg_flac["limits"]["max_packet_bytes"], 67_108_864u64);
    assert_eq!(ogg_flac["limits"]["max_pcm_samples"], 32_000_000u64);
    assert_eq!(ogg_flac["limits"]["max_ogg_pcm_samples"], 64_000_000u64);
    assert_eq!(ogg_flac["limits"]["max_duration_seconds"], 3_600u64);
    let notes = ogg_flac["notes"].as_str().expect("ogg-flac notes");
    assert!(notes.contains("mapping version 1.0"));
    assert!(notes.contains("VORBIS_COMMENT"));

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
    let ogg_command = find("codec.ogg");
    assert_eq!(
        flag(ogg_command, "codec")["possible_values"],
        json!(["opus", "vorbis", "flac"])
    );
    let convert_command = find("codec.convert");
    assert_eq!(
        flag(convert_command, "codec")["possible_values"],
        json!(["opus", "vorbis", "flac", "alac"])
    );
}

#[test]
fn audio_analyze_master_and_timeline_accept_ogg_flac() {
    let session = TestSession::new("m35-ogg-flac-audio");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let ogg = root.join("tone.ogg");
    ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&ogg),
            "--codec",
            "flac",
        ],
    );

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&ogg)]);
    assert_eq!(analyzed["format"], "ogg-flac");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);

    let wav24 = root.join("tone24.wav");
    let _flac24 = write_24bit_wav(&wav24, 1_000);
    let ogg24 = root.join("tone24.ogg");
    ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav24),
            &path_str(&ogg24),
            "--codec",
            "flac",
        ],
    );
    let analyzed24 = ok(&session, &["audio", "analyze", &path_str(&ogg24)]);
    assert_eq!(analyzed24["format"], "ogg-flac");
    assert_eq!(analyzed24["sample_rate"], 44_100);
    assert_eq!(analyzed24["channels"], 2);
    assert_eq!(analyzed24["analysis"]["frames"], 1_000);

    let mastered_wav = root.join("mastered.wav");
    let mastered = ok(
        &session,
        &[
            "audio",
            "master",
            &path_str(&ogg),
            &path_str(&mastered_wav),
        ],
    );
    assert_eq!(mastered["sample_rate"], 48_000);
    assert_eq!(mastered["channels"], 2);
    assert_eq!(mastered["frames"], 12_000);
    assert!(mastered_wav.is_file());

    create_project(&session, "OggFlacAudio");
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
            &path_str(&ogg),
            "--id",
            "flac_tone",
            "--filename",
            "tone.ogg",
        ],
    );
    assert_eq!(imported["kind"], "audio_ogg");
    let oga = root.join("tone.oga");
    std::fs::copy(&ogg, &oga).expect("copy oga");
    let imported_oga = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&oga),
            "--id",
            "flac_tone_oga",
            "--filename",
            "tone.oga",
        ],
    );
    assert_eq!(imported_oga["kind"], "audio_ogg");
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
            "bed",
            "--kind",
            "audio",
            "--asset",
            "flac_tone",
            "--start",
            "0",
            "--duration",
            "0.25",
        ],
    );
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["clip_count"], 1);
    assert!(report["missing_assets"].as_array().unwrap().is_empty());
    assert_eq!(report["clips"][0]["asset_available"], true);
    let warnings = report["warnings"].as_array().unwrap();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "Ogg FLAC timeline audio must decode: {warnings:?}"
    );
}