//! M35 CLI integration coverage: raw WavPack (.wv) decode-only lossless v1 —
//! codec probe/convert/frames, audio analyze/master/effect, capabilities, and
//! asset import/validation/timeline audio.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_plugin_builder::builder::{build, BuildRequest};
use serde_json::{json, Value};

const INT16_MONO: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/int16_mono.wv");
const INT16_STEREO: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/int16_stereo.wv");
const HYBRID_LOSSY: &[u8] =
    include_bytes!("../../ninocut-codec/tests/fixtures/hybrid_lossy_int16_stereo.wv");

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

fn write_fixtures(root: &Path) -> (PathBuf, PathBuf) {
    let mono = root.join("int16_mono.wv");
    let stereo = root.join("int16_stereo.wv");
    std::fs::write(&mono, INT16_MONO).unwrap();
    std::fs::write(&stereo, INT16_STEREO).unwrap();
    (mono, stereo)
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
fn codec_wavpack_probe_convert_analyze_master_effect_and_frames_rejection() {
    let session = TestSession::new("m35-wavpack-codec");
    let root = session.root.clone();
    let (mono_path, stereo_path) = write_fixtures(&root);

    // codec probe reports raw WavPack metadata for mono and stereo fixtures.
    let probed = ok(&session, &["codec", "probe", &path_str(&mono_path)]);
    assert_eq!(probed["format"], "wavpack");
    assert_eq!(probed["info"]["container"], "wavpack");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "wavpack");
    assert_eq!(probed["info"]["audio_sample_rate"], 44_100);
    assert_eq!(probed["info"]["audio_channels"], 1);
    assert_eq!(probed["info"]["audio_bits_per_sample"], 16);
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 108);
    assert_eq!(probed["info"]["duration_ms"], 108);

    let probed = ok(&session, &["codec", "probe", &path_str(&stereo_path)]);
    assert_eq!(probed["format"], "wavpack");
    assert_eq!(probed["info"]["container"], "wavpack");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "wavpack");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_bits_per_sample"], 16);
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 100);
    assert_eq!(probed["info"]["duration_ms"], 100);

    // codec convert decodes raw WavPack into every raw-audio target.
    let expected_audio = ninocut_codec::decode_wavpack(INT16_STEREO).unwrap();
    let targets: [(&str, &str, &str, bool, Option<&str>, Option<&str>); 9] = [
        ("wav", "wav", "wav", true, None, None),
        ("flac", "flac", "flac", true, None, None),
        ("aiff", "aiff", "aiff", true, None, None),
        ("aifc", "aifc", "aifc", true, None, None),
        ("caf", "caf", "caf", true, None, None),
        ("mp3", "mp3", "mp3", false, None, Some("mp3")),
        ("ogg", "ogg-opus", "ogg", false, None, Some("opus")),
        ("aac", "aac-he", "aac-adts", false, None, Some("aac")),
        ("m4a", "m4a", "mp4", false, Some("heaac_v1"), Some("aac")),
    ];
    for (extension, output_format, probe_format, lossless, audio_profile, audio_codec) in targets {
        let output_path = root.join(format!("from_wv.{extension}"));
        let converted = ok(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&stereo_path),
                &path_str(&output_path),
            ],
        );
        assert_eq!(converted["kind"], "audio");
        assert_eq!(converted["input_format"], "wavpack");
        assert_eq!(converted["output_format"], output_format, "{extension}");
        assert_eq!(converted["sample_rate"], 48_000, "{extension}");
        assert_eq!(converted["channels"], 2, "{extension}");
        assert_eq!(converted["frames"], 4_800, "{extension}");
        assert!(converted["bytes"].as_u64().unwrap() > 0, "{extension}");
        if lossless {
            assert_eq!(converted["bits_per_sample"], 16, "{extension}");
        }
        let bytes = std::fs::read(&output_path).expect("converted output exists");
        if extension == "wav" {
            let decoded = ninocut_codec::decode_wav_pcm16(&bytes).unwrap();
            assert_eq!(decoded.sample_rate(), 48_000);
            assert_eq!(decoded.channels(), 2);
            assert_eq!(
                decoded.samples(),
                expected_audio.samples(),
                "CLI WAV output must preserve decoded WavPack samples"
            );
        }
        let probed = ok(&session, &["codec", "probe", &path_str(&output_path)]);
        assert_eq!(probed["format"], probe_format, "{extension}");
        assert_eq!(probed["info"]["has_audio"], true, "{extension}");
        assert_eq!(probed["info"]["has_video"], false, "{extension}");
        if lossless {
            assert_eq!(probed["info"]["container"], probe_format, "{extension}");
            assert_eq!(probed["info"]["audio_sample_rate"], 48_000, "{extension}");
            assert_eq!(probed["info"]["audio_channels"], 2, "{extension}");
            assert_eq!(probed["info"]["audio_sample_frames"], 4_800, "{extension}");
        } else {
            assert_eq!(probed["info"]["audio_codec"], audio_codec.unwrap(), "{extension}");
            assert_eq!(probed["info"]["audio_channels"], 2, "{extension}");
            assert!(
                probed["info"]["audio_sample_frames"].as_u64().unwrap() > 0,
                "{extension}: decoded lossy target must report frames"
            );
        }
        if let Some(profile) = audio_profile {
            assert_eq!(probed["info"]["audio_profile"], profile, "{extension}");
        }
    }

    // .wv is decode-only and rejected as a codec convert target.
    let wav_source = root.join("from_wv.wav");
    let rejected = root.join("rejected.wv");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav_source),
            &path_str(&rejected),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("decode-only"), "{failure}");
    assert!(!rejected.exists(), "rejected .wv output must not exist");

    // audio analyze decodes raw WavPack.
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&stereo_path)]);
    assert_eq!(analyzed["format"], "wavpack");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 4_800);
    assert_eq!(analyzed["analysis"]["sample_rate"], 48_000);
    assert_eq!(analyzed["analysis"]["channels"], 2);

    // audio master accepts raw WavPack input.
    let mastered = root.join("mastered.wav");
    let mastered_result = ok(
        &session,
        &["audio", "master", &path_str(&stereo_path), &path_str(&mastered)],
    );
    assert_eq!(mastered_result["sample_rate"], 48_000);
    assert_eq!(mastered_result["channels"], 2);
    assert_eq!(mastered_result["frames"], 4_800);
    assert!(std::fs::read(&mastered).unwrap().starts_with(b"RIFF"));

    // audio effect accepts raw WavPack input.
    let plugin_root = root.join("plugins");
    install_audio_gain_plugin(&session, &plugin_root, &root);
    let effect_out = root.join("effect.wav");
    let output = session
        .command()
        .env("NINOCUT_PLUGIN_ROOT", &plugin_root)
        .args([
            "audio",
            "effect",
            &path_str(&stereo_path),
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
    assert_eq!(value["data"]["format"], "wavpack");
    assert_eq!(value["data"]["sample_rate"], 48_000);
    assert_eq!(value["data"]["channels"], 2);
    assert_eq!(value["data"]["frames"], 4_800);
    assert!(std::fs::read(&effect_out).unwrap().starts_with(b"RIFF"));

    // codec frames rejects WavPack as audio-only.
    let frames_out = root.join("frames-out");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&stereo_path),
            &path_str(&frames_out),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("audio-only"), "{failure}");
    assert!(!frames_out.exists(), "audio-only frames output must not be created");

    // Malformed/truncated WavPack fails typed without output.
    let truncated_path = root.join("truncated.wv");
    std::fs::write(&truncated_path, &INT16_STEREO[..INT16_STEREO.len() - 1]).unwrap();
    let truncated_out = root.join("truncated.wav");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated_path),
            &path_str(&truncated_out),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("truncated"), "{failure}");
    assert!(!truncated_out.exists(), "malformed input must not create output");

    // Unsupported hybrid/lossy WavPack fails typed unsupported without output.
    let hybrid_path = root.join("hybrid.wv");
    std::fs::write(&hybrid_path, HYBRID_LOSSY).unwrap();
    let hybrid_out = root.join("hybrid.wav");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&hybrid_path),
            &path_str(&hybrid_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("hybrid"), "{failure}");
    assert!(!hybrid_out.exists(), "unsupported input must not create output");
}

