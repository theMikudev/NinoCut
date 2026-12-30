//! M35 CLI integration coverage: raw AC-3 / E-AC-3 decode-only v1 —
//! codec probe/convert/frames, audio analyze/master, capabilities, and asset
//! import/validation/timeline audio.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

const AC3: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/tone.ac3");
const EAC3: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/tone.ec3");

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

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn write_fixtures(root: &Path) -> (PathBuf, PathBuf) {
    let ac3 = root.join("tone.ac3");
    let ec3 = root.join("tone.ec3");
    std::fs::write(&ac3, AC3).unwrap();
    std::fs::write(&ec3, EAC3).unwrap();
    (ac3, ec3)
}

#[test]
fn codec_ac3_eac3_probe_convert_analyze_master_and_frames_rejection() {
    let session = TestSession::new("m35-ac3-codec");
    let root = session.root.clone();
    let (ac3_path, ec3_path) = write_fixtures(&root);

    // codec probe reports raw AC-3 / E-AC-3 metadata.
    let probed = ok(&session, &["codec", "probe", &path_str(&ac3_path)]);
    assert_eq!(probed["format"], "ac3");
    assert_eq!(probed["info"]["container"], "ac3");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "ac3");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_frames"], 6_144);
    assert_eq!(probed["info"]["audio_duration_ms"], 128);
    assert_eq!(probed["info"]["duration_ms"], 128);

    let probed = ok(&session, &["codec", "probe", &path_str(&ec3_path)]);
    assert_eq!(probed["format"], "eac3");
    assert_eq!(probed["info"]["container"], "eac3");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "eac3");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_frames"], 6_144);
    assert_eq!(probed["info"]["audio_duration_ms"], 128);

    // codec convert decodes raw AC-3/E-AC-3 into WAV/FLAC/AIFF/CAF targets.
    for (input, input_format, expected_audio) in [
        (&ac3_path, "ac3", ninocut_codec::decode_ac3(AC3).unwrap()),
        (&ec3_path, "eac3", ninocut_codec::decode_eac3(EAC3).unwrap()),
    ] {
        let stem = if input_format == "ac3" { "from_ac3" } else { "from_eac3" };
        for (target, target_format) in [
            ("wav", "wav"),
            ("flac", "flac"),
            ("aiff", "aiff"),
            ("caf", "caf"),
        ] {
            let output_path = root.join(format!("{stem}.{target}"));
            let converted = ok(
                &session,
                &[
                    "codec",
                    "convert",
                    &path_str(input),
                    &path_str(&output_path),
                ],
            );
            assert_eq!(converted["kind"], "audio");
            assert_eq!(converted["input_format"], input_format);
            assert_eq!(converted["output_format"], target_format);
            assert_eq!(converted["sample_rate"], 48_000);
            assert_eq!(converted["channels"], 2);
            assert_eq!(converted["frames"], 6_144);
            assert!(converted["bytes"].as_u64().unwrap() > 0);
            let bytes = std::fs::read(&output_path).expect("converted output exists");
            if target == "wav" {
                let decoded = ninocut_codec::decode_wav_pcm16(&bytes).unwrap();
                assert_eq!(decoded.sample_rate(), 48_000);
                assert_eq!(decoded.channels(), 2);
                assert_eq!(
                    decoded.samples(),
                    expected_audio.samples(),
                    "CLI WAV output must preserve decoded {input_format} samples"
                );
            }
            let probed = ok(&session, &["codec", "probe", &path_str(&output_path)]);
            assert_eq!(probed["format"], target_format);
            assert_eq!(probed["info"]["container"], target_format);
            assert_eq!(probed["info"]["has_audio"], true);
            assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
            assert_eq!(probed["info"]["audio_channels"], 2);
        }
    }

    // .ac3 / .ec3 are decode-only and rejected as codec convert targets.
    let wav_source = root.join("from_ac3.wav");
    for extension in ["ac3", "ec3"] {
        let rejected = root.join(format!("rejected.{extension}"));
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
        assert!(!rejected.exists(), "rejected .{extension} output must not exist");
    }

    // audio analyze decodes both raw formats.
    for (input, format) in [(&ac3_path, "ac3"), (&ec3_path, "eac3")] {
        let analyzed = ok(&session, &["audio", "analyze", &path_str(input)]);
        assert_eq!(analyzed["format"], format);
        assert_eq!(analyzed["sample_rate"], 48_000);
        assert_eq!(analyzed["channels"], 2);
        assert_eq!(analyzed["analysis"]["frames"], 6_144);
        assert_eq!(analyzed["analysis"]["sample_rate"], 48_000);
        assert_eq!(analyzed["analysis"]["channels"], 2);
    }

    // audio master accepts raw AC-3 input.
    let mastered = root.join("mastered.wav");
    let mastered_result = ok(
        &session,
        &[
            "audio",
            "master",
            &path_str(&ac3_path),
            &path_str(&mastered),
        ],
    );
    assert_eq!(mastered_result["sample_rate"], 48_000);
    assert_eq!(mastered_result["channels"], 2);
    assert_eq!(mastered_result["frames"], 6_144);
    assert!(std::fs::read(&mastered).unwrap().starts_with(b"RIFF"));

    // codec frames rejects AC-3/E-AC-3 as audio-only.
    for input in [&ac3_path, &ec3_path] {
        let frames_out = root.join("frames-out");
        let failure = err(
            &session,
            &[
                "codec",
                "frames",
                &path_str(input),
                &path_str(&frames_out),
            ],
            "invalid_argument",
        );
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(message.contains("audio-only"), "{failure}");
        assert!(!frames_out.exists(), "audio-only frames output must not be created");
    }

    // Malformed/truncated AC-3/E-AC-3 inputs fail typed without output.
    for (name, bytes) in [("truncated.ac3", &AC3[..AC3.len() - 1]), ("truncated.ec3", &EAC3[..EAC3.len() - 1])] {
        let bad = root.join(name);
        std::fs::write(&bad, bytes).unwrap();
        let out = root.join(format!("{name}.wav"));
        let failure = err(
            &session,
            &["codec", "convert", &path_str(&bad), &path_str(&out)],
            "invalid_argument",
        );
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(message.contains("truncated"), "{failure}");
        assert!(!out.exists(), "malformed input must not create output");
    }
}

