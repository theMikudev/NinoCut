//! M35 CLI integration coverage: AIFF/AIFC PCM audio and BMP image codecs,
//! codec convert/probe/frames, audio analyze/master, capabilities, and asset
//! import/validation/timeline audio.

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
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
    audio
}

#[test]
fn codec_aiff_aifc_probe_convert_analyze_and_master() {
    let session = TestSession::new("m35-aiff");
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    let tone = write_tone_wav(&wav);

    let samples24: Vec<i32> = (0..320i64)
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

    // WAV -> AIFF (PCM16) via codec convert.
    let aiff = root.join("tone.aiff");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav), &path_str(&aiff)],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "aiff");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["frames"], 4_800);
    assert_eq!(converted["bits_per_sample"], 16);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let aiff_bytes = std::fs::read(&aiff).unwrap();
    assert!(aiff_bytes.starts_with(b"FORM"));
    assert_eq!(&aiff_bytes[8..12], b"AIFF");
    let decoded = ninocut_codec::decode_aiff_pcm_extended(&aiff_bytes).unwrap();
    assert_eq!(
        decoded.samples_interleaved_i32,
        tone.samples().iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );
    let probed = ok(&session, &["codec", "probe", &path_str(&aiff)]);
    assert_eq!(probed["format"], "aiff");
    assert_eq!(probed["info"]["container"], "aiff");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["has_video"], false);
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    assert_eq!(probed["info"]["audio_duration_ms"], 100);

    // .aif alias target writes AIFF.
    let aif = root.join("tone.aif");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav), &path_str(&aif)],
    );
    assert_eq!(converted["output_format"], "aiff");
    let probed = ok(&session, &["codec", "probe", &path_str(&aif)]);
    assert_eq!(probed["format"], "aiff");

    // 24-bit extended WAV -> 24-bit AIFF, preserving bit depth and samples.
    let aiff24 = root.join("tone24.aiff");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav24), &path_str(&aiff24)],
    );
    assert_eq!(converted["output_format"], "aiff");
    assert_eq!(converted["bits_per_sample"], 24);
    assert_eq!(converted["frames"], 160);
    let decoded24 = ninocut_codec::decode_aiff_pcm_extended(&std::fs::read(&aiff24).unwrap()).unwrap();
    assert_eq!(decoded24.bits_per_sample, 24);
    assert_eq!(decoded24.samples_interleaved_i32, samples24);

    // AIFF -> AIFC (NONE) and AIFC -> WAV round trip.
    let aifc = root.join("tone.aifc");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&aiff), &path_str(&aifc)],
    );
    assert_eq!(converted["input_format"], "aiff");
    assert_eq!(converted["output_format"], "aifc");
    assert_eq!(converted["bits_per_sample"], 16);
    assert_eq!(converted["compression"], "NONE");
    let aifc_bytes = std::fs::read(&aifc).unwrap();
    assert_eq!(&aifc_bytes[8..12], b"AIFC");
    let decoded_aifc = ninocut_codec::decode_aiff_pcm_extended(&aifc_bytes).unwrap();
    assert_eq!(
        decoded_aifc.samples_interleaved_i32,
        tone.samples().iter().map(|s| i32::from(*s)).collect::<Vec<_>>()
    );
    let probed = ok(&session, &["codec", "probe", &path_str(&aifc)]);
    assert_eq!(probed["format"], "aifc");
    assert_eq!(probed["info"]["container"], "aifc");
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_frames"], 4_800);
    let back_wav = root.join("back.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&aifc), &path_str(&back_wav)],
    );
    assert_eq!(converted["input_format"], "aifc");
    assert_eq!(converted["output_format"], "wav");
    let roundtrip = ninocut_codec::decode_wav_pcm16(&std::fs::read(&back_wav).unwrap()).unwrap();
    assert_eq!(roundtrip.samples(), tone.samples());

    // AIFF -> AIFC with sowt fixture still decodes through convert.
    let sowt_audio = ninocut_codec::FlacAudio {
        sample_rate: 44_100,
        channels: 1,
        bits_per_sample: 24,
        samples_interleaved_i32: vec![-8_000_000, -1, 0, 1, 8_000_000],
    };
    let sowt_path = root.join("sowt.aifc");
    std::fs::write(
        &sowt_path,
        ninocut_codec::encode_aifc_pcm_extended(
            &sowt_audio,
            ninocut_codec::AiffCompression::Sowt,
        )
        .unwrap(),
    )
    .unwrap();
    let sowt_wav = root.join("sowt.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&sowt_path), &path_str(&sowt_wav)],
    );
    assert_eq!(converted["input_format"], "aifc");
    assert_eq!(converted["sample_rate"], 44_100);
    assert_eq!(converted["channels"], 1);

    // Audio analyze/master decode AIFF/AIFC inputs.
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&aiff)]);
    assert_eq!(analyzed["format"], "aiff");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&aifc)]);
    assert_eq!(analyzed["format"], "aifc");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&aiff24)]);
    assert_eq!(analyzed["format"], "aiff");
    assert_eq!(analyzed["channels"], 2);
    let mastered = root.join("mastered.wav");
    let mastered_result = ok(
        &session,
        &[
            "audio",
            "master",
            &path_str(&aiff),
            &path_str(&mastered),
        ],
    );
    assert_eq!(mastered_result["sample_rate"], 48_000);
    assert_eq!(mastered_result["channels"], 2);
    assert_eq!(mastered_result["frames"], 4_800);
    assert!(std::fs::read(&mastered).unwrap().starts_with(b"RIFF"));

    // Malformed AIFF fails typed without creating output.
    let bad = root.join("bad.aiff");
    let mut malformed = ninocut_codec::encode_aiff_pcm_extended(&sowt_audio).unwrap();
    malformed[4..8].copy_from_slice(&0x00FF_FFFFu32.to_be_bytes());
    std::fs::write(&bad, malformed).unwrap();
    let out = root.join("bad.wav");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad), &path_str(&out)],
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
    assert!(!out.exists());
}