#[test]
fn codec_wavpack_assets_timeline_and_capabilities() {
    let session = TestSession::new("m35-wavpack-assets");
    let root = session.root.clone();
    let created = ok(&session, &["project", "create", "M35"]);
    let _project = PathBuf::from(created["project"].as_str().unwrap());
    let (mono_path, stereo_path) = write_fixtures(&root);

    // Editor asset imports map .wv to audio_wavpack.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&stereo_path),
            "--id",
            "tone_wv",
            "--filename",
            "tone.wv",
        ],
    );
    assert_eq!(imported["kind"], "audio_wavpack");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&mono_path),
            "--id",
            "mono_wv",
            "--filename",
            "mono.wv",
        ],
    );
    assert_eq!(imported["kind"], "audio_wavpack");

    // Timeline audio mixing decodes raw WavPack cleanly.
    ok(&session, &["timeline", "create", "--duration", "0.3"]);
    ok(
        &session,
        &["timeline", "track", "add", "--id", "audio", "--kind", "audio"],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "audio",
            "--id",
            "wvclip",
            "--kind",
            "audio",
            "--asset",
            "tone_wv",
            "--start",
            "0",
            "--duration",
            "0.1",
        ],
    );
    let audio_report = ok(&session, &["timeline", "audio"]);
    assert_eq!(audio_report["clip_count"], 1);
    assert!(audio_report["missing_assets"].as_array().unwrap().is_empty());
    assert!(audio_report["mix"].is_object());
    let audio_warnings = audio_report["warnings"].as_array().unwrap();
    assert!(
        !audio_warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "WavPack timeline audio must decode: {audio_warnings:?}"
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "WavPack assets must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "WavPack assets must validate cleanly: {diagnostics:?}"
    );

    // Capabilities advertise decode-only WavPack with exact limits.
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let formats = caps["data"]["formats"].as_array().unwrap();
    let wavpack = formats
        .iter()
        .find(|entry| entry["name"] == "wavpack")
        .unwrap_or_else(|| panic!("missing wavpack capability: {formats:?}"));
    assert_eq!(wavpack["container_format"], "wavpack");
    assert_eq!(wavpack["kind"], "audio");
    assert_eq!(wavpack["extensions"], json!(["wv"]));
    assert_eq!(wavpack["encode"], false);
    assert_eq!(wavpack["decode"], true);
    assert_eq!(wavpack["limits"]["max_coded_bytes"], 268_435_456u64);
    assert_eq!(wavpack["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(wavpack["limits"]["max_blocks"], 1_000_000u64);
    assert_eq!(wavpack["limits"]["channels"], "mono/stereo");
    assert_eq!(wavpack["limits"]["block_versions"], "0x402..=0x410");
    assert_eq!(
        wavpack["limits"]["bit_depth"],
        "16/24/32-bit integer PCM, 32-bit float"
    );
    assert!(
        wavpack["notes"]
            .as_str()
            .is_some_and(|notes| notes.contains("Decode-only") && notes.contains("wavicle 0.1.0")),
        "{wavpack}"
    );
}
