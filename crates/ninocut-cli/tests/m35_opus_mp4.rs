//! M35 CLI integration coverage for Opus-in-MP4/M4A (Opus sample entry +
//! dOps OpusSpecificBox) codec convert/probe/capabilities, audio
//! analyze/master, timeline audio asset decoding, and Ogg Opus/FLAC-in-MP4/
//! HE-AAC M4A regressions.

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

fn tone_samples(channels: u16, frames: usize) -> Vec<i16> {
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        for channel in 0..usize::from(channels) {
            let phase = frame as f32 * 0.05 + channel as f32 * 0.4;
            let value = (phase.sin() * 9_000.0) as i32 + ((frame as i32 + channel as i32) % 11) - 5;
            samples.push(value.clamp(-32768, 32767) as i16);
        }
    }
    samples
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let audio = ninocut_codec::AudioBuffer::new(
        sample_rate,
        channels,
        tone_samples(channels, frames),
    )
    .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

fn mean_abs_error(a: &ninocut_codec::AudioBuffer, b: &ninocut_codec::AudioBuffer) -> f64 {
    assert_eq!(a.samples().len(), b.samples().len());
    let total: i64 = a
        .samples()
        .iter()
        .zip(b.samples())
        .map(|(left, right)| i64::from(*left) - i64::from(*right))
        .map(i64::abs)
        .sum();
    total as f64 / a.samples().len() as f64
}