#[test]
fn codec_ac3_eac3_assets_timeline_and_capabilities() {
    let session = TestSession::new("m35-ac3-assets");
    let root = session.root.clone();
    let created = ok(&session, &["project", "create", "M35"]);
    let _project = PathBuf::from(created["project"].as_str().unwrap());
    let (ac3_path, ec3_path) = write_fixtures(&root);

    // Editor asset imports map .ac3/.ec3 to audio_ac3/audio_eac3.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&ac3_path),
            "--id",
            "tone_ac3",
            "--filename",
            "tone.ac3",
        ],
    );
    assert_eq!(imported["kind"], "audio_ac3");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&ec3_path),
            "--id",
            "tone_ec3",
            "--filename",
            "tone.ec3",
        ],
    );
    assert_eq!(imported["kind"], "audio_eac3");

    // Timeline audio mixing decodes both raw formats cleanly.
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
            "ac3clip",
            "--kind",
            "audio",
            "--asset",
            "tone_ac3",
            "--start",
            "0",
            "--duration",
            "0.1",
        ],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "audio",
            "--id",
            "ec3clip",
            "--kind",
            "audio",
            "--asset",
            "tone_ec3",
            "--start",
            "0.1",
            "--duration",
            "0.1",
        ],
    );
    let audio_report = ok(&session, &["timeline", "audio"]);
    assert_eq!(audio_report["clip_count"], 2);
    assert!(audio_report["missing_assets"].as_array().unwrap().is_empty());
    assert!(audio_report["mix"].is_object());
    let audio_warnings = audio_report["warnings"].as_array().unwrap();
    assert!(
        !audio_warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "AC-3/E-AC-3 timeline audio must decode: {audio_warnings:?}"
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "AC-3/E-AC-3 asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "AC-3/E-AC-3 assets must validate cleanly: {diagnostics:?}"
    );

    // Capabilities advertise decode-only AC-3/E-AC-3 with exact limits.
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let formats = caps["data"]["formats"].as_array().unwrap();
    let ac3 = formats
        .iter()
        .find(|entry| entry["name"] == "ac3")
        .unwrap_or_else(|| panic!("missing ac3 capability: {formats:?}"));
    assert_eq!(ac3["container_format"], "ac3");
    assert_eq!(ac3["kind"], "audio");
    assert_eq!(ac3["extensions"], json!(["ac3"]));
    assert_eq!(ac3["encode"], false);
    assert_eq!(ac3["decode"], true);
    assert_eq!(ac3["limits"]["max_coded_bytes"], 268_435_456u64);
    assert_eq!(ac3["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(ac3["limits"]["max_frames"], 1_000_000u64);
    assert_eq!(ac3["limits"]["channels"], "1..=6 (mono through 5.1)");
    assert_eq!(ac3["limits"]["bsid"], "8..=10");
    assert!(
        ac3["notes"]
            .as_str()
            .is_some_and(|notes| notes.contains("Decode-only") && notes.contains("filmcraft-ac3 0.9.0")),
        "{ac3}"
    );

    let eac3 = formats
        .iter()
        .find(|entry| entry["name"] == "eac3")
        .unwrap_or_else(|| panic!("missing eac3 capability: {formats:?}"));
    assert_eq!(eac3["container_format"], "eac3");
    assert_eq!(eac3["kind"], "audio");
    assert_eq!(eac3["extensions"], json!(["ec3"]));
    assert_eq!(eac3["encode"], false);
    assert_eq!(eac3["decode"], true);
    assert_eq!(eac3["limits"]["max_coded_bytes"], 268_435_456u64);
    assert_eq!(eac3["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(eac3["limits"]["max_frames"], 1_000_000u64);
    assert_eq!(eac3["limits"]["channels"], "1..=6 (mono through 5.1)");
    assert_eq!(eac3["limits"]["bsid"], "11..=16");
    assert_eq!(eac3["limits"]["blocks"], json!([1, 2, 3, 6]));
    assert!(
        eac3["notes"]
            .as_str()
            .is_some_and(|notes| notes.contains("Decode-only") && notes.contains("filmcraft-ac3 0.9.0")),
        "{eac3}"
    );
}
