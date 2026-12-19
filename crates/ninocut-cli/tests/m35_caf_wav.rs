//! M35 CLI integration coverage: CAF audio and extended WAV (IEEE float,
//! WAVE_FORMAT_EXTENSIBLE, RF64/ds64) probing, conversion, analysis,
//! mastering, audio-effect input, assets, timeline audio, and capabilities.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_plugin_builder::builder::{build, BuildRequest};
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
        "command failed: {args:?}\nstdout: {}\nstderr: {}\n{value}",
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

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn write_tone_wav(path: &Path) -> ninocut_codec::AudioBuffer {
    let frames = 4_800usize;
    let channels = 2u16;
    let samples: Vec<i16> = (0..frames * usize::from(channels))
        .map(|index| {
            let phase = index as f32 * 0.05;
            (phase.sin() * 9_000.0) as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(48_000, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(
        path,
        ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"),
    )
    .expect("write wav");
    audio
}

fn tone_extended(tone: &ninocut_codec::AudioBuffer) -> ninocut_codec::FlacAudio {
    ninocut_codec::FlacAudio {
        sample_rate: tone.sample_rate(),
        channels: tone.channels(),
        bits_per_sample: 16,
        samples_interleaved_i32: tone.samples().iter().map(|s| i32::from(*s)).collect(),
    }
}

fn int_bytes_le(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn wav_fmt_plain_pcm16(channels: u16, sample_rate: u32) -> Vec<u8> {
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = channels * 2;
    let mut fmt = Vec::with_capacity(16);
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    fmt
}

fn wav_fmt_extensible_pcm16(channels: u16, sample_rate: u32, mask: u32) -> Vec<u8> {
    let byte_rate = sample_rate * u32::from(channels) * 2;
    let block_align = channels * 2;
    let mut fmt = Vec::with_capacity(40);
    fmt.extend_from_slice(&0xFFFEu16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&sample_rate.to_le_bytes());
    fmt.extend_from_slice(&byte_rate.to_le_bytes());
    fmt.extend_from_slice(&block_align.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    fmt.extend_from_slice(&22u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    fmt.extend_from_slice(&mask.to_le_bytes());
    fmt.extend_from_slice(&[
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
        0x71,
    ]);
    fmt
}

fn plain_wav(fmt: &[u8], data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    body.extend_from_slice(fmt);
    if fmt.len() & 1 == 1 {
        body.push(0);
    }
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(data);
    if data.len() & 1 == 1 {
        body.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn rf64_wav(fmt: &[u8], data: &[u8]) -> Vec<u8> {
    let ds64_body_len = 28usize;
    let pad = data.len() & 1;
    let total = 12 + 8 + ds64_body_len + 8 + fmt.len() + 8 + data.len() + pad;
    let riff_size = (total - 8) as u64;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"RF64");
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"ds64");
    out.extend_from_slice(&(ds64_body_len as u32).to_le_bytes());
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    out.extend_from_slice(fmt);
    if fmt.len() & 1 == 1 {
        out.push(0);
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&u32::MAX.to_le_bytes());
    out.extend_from_slice(data);
    if pad == 1 {
        out.push(0);
    }
    out
}

fn install_audio_gain_plugin(session: &TestSession, plugin_root: &Path, root: &Path) {
    let source = root.join("plugin-sources").join("gain");
    std::fs::create_dir_all(&source).expect("create plugin source");
    let manifest = json!({
        "schema": "ninocut.plugin/v3",
        "id": "com.example.audiogain",
        "name": "Audio Gain",
        "type": "effect",
        "description": "Multiplies interleaved f32 audio samples.",
        "author": "NinoCut tests",
        "license": "MIT",
        "effect": {
            "name": "Audio Gain",
            "media": "audio",
            "params": [
                { "name": "gain", "type": "float", "default": 0.5, "min": 0.0, "max": 4.0 }
            ]
        }
    });
    std::fs::write(
        source.join("marketplace.json"),
        serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
    )
    .expect("write manifest");
    std::fs::write(source.join("README.md"), "# Test audio plugin\n").expect("write readme");
    std::fs::write(
        source.join("effect.ncut"),
        "audio {\n  out = out * param(\"gain\");\n}\n",
    )
    .expect("write effect source");
    build(&BuildRequest {
        dir: source.clone(),
        out: None,
        check: false,
    })
    .expect("build audio plugin");
    let source_arg = path_str(&source);
    let output = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", plugin_root)
        .args([
            "plugin",
            "install",
            &source_arg,
            "--version",
            "1.0.0",
            "--json",
        ])
        .output()
        .expect("install audio plugin");
    let value = common::json(&output);
    assert!(
        output.status.success() && value["ok"] == true,
        "plugin install failed: {value}"
    );
}

#[test]
fn codec_caf_probe_convert_analyze_master_and_effect() {
    let session = TestSession::new("m35-caf");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    let tone = write_tone_wav(&wav);

    // WAV -> CAF (PCM16) via codec convert.
    let caf = root.join("tone.caf");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav), &path_str(&caf)],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "caf");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["frames"], 4_800);
    assert_eq!(converted["bits_per_sample"], 16);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let caf_bytes = std::fs::read(&caf).unwrap();
    assert!(caf_bytes.starts_with(b"caff"));
    let decoded = ninocut_codec::decode_caf_pcm_extended(&caf_bytes).unwrap();
    assert_eq!(
        decoded.samples_interleaved_i32,
        tone.samples().iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );
    let probed = ok(&session, &["codec", "probe", &path_str(&caf)]);
    assert_eq!(probed["format"], "caf");
    assert_eq!(probed["info"]["container"], "caf");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 100);

    // CAF -> WAV round trip stays canonical PCM16.
    let back_wav = root.join("back.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&caf), &path_str(&back_wav)],
    );
    assert_eq!(converted["input_format"], "caf");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["bits_per_sample"], 16);
    let roundtrip = ninocut_codec::decode_wav_pcm16(&std::fs::read(&back_wav).unwrap()).unwrap();
    assert_eq!(roundtrip.samples(), tone.samples());

    // 24-bit extended WAV -> 24-bit CAF preserves samples; CAF -> WAV targets PCM16.
    let samples24: Vec<i32> = (0..640i64)
        .map(|index| ((index * 20_000 - 3_000_000) % 8_000_000) as i32)
        .collect();
    let audio24 = ninocut_codec::FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 24,
        samples_interleaved_i32: samples24.clone(),
    };
    let wav24 = root.join("tone24.wav");
    std::fs::write(
        &wav24,
        ninocut_codec::encode_wav_pcm_extended(&audio24).unwrap(),
    )
    .unwrap();
    let caf24 = root.join("tone24.caf");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav24), &path_str(&caf24)],
    );
    assert_eq!(converted["output_format"], "caf");
    assert_eq!(converted["bits_per_sample"], 24);
    assert_eq!(converted["frames"], 320);
    let decoded24 =
        ninocut_codec::decode_caf_pcm_extended(&std::fs::read(&caf24).unwrap()).unwrap();
    assert_eq!(decoded24.bits_per_sample, 24);
    assert_eq!(decoded24.samples_interleaved_i32, samples24);
    let wav24_back = root.join("tone24-back.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&caf24), &path_str(&wav24_back)],
    );
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(converted["frames"], 320);
    let _ = ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav24_back).unwrap()).unwrap();

    // Float32 CAF fixture: probe reports float, analyze/master decode it.
    let float_caf = root.join("tone-float.caf");
    std::fs::write(
        &float_caf,
        ninocut_codec::encode_caf_float32(&tone_extended(&tone)).unwrap(),
    )
    .unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&float_caf)]);
    assert_eq!(probed["format"], "caf");
    assert_eq!(probed["info"]["audio_codec"], "float");
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&float_caf)]);
    assert_eq!(analyzed["format"], "caf");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 4_800);
    let mastered = root.join("mastered.wav");
    let mastered_result = ok(
        &session,
        &[
            "audio",
            "master",
            &path_str(&float_caf),
            &path_str(&mastered),
        ],
    );
    assert_eq!(mastered_result["sample_rate"], 48_000);
    assert_eq!(mastered_result["channels"], 2);
    assert_eq!(mastered_result["frames"], 4_800);
    assert!(std::fs::read(&mastered).unwrap().starts_with(b"RIFF"));

    // Audio effect input decoding from CAF.
    let plugin_root = root.join("plugins");
    install_audio_gain_plugin(&session, &plugin_root, &root);
    let effect_out = root.join("effect.wav");
    let output = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
        .args([
            "audio",
            "effect",
            &path_str(&float_caf),
            &path_str(&effect_out),
            "--plugin",
            "com.example.audiogain",
            "--effect-params",
            "{\"gain\":0.5}",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run audio effect");
    let value = parse(&output);
    assert!(
        output.status.success() && value["ok"] == true,
        "audio effect failed: {value}"
    );
    assert_eq!(value["data"]["media"], "audio");
    assert_eq!(value["data"]["format"], "caf");
    assert_eq!(value["data"]["sample_rate"], 48_000);
    assert_eq!(value["data"]["channels"], 2);
    assert_eq!(value["data"]["frames"], 4_800);
    assert!(std::fs::read(&effect_out).unwrap().starts_with(b"RIFF"));

    // Malformed CAF fails typed without creating output.
    let bad = root.join("bad.caf");
    let mut malformed = caf_bytes.clone();
    malformed[4..6].copy_from_slice(&2u16.to_be_bytes());
    std::fs::write(&bad, malformed).unwrap();
    let bad_out = root.join("bad.wav");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad), &path_str(&bad_out)],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("unsupported"),
        "{failure}"
    );
    assert!(!bad_out.exists());
    let mut truncated = caf_bytes;
    truncated.pop();
    std::fs::write(&bad, truncated).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad), &path_str(&bad_out)],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("decode"),
        "{failure}"
    );
    assert!(!bad_out.exists());
}