#[test]
fn codec_bmp_probe_convert_frames_assets_and_timeline_audio() {
    let session = TestSession::new("m35-bmp");
    let root = session.root.clone();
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

    // Deterministic RGBA frame with varied alpha.
    let width = 5u32;
    let height = 3u32;
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 40 + 5) as u8,
                (y * 70 + 9) as u8,
                ((x + y) * 25) as u8,
                match (x + y) % 3 {
                    0 => 255,
                    1 => 128,
                    _ => 0,
                },
            ]);
        }
    }
    let frame = ninocut_codec::Frame::new(width, height, rgba).unwrap();
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> BMP and BMP -> PNG preserve RGBA exactly.
    let bmp = root.join("frame.bmp");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&bmp)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "bmp");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let bmp_bytes = std::fs::read(&bmp).unwrap();
    assert_eq!(&bmp_bytes[0..2], b"BM");
    assert_eq!(ninocut_codec::decode_bmp(&bmp_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&bmp)]);
    assert_eq!(probed["format"], "bmp");
    assert_eq!(probed["info"]["container"], "bmp");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "bmp");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&bmp), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "bmp");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // codec frames BMP one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&bmp),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "bmp");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_png = frames_out.join("frame-000000.png");
    assert!(frame_png.is_file());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(&frame_png).unwrap()).unwrap();
    assert_eq!(extracted_frame, frame);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&bmp),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no audio stream"),
        "{value}"
    );

    // Malformed/truncated BMP fails typed CLI JSON without output.
    let bad_bmp = root.join("bad.bmp");
    std::fs::write(&bad_bmp, b"BM not enough").unwrap();
    let bad_out = root.join("bad.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad_bmp), &path_str(&bad_out)],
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
    let truncated = root.join("truncated.bmp");
    let mut truncated_bytes = bmp_bytes.clone();
    truncated_bytes.pop();
    std::fs::write(&truncated, truncated_bytes).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated),
            &path_str(&root.join("truncated.png")),
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("truncated"),
        "{failure}"
    );

    // Asset import + engine image rendering from BMP.
    let opaque_frame = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let opaque_bmp = root.join("opaque.bmp");
    std::fs::write(&opaque_bmp, ninocut_codec::encode_bmp(&opaque_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&opaque_bmp),
            "--id",
            "pic",
            "--filename",
            "pic.bmp",
        ],
    );
    assert_eq!(imported["kind"], "image_bmp");

    // Asset import for AIFF and timeline audio mixing.
    let aiff = root.join("tone.aiff");
    let tone = write_tone_wav(&root.join("tone.wav"));
    std::fs::write(&aiff, ninocut_codec::encode_aiff_pcm16(&tone).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&aiff),
            "--id",
            "tone_aiff",
            "--filename",
            "tone.aiff",
        ],
    );
    assert_eq!(imported["kind"], "audio_aiff");

    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo",
            "--asset",
            "pic",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&rendered_png),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    let warnings = rendered["warnings"].as_array().unwrap();
    assert!(
        !warnings.iter().any(|warning| {
            warning["code"]
                .as_str()
                .is_some_and(|code| code.contains("missing") || code.contains("invalid") || code.contains("decode"))
        }),
        "BMP image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert!(pixel[1].abs_diff(100) <= 1, "{pixel:?}");
    assert!(pixel[2].abs_diff(50) <= 1, "{pixel:?}");
    assert_eq!(pixel[3], 255);

    ok(&session, &["timeline", "create", "--duration", "0.2"]);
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
            "aiffclip",
            "--kind",
            "audio",
            "--asset",
            "tone_aiff",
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
        "AIFF timeline audio must decode: {audio_warnings:?}"
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "BMP/AIFF asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "BMP/AIFF assets must validate cleanly: {diagnostics:?}"
    );
    // Capabilities advertise the new formats.
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let formats = caps["data"]["formats"].as_array().unwrap();
    for (name, extensions) in [
        ("bmp", json!(["bmp"])),
        ("aiff", json!(["aiff", "aif"])),
        ("aifc", json!(["aifc"])),
    ] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing capability format {name}"));
        assert_eq!(entry["extensions"], extensions, "{name}");
        assert_eq!(entry["encode"], true, "{name}");
        assert_eq!(entry["decode"], true, "{name}");
        assert!(entry["limits"].is_object(), "{name}");
    }
}