#[test]
fn codec_opus_m4a_convert_probe_decode_and_capabilities() {
    let session = TestSession::new("m35-opus-m4a-codec");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let original = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav).unwrap()).unwrap();

    // codec convert WAV -> .m4a Opus (--codec opus) and deterministic output.
    let m4a = root.join("tone.m4a");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a),
            "--codec",
            "opus",
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "opus-m4a");
    assert_eq!(converted["codec"], "opus");
    assert_eq!(converted["quality"], 80);
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(converted["frames"], 12_000);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&m4a).expect("read opus m4a");
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"M4A ");
    assert_eq!(&bytes[20..24], b"isom");
    assert_eq!(&bytes[24..28], b"mp42");
    assert!(bytes.windows(4).any(|window| window == b"Opus"));
    assert!(bytes.windows(4).any(|window| window == b"dOps"));
    assert!(bytes.windows(4).any(|window| window == b"moov"));
    assert!(bytes.windows(4).any(|window| window == b"mdat"));
    assert!(!bytes.windows(4).any(|window| window == b"stss"));
    let m4a_again = root.join("tone-again.m4a");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a_again),
            "--codec",
            "opus",
        ],
    );
    assert_eq!(std::fs::read(&m4a_again).unwrap(), bytes);

    // --quality controls Opus encoding.
    let m4a_quality = root.join("tone-q30.m4a");
    let quality_converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&m4a_quality),
            "--codec",
            "opus",
            "--quality",
            "30",
        ],
    );
    assert_eq!(quality_converted["output_format"], "opus-m4a");
    assert_eq!(quality_converted["quality"], 30);
    assert_ne!(std::fs::read(&m4a_quality).unwrap(), bytes);

    // codec convert WAV -> .mp4 Opus (--codec opus required).
    let mp4 = root.join("tone.mp4");
    let converted_mp4 = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&mp4),
            "--codec",
            "opus",
        ],
    );
    assert_eq!(converted_mp4["output_format"], "opus-mp4");
    assert_eq!(converted_mp4["codec"], "opus");
    assert_eq!(converted_mp4["quality"], 80);
    assert_eq!(converted_mp4["bits_per_sample"], 16);
    let mp4_bytes = std::fs::read(&mp4).expect("read opus mp4");
    assert_eq!(&mp4_bytes[8..12], b"isom");
    assert_eq!(&mp4_bytes[16..20], b"isom");
    assert_eq!(&mp4_bytes[20..24], b"mp41");
    assert!(mp4_bytes.windows(4).any(|window| window == b"Opus"));
    assert!(mp4_bytes.windows(4).any(|window| window == b"dOps"));
    assert!(mp4_bytes.windows(4).any(|window| window == b"moov"));
    assert!(mp4_bytes.windows(4).any(|window| window == b"mdat"));

    let probed = ok(&session, &["codec", "probe", &path_str(&m4a)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["has_video"], false);
    assert_eq!(info["audio_codec"], "opus");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert!(info["audio_bits_per_sample"].is_null());
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);
    assert_eq!(info["duration_ms"], 250);
    assert!(info["audio_profile"].is_null());
    assert!(info["video_codec"].is_null());
    let probed_mp4 = ok(&session, &["codec", "probe", &path_str(&mp4)]);
    assert_eq!(probed_mp4["info"]["audio_codec"], "opus");
    assert!(probed_mp4["info"]["audio_bits_per_sample"].is_null());
    assert_eq!(probed_mp4["info"]["audio_sample_frames"], 12_000);

    // codec convert Opus-in-MP4/M4A -> WAV preserves exact frame count.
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
    assert_eq!(decoded["input_format"], "opus-m4a");
    assert_eq!(decoded["output_format"], "wav");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["bits_per_sample"], 16);
    assert_eq!(decoded["frames"], 12_000);
    let roundtrip =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_wav).unwrap()).unwrap();
    assert_eq!(roundtrip.samples().len(), original.samples().len());
    assert_eq!(roundtrip.sample_rate(), 48_000);
    assert!(mean_abs_error(&roundtrip, &original) < 3_000.0);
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
    assert_eq!(decoded_mp4_payload["input_format"], "opus-mp4");
    assert_eq!(decoded_mp4_payload["output_format"], "wav");
    assert_eq!(decoded_mp4_payload["frames"], 12_000);
    let roundtrip_mp4 =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_from_mp4).unwrap()).unwrap();
    assert_eq!(roundtrip_mp4.samples().len(), original.samples().len());

    // Convert between .m4a and .mp4 Opus targets.
    let remuxed_mp4 = root.join("remuxed.mp4");
    let remuxed = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&m4a),
            &path_str(&remuxed_mp4),
            "--codec",
            "opus",
        ],
    );
    assert_eq!(remuxed["input_format"], "opus-m4a");
    assert_eq!(remuxed["output_format"], "opus-mp4");
    assert_eq!(remuxed["codec"], "opus");
    assert_eq!(remuxed["frames"], 12_000);
    assert!(std::fs::read(&remuxed_mp4).unwrap().windows(4).any(|window| window == b"Opus"));

    // Mono boundary frame counts survive encode/decode exactly.
    let mono_wav = root.join("mono.wav");
    write_tone_wav(&mono_wav, 48_000, 1, 900);
    let mono_m4a = root.join("mono.m4a");
    let mono_encoded = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&mono_wav),
            &path_str(&mono_m4a),
            "--codec",
            "opus",
        ],
    );
    assert_eq!(mono_encoded["channels"], 1);
    assert_eq!(mono_encoded["frames"], 900);
    let mono_probe = ok(&session, &["codec", "probe", &path_str(&mono_m4a)]);
    assert_eq!(mono_probe["info"]["audio_channels"], 1);
    assert_eq!(mono_probe["info"]["audio_sample_frames"], 900);
    let mono_out = root.join("mono-out.wav");
    let mono_decoded = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&mono_m4a),
            &path_str(&mono_out),
        ],
    );
    assert_eq!(mono_decoded["frames"], 900);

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
            "aac",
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
            "opus",
            "--bitrate",
            "64",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-bitrate.m4a").exists());
    for bad_quality in ["0", "101"] {
        err(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&wav),
                &path_str(&root.join(format!("bad-quality-{bad_quality}.m4a"))),
                "--codec",
                "opus",
                "--quality",
                bad_quality,
            ],
            "invalid_argument",
        );
        assert!(!root.join(format!("bad-quality-{bad_quality}.m4a")).exists());
    }
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-target.wav")),
            "--codec",
            "opus",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-target.wav").exists());
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("bad-flac-quality.m4a")),
            "--codec",
            "flac",
            "--quality",
            "50",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-flac-quality.m4a").exists());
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

    // codec capabilities entry and --codec/quality metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let opus_mp4 = formats
        .iter()
        .find(|entry| entry["name"] == "opus-mp4")
        .expect("opus-mp4 format capability");
    assert_eq!(opus_mp4["container_format"], "mp4");
    assert_eq!(opus_mp4["kind"], "audio");
    assert_eq!(opus_mp4["encode"], true);
    assert_eq!(opus_mp4["decode"], true);
    assert_eq!(opus_mp4["extensions"], json!(["m4a", "mp4"]));
    assert_eq!(opus_mp4["limits"]["sample_rate"], "48000");
    assert_eq!(opus_mp4["limits"]["channels"], "1..=8");
    assert_eq!(opus_mp4["limits"]["max_bytes"], 268_435_456u64);
    assert_eq!(opus_mp4["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(opus_mp4["limits"]["max_samples"], 1_000_000u64);
    assert_eq!(opus_mp4["limits"]["quality"], "0..=100 (CLI 1..=100)");
    let notes = opus_mp4["notes"].as_str().expect("opus-mp4 notes");
    assert!(notes.contains("Opus-in-ISO-BMFF"));
    assert!(notes.contains("dOps"));
    assert!(notes.contains("OpusSpecificBox"));
    assert!(notes.contains("one 20 ms Opus packet per MP4 sample"));
    assert!(notes.contains("no video track"));
    assert!(notes.contains("audio_codec opus"));
    let av1 = formats
        .iter()
        .find(|entry| entry["name"] == "av1-ivf" || entry["name"] == "av1-mp4")
        .expect("av1 format capability");
    let av1_notes = av1["notes"].as_str().unwrap_or("");
    assert!(!av1_notes.contains("Opus-in-MP4 is not implemented"));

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
    let codec_flag = flag(convert_command, "codec");
    assert_eq!(
        codec_flag["possible_values"],
        json!(["opus", "vorbis", "flac", "alac"])
    );
    let convert_help = codec_flag["help"].as_str().unwrap_or("");
    assert!(convert_help.contains("FLAC-in-MP4"));
    assert!(convert_help.contains("ALAC-in-MP4"));
    assert!(convert_help.contains("Opus-in-MP4"));
    let quality_flag = flag(convert_command, "quality");
    let quality_help = quality_flag["help"].as_str().unwrap_or("");
    assert!(quality_help.contains("Opus-in-MP4"));
    let output_flag = flag(convert_command, "output");
    let output_help = output_flag["help"].as_str().unwrap_or("");
    assert!(output_help.contains("Opus-in-MP4"));
}

#[test]
fn audio_analyze_master_and_timeline_accept_opus_mp4() {
    let session = TestSession::new("m35-opus-m4a-audio");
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
            "opus",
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
            "opus",
        ],
    );

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&m4a)]);
    assert_eq!(analyzed["format"], "opus-mp4");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 12_000);
    let analyzed_mp4 = ok(&session, &["audio", "analyze", &path_str(&mp4)]);
    assert_eq!(analyzed_mp4["format"], "opus-mp4");
    assert_eq!(analyzed_mp4["channels"], 2);
    assert_eq!(analyzed_mp4["analysis"]["frames"], 12_000);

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

    create_project(&session, "OpusMp4Audio");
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
            "opus_m4a",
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
            "opus_mp4",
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
            "opus_m4a",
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
            "opus_mp4",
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
        "Opus-in-MP4 timeline audio must decode: {warnings:?}"
    );
}

#[test]
fn opus_changes_preserve_ogg_opus_flac_mp4_and_plain_heaac_m4a() {
    let session = TestSession::new("m35-opus-m4a-regressions");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 12_000);
    let original = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav).unwrap()).unwrap();

    // Ogg Opus conversion still works.
    let ogg = root.join("tone.ogg");
    let ogg_converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&ogg),
            "--quality",
            "65",
        ],
    );
    assert_eq!(ogg_converted["output_format"], "ogg-opus");
    assert_eq!(ogg_converted["quality"], 65);
    let ogg_wav = root.join("ogg-out.wav");
    let ogg_decoded = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&ogg),
            &path_str(&ogg_wav),
        ],
    );
    assert_eq!(ogg_decoded["input_format"], "ogg-opus");
    assert_eq!(ogg_decoded["frames"], 12_000);

    // FLAC-in-M4A with --codec flac remains available and lossless.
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