#[test]
fn codec_wav_float_extensible_rf64_assets_timeline_and_capabilities() {
    let session = TestSession::new("m35-wav-ext");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    let tone = write_tone_wav(&wav);
    let tone_ext = tone_extended(&tone);

    // Float32 WAV probe/analyze/convert roundtrip back to PCM16.
    let float_wav = root.join("tone-float.wav");
    std::fs::write(
        &float_wav,
        ninocut_codec::encode_wav_float32(&tone_ext).unwrap(),
    )
    .unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&float_wav)]);
    assert_eq!(probed["format"], "wav");
    assert_eq!(probed["info"]["container"], "wav");
    assert_eq!(probed["info"]["audio_codec"], "float");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 100);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&float_wav)]);
    assert_eq!(analyzed["format"], "wav");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 4_800);
    let back = root.join("float-back.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&float_wav), &path_str(&back)],
    );
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["bits_per_sample"], 16);
    let roundtrip = ninocut_codec::decode_wav_pcm16(&std::fs::read(&back).unwrap()).unwrap();
    assert_eq!(roundtrip.samples(), tone.samples());

    // WAVE_FORMAT_EXTENSIBLE PCM16 fixture.
    let data = int_bytes_le(tone.samples());
    let ext_wav = root.join("tone-ext.wav");
    let ext_bytes = plain_wav(
        &wav_fmt_extensible_pcm16(2, 48_000, 0x3),
        &data,
    );
    std::fs::write(&ext_wav, &ext_bytes).unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&ext_wav)]);
    assert_eq!(probed["format"], "wav");
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&ext_wav)]);
    assert_eq!(analyzed["format"], "wav");
    assert_eq!(analyzed["analysis"]["frames"], 4_800);
    let ext_caf = root.join("tone-ext.caf");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&ext_wav), &path_str(&ext_caf)],
    );
    assert_eq!(converted["output_format"], "caf");
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(
        ninocut_codec::decode_caf_pcm_extended(&std::fs::read(&ext_caf).unwrap())
            .unwrap()
            .samples_interleaved_i32,
        tone.samples().iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );

    // RF64/ds64 PCM16 fixture.
    let rf64_wav_path = root.join("tone-rf64.wav");
    let rf64_bytes = rf64_wav(&wav_fmt_plain_pcm16(2, 48_000), &data);
    std::fs::write(&rf64_wav_path, &rf64_bytes).unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&rf64_wav_path)]);
    assert_eq!(probed["format"], "wav");
    assert_eq!(probed["info"]["container"], "wav");
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 100);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&rf64_wav_path)]);
    assert_eq!(analyzed["format"], "wav");
    assert_eq!(analyzed["analysis"]["frames"], 4_800);
    let rf64_caf = root.join("tone-rf64.caf");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rf64_wav_path),
            &path_str(&rf64_caf),
        ],
    );
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "caf");
    assert_eq!(converted["frames"], 4_800);
    assert_eq!(
        ninocut_codec::decode_caf_pcm_extended(&std::fs::read(&rf64_caf).unwrap())
            .unwrap()
            .samples_interleaved_i32,
        tone.samples().iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );

    // Malformed/truncated RF64 and non-finite float WAV fail typed with no output.
    let bad_rf64 = root.join("bad-rf64.wav");
    let mut truncated_rf64 = rf64_bytes;
    truncated_rf64.pop();
    std::fs::write(&bad_rf64, truncated_rf64).unwrap();
    let bad_caf = root.join("bad-rf64.caf");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&bad_rf64),
            &path_str(&bad_caf),
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("decode"),
        "{failure}"
    );
    assert!(!bad_caf.exists());

    let bad_float = root.join("bad-float.wav");
    let mut nan_float =
        ninocut_codec::encode_wav_float32(&tone_ext).unwrap();
    nan_float[44..48].copy_from_slice(&f32::NAN.to_le_bytes());
    std::fs::write(&bad_float, nan_float).unwrap();
    let failure = err(
        &session,
        &["audio", "analyze", &path_str(&bad_float)],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("decode"),
        "{failure}"
    );

    // Project asset import, validation, and timeline audio for CAF/WAV float/RF64.
    let created = ok(&session, &["project", "create", "M35"]);
    let _project = PathBuf::from(created["project"].as_str().unwrap());
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "8",
            "--height",
            "8",
            "--fps",
            "30",
        ],
    );
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&ext_caf),
            "--id",
            "tone_caf",
            "--filename",
            "tone.caf",
        ],
    );
    assert_eq!(imported["kind"], "audio_caf");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&rf64_wav_path),
            "--id",
            "tone_rf64",
            "--filename",
            "tone-rf64.wav",
        ],
    );
    assert_eq!(imported["kind"], "audio_wav");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&float_wav),
            "--id",
            "tone_float",
            "--filename",
            "tone-float.wav",
        ],
    );
    assert_eq!(imported["kind"], "audio_wav");

    ok(&session, &["timeline", "create", "--duration", "0.2"]);
    ok(
        &session,
        &["timeline", "track", "add", "--id", "audio", "--kind", "audio"],
    );
    for (clip_id, asset, start, duration) in [
        ("cafclip", "tone_caf", "0", "0.05"),
        ("rf64clip", "tone_rf64", "0.05", "0.05"),
        ("floatclip", "tone_float", "0.1", "0.05"),
    ] {
        ok(
            &session,
            &[
                "timeline",
                "clip",
                "add",
                "audio",
                "--id",
                clip_id,
                "--kind",
                "audio",
                "--asset",
                asset,
                "--start",
                start,
                "--duration",
                duration,
            ],
        );
    }
    let audio_report = ok(&session, &["timeline", "audio"]);
    assert_eq!(audio_report["clip_count"], 3);
    assert!(audio_report["missing_assets"].as_array().unwrap().is_empty());
    assert!(audio_report["mix"].is_object());
    let audio_warnings = audio_report["warnings"].as_array().unwrap();
    assert!(
        !audio_warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "CAF/WAV float/RF64 timeline audio must decode: {audio_warnings:?}"
    );
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "CAF asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "CAF/WAV assets must validate cleanly: {diagnostics:?}"
    );

    // Capabilities advertise CAF and WAV float/RF64 notes and limits.
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let formats = caps["data"]["formats"].as_array().unwrap();
    let caf = formats
        .iter()
        .find(|entry| entry["name"] == "caf")
        .unwrap_or_else(|| panic!("missing capability format caf"));
    assert_eq!(caf["container_format"], "caf");
    assert_eq!(caf["kind"], "audio");
    assert_eq!(caf["extensions"], json!(["caf"]));
    assert_eq!(caf["encode"], true);
    assert_eq!(caf["decode"], true);
    assert_eq!(caf["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(caf["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(caf["limits"]["max_output_bytes"], 268_435_456u64);
    let wav_entry = formats
        .iter()
        .find(|entry| entry["name"] == "pcm16-wav")
        .unwrap_or_else(|| panic!("missing capability format pcm16-wav"));
    assert_eq!(wav_entry["container_format"], "wav");
    assert_eq!(wav_entry["encode"], true);
    assert_eq!(wav_entry["decode"], true);
    assert!(
        wav_entry["notes"]
            .as_str()
            .unwrap()
            .contains("RF64"),
        "{wav_entry}"
    );
    assert!(
        wav_entry["notes"]
            .as_str()
            .unwrap()
            .contains("WAVE_FORMAT_EXTENSIBLE"),
        "{wav_entry}"
    );
    assert_eq!(wav_entry["limits"]["max_input_bytes"], 268_435_456u64);
}
