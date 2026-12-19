//! M25 CLI integration coverage: JPEG/Ogg codecs, codec convert, JPEG render
//! output/dry-run, new assets, font list, text measure, animation evaluate,
//! and capability metadata.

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

fn global_err(session: &TestSession, args: &[&str], code: &str) -> Value {
    let output = session
        .command()
        .args(args)
        .arg("--json")
        .output()
        .expect("run global ninocut");
    let value = parse(&output);
    assert!(
        !output.status.success(),
        "global command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn create_project(session: &TestSession, name: &str) -> PathBuf {
    let data = ok(session, &["project", "create", name]);
    PathBuf::from(data["project"].as_str().expect("project path"))
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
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

fn copy_vorbis_fixture(root: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/ninocut-codec/tests/fixtures/tiny.ogg");
    let destination = root.join("tiny.ogg");
    std::fs::copy(&source, &destination).expect("copy tiny.ogg fixture");
    destination
}

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() < 0.05
}

fn time_pair(value: &Value) -> (i64, i64) {
    (
        value["numerator"].as_i64().expect("time numerator"),
        value["denominator"].as_i64().expect("time denominator"),
    )
}

#[test]
fn codec_capabilities_report_m25_formats_limits_and_render_outputs() {
    let session = TestSession::new("m25-codec-caps");
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    for name in ["jpeg", "ogg-opus", "ogg-vorbis"] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing codec format {name}"));
        assert!(entry["container_format"].is_string());
        assert!(entry["kind"].is_string());
        assert!(entry["extensions"].is_array());
        assert!(entry["encode"].is_boolean());
        assert!(entry["decode"].is_boolean());
        assert!(entry["notes"].is_string());
        assert!(entry["limits"].is_object());
    }

    let jpeg = formats
        .iter()
        .find(|entry| entry["name"] == "jpeg")
        .unwrap();
    assert_eq!(jpeg["container_format"], "jpeg");
    assert_eq!(jpeg["kind"], "image");
    assert_eq!(jpeg["encode"], true);
    assert_eq!(jpeg["decode"], true);
    assert_eq!(jpeg["extensions"], json!(["jpg", "jpeg"]));
    assert_eq!(jpeg["limits"]["max_side"], 16384);
    assert_eq!(jpeg["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(jpeg["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(jpeg["limits"]["max_output_bytes"], 268_435_456u64);

    let opus = formats
        .iter()
        .find(|entry| entry["name"] == "ogg-opus")
        .unwrap();
    assert_eq!(opus["container_format"], "ogg");
    assert_eq!(opus["kind"], "audio");
    assert_eq!(opus["encode"], true);
    assert_eq!(opus["decode"], true);
    assert_eq!(opus["extensions"], json!(["ogg", "opus"]));
    assert_eq!(opus["limits"]["max_bytes"], 268_435_456u64);
    assert_eq!(opus["limits"]["max_pages"], 2_000_000u64);
    assert_eq!(opus["limits"]["max_packets"], 1_000_000u64);
    assert_eq!(opus["limits"]["max_packet_bytes"], 67_108_864u64);
    assert_eq!(opus["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(opus["limits"]["max_duration_seconds"], 3_600u64);
    assert_eq!(opus["limits"]["sample_rate"], 48_000);

    let vorbis = formats
        .iter()
        .find(|entry| entry["name"] == "ogg-vorbis")
        .unwrap();
    assert_eq!(vorbis["container_format"], "ogg");
    assert_eq!(vorbis["kind"], "audio");
    assert_eq!(vorbis["encode"], true);
    assert_eq!(vorbis["decode"], true);
    assert_eq!(vorbis["limits"]["max_bytes"], 268_435_456u64);
    assert_eq!(vorbis["limits"]["max_pcm_samples"], 64_000_000u64);
    assert_eq!(vorbis["limits"]["max_duration_seconds"], 3_600u64);

    let outputs = capabilities["render_outputs"].as_array().unwrap();
    let output_names: Vec<&str> = outputs.iter().filter_map(Value::as_str).collect();
    for expected in ["jpg", "jpeg"] {
        assert!(output_names.contains(&expected), "missing render output {expected}");
    }
}

#[test]
fn codec_jpeg_roundtrip_frames_probe_and_errors() {
    let session = TestSession::new("m25-codec-jpeg");
    let root = session.root.clone();
    let png = root.join("source.png");
    let frame = ninocut_codec::Frame::new(
        4,
        4,
        vec![220, 40, 20, 255, 20, 200, 60, 128, 10, 30, 220, 255, 240, 200, 10, 0].repeat(4),
    )
    .unwrap();
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();
    let jpg = root.join("encoded.jpg");

    let encoded = ok(
        &session,
        &[
            "codec",
            "jpeg",
            &path_str(&png),
            &path_str(&jpg),
            "--quality",
            "70",
        ],
    );
    assert_eq!(encoded["input"], common::display_canonical(&png));
    assert_eq!(encoded["output"], common::display_canonical(&jpg));
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["width"], 4);
    assert_eq!(encoded["height"], 4);
    assert_eq!(encoded["quality"], 70);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let jpg_bytes = std::fs::read(&jpg).unwrap();
    assert!(jpg_bytes.starts_with(&[0xff, 0xd8, 0xff]));

    let decoded_png = root.join("decoded.png");
    let decoded = ok(
        &session,
        &[
            "codec",
            "jpeg",
            &path_str(&jpg),
            &path_str(&decoded_png),
            "--quality",
            "0",
        ],
    );
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["width"], 4);
    assert_eq!(decoded["height"], 4);
    assert!(
        decoded.get("quality").is_none(),
        "decode ignores --quality and omits it from the payload: {decoded}"
    );
    let roundtrip = ninocut_codec::decode_png(&std::fs::read(&decoded_png).unwrap()).unwrap();
    assert_eq!((roundtrip.width(), roundtrip.height()), (4, 4));
    assert!(roundtrip.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

    let bad_quality = root.join("bad-quality.jpg");
    err(
        &session,
        &[
            "codec",
            "jpeg",
            &path_str(&png),
            &path_str(&bad_quality),
            "--quality",
            "0",
        ],
        "invalid_argument",
    );
    assert!(!bad_quality.exists());
    err(
        &session,
        &[
            "codec",
            "jpeg",
            &path_str(&png),
            &path_str(&bad_quality),
            "--quality",
            "101",
        ],
        "invalid_argument",
    );
    assert!(!bad_quality.exists());
    err(
        &session,
        &["codec", "jpeg", &path_str(&png), &path_str(&root.join("same.png"))],
        "invalid_argument",
    );
    assert!(!root.join("same.png").exists());

    let extracted = root.join("jpeg-frames");
    let frames = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&jpg),
            &path_str(&extracted),
        ],
    );
    assert_eq!(frames["frames"], 1);
    assert_eq!(frames["width"], 4);
    assert_eq!(frames["height"], 4);
    let extracted_frame = extracted.join("frame-000000.png");
    assert!(extracted_frame.is_file());
    let first = ninocut_codec::decode_png(&std::fs::read(&extracted_frame).unwrap()).unwrap();
    assert_eq!((first.width(), first.height()), (4, 4));
    err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&jpg),
            &path_str(&root.join("jpeg-frames-audio")),
            "--audio",
            &path_str(&root.join("jpeg-audio.wav")),
        ],
        "invalid_argument",
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&jpg)]);
    assert_eq!(probed["format"], "jpeg");
    let info = &probed["info"];
    assert_eq!(info["container"], "jpeg");
    assert_eq!(info["width"], 4);
    assert_eq!(info["height"], 4);
    assert_eq!(info["frame_count"], 1);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);
    assert_eq!(info["video_codec"], "jpeg");
    assert!(info["audio_codec"].is_null());
    assert!(info["frame_rate"].is_null());

    let probed_png = ok(&session, &["codec", "probe", &path_str(&png)]);
    assert_eq!(probed_png["format"], "png");
    assert_eq!(probed_png["info"]["container"], "png");
    assert_eq!(probed_png["info"]["width"], 4);
    assert_eq!(probed_png["info"]["video_codec"], "png");

    let sequence_dir = root.join("sequence");
    ninocut_codec::write_png_sequence(
        &[ninocut_codec::Frame::black(2, 2).unwrap()],
        &sequence_dir,
    )
    .unwrap();
    let sequence = ok(&session, &["codec", "probe", &path_str(&sequence_dir)]);
    assert_eq!(sequence["format"], "png-sequence");
    assert!(sequence.get("info").is_some());
    assert!(sequence["info"].is_null());

    let unknown = root.join("unknown.bin");
    std::fs::write(&unknown, b"not a known container").unwrap();
    let unknown_probe = ok(&session, &["codec", "probe", &path_str(&unknown)]);
    assert_eq!(unknown_probe["format"], "unknown");
    assert!(unknown_probe["info"].is_null());
}

#[test]
fn codec_ogg_opus_vorbis_probe_analyze_and_timeline_audio() {
    let session = TestSession::new("m25-codec-ogg");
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
            "--quality",
            "60",
        ],
    );
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["codec"], "opus");
    assert_eq!(encoded["sample_rate"], 48_000);
    assert_eq!(encoded["channels"], 2);
    assert_eq!(encoded["frames"], 12_000);
    assert_eq!(encoded["quality"], 60);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    assert!(std::fs::read(&ogg).unwrap().starts_with(b"OggS"));

    let probed = ok(&session, &["codec", "probe", &path_str(&ogg)]);
    assert_eq!(probed["format"], "ogg");
    let info = &probed["info"];
    assert_eq!(info["container"], "ogg");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["has_video"], false);
    assert_eq!(info["audio_codec"], "opus");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);
    assert!(info["width"].is_null());
    assert!(info["video_codec"].is_null());

    let decoded_wav = root.join("decoded-opus.wav");
    let decoded = ok(
        &session,
        &["codec", "ogg", &path_str(&ogg), &path_str(&decoded_wav)],
    );
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["codec"], "opus");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["frames"], 12_000);
    assert!(decoded.get("quality").is_none());
    let decoded_audio =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&decoded_wav).unwrap()).unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);

    let bad_quality = root.join("bad-quality.ogg");
    err(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&bad_quality),
            "--quality",
            "0",
        ],
        "invalid_argument",
    );
    assert!(!bad_quality.exists());
    err(
        &session,
        &["codec", "ogg", &path_str(&wav), &path_str(&root.join("same.wav"))],
        "invalid_argument",
    );

    let fixture = copy_vorbis_fixture(&root);
    let vorbis_probe = ok(&session, &["codec", "probe", &path_str(&fixture)]);
    assert_eq!(vorbis_probe["format"], "ogg");
    assert_eq!(vorbis_probe["info"]["audio_codec"], "vorbis");
    assert_eq!(vorbis_probe["info"]["audio_sample_rate"], 44_100);
    assert_eq!(vorbis_probe["info"]["audio_channels"], 2);
    assert_eq!(vorbis_probe["info"]["audio_sample_frames"], 11_025);
    assert_eq!(vorbis_probe["info"]["audio_duration_ms"], 250);

    let vorbis_wav = root.join("vorbis.wav");
    let vorbis_decoded = ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&fixture),
            &path_str(&vorbis_wav),
            "--quality",
            "0",
        ],
    );
    assert_eq!(vorbis_decoded["direction"], "decode");
    assert_eq!(vorbis_decoded["codec"], "vorbis");
    assert_eq!(vorbis_decoded["sample_rate"], 44_100);
    assert_eq!(vorbis_decoded["channels"], 2);
    assert_eq!(vorbis_decoded["frames"], 11_025);
    assert!(vorbis_decoded.get("quality").is_none());
    assert!(vorbis_wav.is_file());

    let frame_error = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&fixture),
            &path_str(&root.join("ogg-frames")),
        ],
        "invalid_argument",
    );
    assert!(
        frame_error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("audio-only"),
        "{frame_error}"
    );

    for (path, expected_rate) in [(&fixture, 44_100), (&ogg, 48_000)] {
        let analyzed = ok(&session, &["audio", "analyze", &path_str(path)]);
        assert_eq!(analyzed["format"], "ogg");
        assert_eq!(analyzed["sample_rate"], expected_rate);
        assert_eq!(analyzed["channels"], 2);
        assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);
    }

    create_project(&session, "OggAudio");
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
            &path_str(&fixture),
            "--id",
            "vorbis_tone",
            "--filename",
            "vorbis.ogg",
        ],
    );
    assert_eq!(imported["kind"], "audio_ogg");
    ok(&session, &["timeline", "create", "--duration", "0.25"]);
    ok(
        &session,
        &["timeline", "track", "add", "--id", "audio.main", "--kind", "audio"],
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
            "vorbis_tone",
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
        "Ogg Vorbis timeline audio must decode: {warnings:?}"
    );

    let mix_mp4 = root.join("mix.mp4");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&mix_mp4),
            "--frames",
            "0:1",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["audio"]["source"], "timeline");
    assert!(mix_mp4.is_file());

    let still = root.join("timeline-still.jpg");
    let still_render = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&still),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(still_render["format"], "jpeg");
    assert!(still_render["audio_codec"].is_null());
    assert!(still_render.get("audio").is_none());
    assert!(still.is_file());
}

#[test]
fn codec_convert_images_audio_flags_and_no_partial_output() {
    let session = TestSession::new("m25-codec-convert");
    let root = session.root.clone();

    let png = root.join("source.png");
    let mut rgba = Vec::new();
    for y in 0..4u32 {
        for x in 0..4u32 {
            rgba.extend_from_slice(&[
                (x * 80) as u8,
                (y * 80) as u8,
                ((x + y) * 30) as u8,
                if (x + y) % 2 == 0 { 255 } else { 128 },
            ]);
        }
    }
    let frame = ninocut_codec::Frame::new(4, 4, rgba).unwrap();
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let jpg = root.join("converted.jpg");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&jpg),
            "--quality",
            "90",
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "jpeg");
    assert_eq!(converted["width"], 4);
    assert_eq!(converted["height"], 4);
    assert_eq!(converted["quality"], 90);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    assert!(std::fs::read(&jpg).unwrap().starts_with(&[0xff, 0xd8, 0xff]));

    let back_png = root.join("from-jpg.png");
    let decoded = ok(
        &session,
        &["codec", "convert", &path_str(&jpg), &path_str(&back_png)],
    );
    assert_eq!(decoded["kind"], "image");
    assert_eq!(decoded["input_format"], "jpeg");
    assert_eq!(decoded["output_format"], "png");
    assert!(decoded.get("quality").is_none());
    assert!(decoded.get("bitrate_kbps").is_none());

    let webp = root.join("converted.webp");
    let webp_result = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&webp)],
    );
    assert_eq!(webp_result["output_format"], "webp");
    assert!(webp_result.get("quality").is_none());
    let webp_frame = ninocut_codec::decode_webp(&std::fs::read(&webp).unwrap()).unwrap();
    assert_eq!(webp_frame.rgba(), frame.rgba(), "WebP conversion preserves alpha");
    let webp_back = root.join("from-webp.png");
    let webp_back_result = ok(
        &session,
        &["codec", "convert", &path_str(&webp), &path_str(&webp_back)],
    );
    assert_eq!(webp_back_result["input_format"], "webp");
    assert_eq!(webp_back_result["output_format"], "png");

    let frames_dir = root.join("gif-frames");
    ninocut_codec::write_png_sequence(&[frame.clone(), ninocut_codec::Frame::black(4, 4).unwrap()], &frames_dir).unwrap();
    let gif = root.join("anim.gif");
    ok(
        &session,
        &[
            "codec",
            "gif",
            &path_str(&frames_dir),
            &path_str(&gif),
            "--fps",
            "10",
        ],
    );
    let gif_jpg = root.join("from-gif.jpg");
    let gif_result = ok(
        &session,
        &["codec", "convert", &path_str(&gif), &path_str(&gif_jpg)],
    );
    assert_eq!(gif_result["input_format"], "gif");
    assert_eq!(gif_result["output_format"], "jpeg");
    assert_eq!(gif_result["quality"], 85);
    assert_eq!(gif_result["width"], 4);
    assert_eq!(gif_result["height"], 4);

    // Inapplicable flags, invalid values, unknown inputs/targets, and kind mismatches
    // fail typed without creating a partial output file.
    let cases: Vec<(Vec<String>, &str)> = vec![
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("bad-quality-flag.webp")),
                "--quality".to_string(),
                "80".to_string(),
            ],
            "quality",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("bad-bitrate-flag.png")),
                "--bitrate".to_string(),
                "128".to_string(),
            ],
            "bitrate",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("bad-quality.jpg")),
                "--quality".to_string(),
                "0".to_string(),
            ],
            "quality",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("unsupported.gif")),
            ],
            "gif",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("mismatch.wav")),
            ],
            "mismatch",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&png),
                path_str(&root.join("unsupported.tiff")),
            ],
            "extension",
        ),
    ];
    for (args, needle) in cases {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        let message = failure["error"]["message"].as_str().unwrap();
        assert!(
            message.to_lowercase().contains(needle),
            "expected message to contain {needle}: {message}"
        );
        assert!(
            !root.join("bad-quality-flag.webp").exists()
                && !root.join("bad-bitrate-flag.png").exists()
                && !root.join("bad-quality.jpg").exists()
                && !root.join("unsupported.gif").exists()
                && !root.join("mismatch.wav").exists()
                && !root.join("unsupported.tiff").exists()
        );
    }

    let unknown = root.join("unknown.bin");
    std::fs::write(&unknown, b"not a media container").unwrap();
    let unknown_out = root.join("unknown.png");
    let unknown_failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unknown),
            &path_str(&unknown_out),
        ],
        "invalid_argument",
    );
    assert!(
        unknown_failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown or unsupported"),
        "{unknown_failure}"
    );
    assert!(!unknown_out.exists());

    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);
    let mp3 = root.join("tone.mp3");
    let mp3_result = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&mp3),
            "--bitrate",
            "128",
        ],
    );
    assert_eq!(mp3_result["kind"], "audio");
    assert_eq!(mp3_result["input_format"], "wav");
    assert_eq!(mp3_result["output_format"], "mp3");
    assert_eq!(mp3_result["sample_rate"], 48_000);
    assert_eq!(mp3_result["channels"], 2);
    assert_eq!(mp3_result["frames"], 4_800);
    assert_eq!(mp3_result["bitrate_kbps"], 128);
    assert!(mp3_result.get("quality").is_none());

    let from_mp3 = root.join("from-mp3.wav");
    let mp3_wav = ok(
        &session,
        &["codec", "convert", &path_str(&mp3), &path_str(&from_mp3)],
    );
    assert_eq!(mp3_wav["input_format"], "mp3");
    assert_eq!(mp3_wav["output_format"], "wav");

    let flac = root.join("tone.flac");
    let flac_result = ok(
        &session,
        &["codec", "convert", &path_str(&wav), &path_str(&flac)],
    );
    assert_eq!(flac_result["output_format"], "flac");
    let from_flac = root.join("from-flac.wav");
    let flac_wav = ok(
        &session,
        &["codec", "convert", &path_str(&flac), &path_str(&from_flac)],
    );
    assert_eq!(flac_wav["input_format"], "flac");
    assert_eq!(flac_wav["output_format"], "wav");

    let opus_ogg = root.join("tone.ogg");
    let opus_result = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&opus_ogg),
            "--quality",
            "65",
        ],
    );
    assert_eq!(opus_result["output_format"], "ogg-opus");
    assert_eq!(opus_result["quality"], 65);
    assert!(opus_result.get("bitrate_kbps").is_none());
    let from_opus = root.join("from-opus.wav");
    let opus_wav = ok(
        &session,
        &["codec", "convert", &path_str(&opus_ogg), &path_str(&from_opus)],
    );
    assert_eq!(opus_wav["input_format"], "ogg-opus");
    assert_eq!(opus_wav["output_format"], "wav");

    let fixture = copy_vorbis_fixture(&root);
    let vorbis_wav = root.join("from-vorbis.wav");
    let vorbis_result = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&fixture),
            &path_str(&vorbis_wav),
        ],
    );
    assert_eq!(vorbis_result["input_format"], "ogg-vorbis");
    assert_eq!(vorbis_result["output_format"], "wav");
    assert_eq!(vorbis_result["sample_rate"], 44_100);
    assert_eq!(vorbis_result["channels"], 2);
    assert_eq!(vorbis_result["frames"], 11_025);
    let vorbis_flac = root.join("from-vorbis.flac");
    let vorbis_flac_result = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&fixture),
            &path_str(&vorbis_flac),
        ],
    );
    assert_eq!(vorbis_flac_result["output_format"], "flac");

    let audio_flag_cases: Vec<(Vec<String>, &str, &str)> = vec![
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&wav),
                path_str(&root.join("bad-ogg-bitrate.ogg")),
                "--bitrate".to_string(),
                "128".to_string(),
            ],
            "bitrate",
            "bad-ogg-bitrate.ogg",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&wav),
                path_str(&root.join("bad-mp3-quality.mp3")),
                "--quality".to_string(),
                "80".to_string(),
            ],
            "quality",
            "bad-mp3-quality.mp3",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&wav),
                path_str(&root.join("bad-mp3-bitrate.mp3")),
                "--bitrate".to_string(),
                "31".to_string(),
            ],
            "bitrate",
            "bad-mp3-bitrate.mp3",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&wav),
                path_str(&root.join("bad-ogg-quality.ogg")),
                "--quality".to_string(),
                "101".to_string(),
            ],
            "quality",
            "bad-ogg-quality.ogg",
        ),
        (
            vec![
                "codec".to_string(),
                "convert".to_string(),
                path_str(&wav),
                path_str(&root.join("audio-to-image.png")),
            ],
            "mismatch",
            "audio-to-image.png",
        ),
    ];
    for (args, needle, output_name) in audio_flag_cases {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        let message = failure["error"]["message"].as_str().unwrap();
        assert!(
            message.to_lowercase().contains(needle),
            "expected message to contain {needle}: {message}"
        );
        assert!(!root.join(output_name).exists(), "partial output {output_name}");
    }
}

#[test]
fn render_jpeg_output_dry_run_and_constraints() {
    let session = TestSession::new("m25-render-jpeg");
    create_project(&session, "JpegRender");
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "16",
            "--height",
            "12",
            "--fps",
            "30",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "rect",
            "--id",
            "bg",
            "--size",
            "16,12",
            "--fill",
            "#ff0000",
            "--position",
            "0,0",
        ],
    );
    let root = session.root.clone();

    let nested = root.join("nested").join("dir").join("plan.jpg");
    let plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&nested),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "jpeg");
    assert_eq!(plan["video_codec"], "jpeg");
    assert!(plan["audio_codec"].is_null());
    assert_eq!(plan["frames"], 1);
    assert_eq!(plan["frame"], 0);
    assert_eq!(plan["encoding"]["video_quality"], 85);
    assert!(plan["warnings"].as_array().unwrap().is_empty());
    assert!(!nested.exists());
    assert!(!root.join("nested").exists());

    let jpg = root.join("frame.jpg");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&jpg),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["dry_run"], false);
    assert_eq!(rendered["format"], "jpeg");
    assert_eq!(rendered["video_codec"], "jpeg");
    assert!(rendered["audio_codec"].is_null());
    assert_eq!(rendered["frames"], 1);
    assert_eq!(rendered["encoding"]["video_quality"], 85);
    assert!(rendered.get("audio").is_none());
    let bytes = std::fs::read(&jpg).unwrap();
    assert!(bytes.starts_with(&[0xff, 0xd8, 0xff]));
    let decoded = ninocut_codec::decode_jpeg(&bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (16, 12));

    let jpeg_ext = root.join("frame.jpeg");
    let custom = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&jpeg_ext),
            "--frame",
            "0",
            "--video-quality",
            "60",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(custom["format"], "jpeg");
    assert_eq!(custom["encoding"]["video_quality"], 60);
    assert!(jpeg_ext.is_file());

    let preset_jpg = root.join("preset.jpg");
    let preset = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&preset_jpg),
            "--frame",
            "0",
            "--encoding-preset",
            "web",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(preset["encoding"]["video_quality"], 55);
    assert_eq!(preset["encoding"]["preset"], "web");

    let range = err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("range.jpg")),
            "--frames",
            "0:2",
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );
    assert!(range["error"]["message"].as_str().unwrap().contains("one frame"));
    assert!(!root.join("range.jpg").exists());

    let audio_path = root.join("soundtrack.wav");
    write_tone_wav(&audio_path, 48_000, 2, 4_800);
    for (args, needle) in [
        (
            vec![
                "--audio".to_string(),
                path_str(&audio_path),
            ],
            "audio",
        ),
        (vec!["--normalize-audio".to_string()], "normalize-audio"),
        (vec!["--normalize-audio".to_string(), "--target-lufs".to_string(), "-16".to_string()], "normalize-audio"),
        (vec!["--audio-bitrate".to_string(), "128".to_string()], "audio-bitrate"),
        (vec!["--split".to_string(), "2".to_string()], "split"),
    ] {
        let out_path = root.join(format!("bad-{}.jpg", needle.replace('-', "")));
        let mut owned: Vec<String> = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&out_path),
            "--frame".to_string(),
            "0".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
        ];
        owned.extend(args);
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        assert!(
            failure["error"]["message"]
                .as_str()
                .unwrap()
                .to_lowercase()
                .contains(needle),
            "{failure}"
        );
        assert!(!out_path.exists());
    }

    let unsupported = err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("frame.bmp")),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );
    assert!(
        unsupported["error"]["message"]
            .as_str()
            .unwrap()
            .contains(".jpg"),
        "{unsupported}"
    );
}

#[test]
fn assets_accept_jpeg_and_ogg_opus_and_validate_cleanly() {
    let session = TestSession::new("m25-assets");
    create_project(&session, "Assets");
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
    let root = session.root.clone();

    let jpeg_frame =
        ninocut_codec::Frame::new(4, 4, vec![230, 30, 30, 255].repeat(16)).unwrap();
    let jpeg_bytes = ninocut_codec::encode_jpeg(&jpeg_frame, 90).unwrap();
    let jpg = root.join("still.jpg");
    let jpeg = root.join("still.jpeg");
    std::fs::write(&jpg, &jpeg_bytes).unwrap();
    std::fs::write(&jpeg, &jpeg_bytes).unwrap();

    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);
    let opus = root.join("tone.opus");
    ok(
        &session,
        &[
            "codec",
            "ogg",
            &path_str(&wav),
            &path_str(&opus),
            "--quality",
            "80",
        ],
    );
    let fixture = copy_vorbis_fixture(&root);

    let jpg_import = ok(
        &session,
        &["asset", "import", &path_str(&jpg), "--id", "pic", "--filename", "pic.jpg"],
    );
    assert_eq!(jpg_import["kind"], "image_jpeg");
    let jpeg_import = ok(
        &session,
        &["asset", "import", &path_str(&jpeg), "--id", "pic2", "--filename", "pic.jpeg"],
    );
    assert_eq!(jpeg_import["kind"], "image_jpeg");
    let ogg_import = ok(
        &session,
        &["asset", "import", &path_str(&fixture), "--id", "vorbis", "--filename", "tone.ogg"],
    );
    assert_eq!(ogg_import["kind"], "audio_ogg");
    let opus_import = ok(
        &session,
        &["asset", "import", &path_str(&opus), "--id", "opus", "--filename", "tone.opus"],
    );
    assert_eq!(opus_import["kind"], "audio_opus");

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
    let png_out = root.join("asset-render.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&png_out),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    let warnings = rendered["warnings"].as_array().unwrap();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"].as_str().is_some_and(|code| code.contains("missing"))),
        "JPEG image asset must load: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&png_out).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    assert!(
        image.rgba()[center] > 170 && image.rgba()[center + 1] < 90,
        "JPEG red pixel: {:?}",
        &image.rgba()[center..center + 4]
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "new asset extensions must not be unsupported: {diagnostics:?}"
    );
    let invalid_content: Vec<&Value> = diagnostics
        .iter()
        .filter(|entry| entry["code"] == "invalid_asset_content")
        .collect();
    assert!(invalid_content.is_empty(), "unexpected asset warnings: {invalid_content:?}");

    let bad = root.join("bad.tiff");
    std::fs::write(&bad, b"BM").unwrap();
    let rejected = err(
        &session,
        &["asset", "import", &path_str(&bad), "--id", "bad", "--filename", "bad.tiff"],
        "invalid_argument",
    );
    let message = rejected["error"]["message"].as_str().unwrap();
    for token in ["jpg", "jpeg", "ogg", "opus"] {
        assert!(message.contains(token), "missing {token} in {message}");
    }
}

#[test]
fn font_list_global_filter_and_invalid_env() {
    let session = TestSession::new("m25-font-list");
    let all = global_ok(&session, &["font", "list"]);
    assert_eq!(all["source"], "system+bundled");
    assert!(all["face_count"].as_u64().unwrap() >= 1);
    assert!(all["family_count"].as_u64().unwrap() >= 1);
    assert!(all["ninocut_fonts"].is_null());
    assert!(all["contains"].is_null());
    assert!(!all["sources"].as_array().unwrap().is_empty());
    let families: Vec<String> = all["families"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert!(!families.is_empty());
    let mut sorted = families.clone();
    sorted.sort();
    assert_eq!(families, sorted, "families must be sorted");
    assert!(families.iter().any(|family| family == "Noto Sans"));

    let filtered = global_ok(&session, &["font", "list", "--contains", "noto"]);
    assert_eq!(filtered["source"], "system+bundled");
    assert_eq!(filtered["contains"], "noto");
    let matched: Vec<String> = filtered["families"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_string())
        .collect();
    assert!(!matched.is_empty());
    assert!(matched.iter().all(|family| family.to_lowercase().contains("noto")));
    assert!(matched.iter().any(|family| family == "Noto Sans"));

    let missing_dir = session.root.join("missing-font-dir");
    let output = session
        .command()
        .args(["font", "list"])
        .arg("--json")
        .env("NINOCUT_FONTS", &missing_dir)
        .output()
        .expect("run font list with invalid env");
    let value = parse(&output);
    assert!(!output.status.success(), "{value}");
    assert_eq!(value["error"]["code"], "invalid_argument", "{value}");

    let status = session
        .command()
        .args(["status", "--json"])
        .env("NINOCUT_FONTS", &missing_dir)
        .output()
        .expect("run status with invalid env");
    let status_value = parse(&status);
    assert!(status.status.success(), "{status_value}");
    assert_eq!(status_value["data"]["fonts"]["source"], "NINOCUT_FONTS");
    assert!(status_value["data"]["fonts"]["error"].as_str().is_some());
}

#[test]
fn text_measure_auto_fixed_clipping_warnings_and_anchor_modes() {
    let session = TestSession::new("m25-text-measure");
    let auto = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "Hello",
            "--font-size",
            "24",
        ],
    );
    assert_eq!(auto["content"], "Hello");
    assert_eq!(auto["font_family"], "sans-serif");
    assert_eq!(auto["box"]["mode"], "auto");
    assert_eq!(auto["box"]["measured_width"], auto["layout"]["width"]);
    assert_eq!(auto["box"]["measured_height"], auto["layout"]["height"]);
    assert!(auto["box"]["width"].as_f64().unwrap() >= 1.0);
    assert!(auto["box"]["height"].as_f64().unwrap() >= 1.0);
    assert_eq!(auto["layout"]["line_count"], 1);
    assert_eq!(auto["layout"]["lines"].as_array().unwrap().len(), 1);
    assert_eq!(auto["clipped_line_count"], 0);
    assert_eq!(auto["clipped"], false);
    assert_eq!(auto["anchor_mode"], "legacy");
    assert_eq!(auto["anchor"], json!([0.0, 0.0]));
    assert_eq!(auto["local_bounds"]["x"], 0.0);
    assert_eq!(auto["local_bounds"]["y"], 0.0);
    assert_eq!(auto["local_bounds"]["width"], auto["box"]["width"]);
    assert_eq!(auto["local_bounds"]["height"], auto["box"]["height"]);
    assert!(auto["warnings"].is_array());

    let empty = global_ok(&session, &["text", "measure", "--content", ""]);
    assert_eq!(empty["box"]["mode"], "auto");
    assert_eq!(empty["box"]["width"], 0.0);
    assert_eq!(empty["box"]["height"], 0.0);
    assert_eq!(empty["layout"]["line_count"], 0);
    assert_eq!(empty["clipped"], false);

    let clipped = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "One\nTwo\nThree\nFour\nFive",
            "--font-size",
            "20",
            "--box-size",
            "80,20",
        ],
    );
    assert_eq!(clipped["box"]["mode"], "fixed");
    assert_eq!(clipped["box"]["width"], 80.0);
    assert_eq!(clipped["box"]["height"], 20.0);
    assert_eq!(clipped["clipped"], true);
    let clipped_count = clipped["clipped_line_count"].as_u64().unwrap();
    assert!(clipped_count > 0);
    let warnings = clipped["warnings"].as_array().unwrap();
    let clipping_warning = warnings
        .iter()
        .find(|warning| warning["kind"] == "clipped")
        .unwrap_or_else(|| panic!("missing clipped warning: {warnings:?}"));
    assert_eq!(clipping_warning["hidden_lines"], clipped_count);

    let missing = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "Hello",
            "--font-family",
            "DefinitelyMissingFamilyXYZ",
        ],
    );
    let warnings = missing["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|warning| warning["kind"] == "missing_font"),
        "missing_font warning expected: {warnings:?}"
    );

    let legacy = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "Hi",
            "--font-size",
            "32",
            "--anchor",
            "0.5,0.5",
            "--anchor-mode",
            "legacy",
        ],
    );
    let pivot = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "Hi",
            "--font-size",
            "32",
            "--anchor",
            "0.5,0.5",
            "--anchor-mode",
            "pivot",
        ],
    );
    let width = legacy["box"]["width"].as_f64().unwrap();
    let height = legacy["box"]["height"].as_f64().unwrap();
    assert_eq!(pivot["box"]["width"], legacy["box"]["width"]);
    assert_eq!(pivot["box"]["height"], legacy["box"]["height"]);
    assert_eq!(legacy["anchor_mode"], "legacy");
    assert_eq!(pivot["anchor_mode"], "pivot");
    assert_eq!(legacy["anchor"], json!([0.5, 0.5]));
    assert!(close(legacy["local_bounds"]["x"].as_f64().unwrap(), -width));
    assert!(close(legacy["local_bounds"]["y"].as_f64().unwrap(), -height));
    assert!(close(pivot["local_bounds"]["x"].as_f64().unwrap(), -0.5 * width));
    assert!(close(pivot["local_bounds"]["y"].as_f64().unwrap(), -0.5 * height));
    assert_eq!(pivot["local_bounds"]["width"], width);
    assert_eq!(pivot["local_bounds"]["height"], height);

    let wrapped = global_ok(
        &session,
        &[
            "text",
            "measure",
            "--content",
            "Hello NinoCut world",
            "--font-size",
            "32",
            "--max-width",
            "200",
            "--align",
            "center",
            "--anchor",
            "0.5,0.5",
            "--anchor-mode",
            "pivot",
        ],
    );
    assert_eq!(wrapped["box"]["width"], 200.0);
    assert!(wrapped["layout"]["width"].as_f64().unwrap() <= 200.0);
    assert!(close(wrapped["local_bounds"]["x"].as_f64().unwrap(), -100.0));

    for args in [
        vec!["text", "measure", "--content", "Hi", "--font-size", "0"],
        vec!["text", "measure", "--content", "Hi", "--font-weight", "0"],
        vec!["text", "measure", "--content", "Hi", "--font-weight", "1001"],
        vec!["text", "measure", "--content", "Hi", "--line-height", "0"],
        vec!["text", "measure", "--content", "Hi", "--box-size", "0,10"],
        vec!["text", "measure", "--content", "Hi", "--box-size", "10,-1"],
        vec!["text", "measure", "--content", "Hi", "--max-width", "0"],
        vec!["text", "measure", "--content", "Hi", "--align", "middle"],
        vec!["text", "measure", "--content", "Hi", "--anchor-mode", "weird"],
        vec!["text", "measure"],
    ] {
        global_err(&session, &args, "invalid_argument");
    }
}

#[test]
fn animation_evaluate_frame_time_clip_path_and_errors() {
    let session = TestSession::new("m25-anim-evaluate");
    let project = create_project(&session, "Evaluate");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "rect",
            "--id",
            "card",
            "--size",
            "40,20",
        ],
    );
    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "plain", "--size", "10,10"],
    );
    ok(
        &session,
        &["animation", "clip", "add", "card", "--id", "intro", "--duration-frames", "30"],
    );
    ok(
        &session,
        &[
            "animation",
            "channel",
            "add",
            "card",
            "intro",
            "--path",
            "opacity",
            "--frame",
            "0",
            "--value",
            "0",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "keyframe",
            "add",
            "card",
            "intro",
            "--path",
            "opacity",
            "--frame",
            "10",
            "--value",
            "1",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "keyframe",
            "add",
            "card",
            "intro",
            "--path",
            "opacity",
            "--frame",
            "30",
            "--value",
            "1",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "clip",
            "add",
            "card",
            "--id",
            "late",
            "--start-frame",
            "10",
            "--duration-frames",
            "20",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "channel",
            "add",
            "card",
            "late",
            "--path",
            "opacity",
            "--frame",
            "0",
            "--value",
            "0",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "keyframe",
            "add",
            "card",
            "late",
            "--path",
            "opacity",
            "--frame",
            "10",
            "--value",
            "1",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "keyframe",
            "add",
            "card",
            "late",
            "--path",
            "opacity",
            "--frame",
            "20",
            "--value",
            "1",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "clip",
            "add",
            "card",
            "--id",
            "extra",
            "--duration-frames",
            "10",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "channel",
            "add",
            "card",
            "extra",
            "--path",
            "transform.position",
            "--frame",
            "0",
            "--value",
            "5,6",
        ],
    );

    let default_eval = ok(&session, &["animation", "evaluate", "card"]);
    assert_eq!(default_eval["node"], "card");
    assert_eq!(default_eval["animated"], true);
    assert_eq!(time_pair(&default_eval["time"]), (0, 1));
    assert_eq!(default_eval["frame"], 0);
    assert_eq!(default_eval["fps"], "30/1");
    assert!(default_eval["path"].is_null());
    let values = default_eval["values"].as_object().unwrap();
    assert_eq!(values.len(), 2);
    assert_eq!(values["opacity"]["type"], "scalar");
    assert!(close(values["opacity"]["value"].as_f64().unwrap(), 0.0));
    assert_eq!(values["transform.position"]["type"], "vec3");
    assert!(close(values["transform.position"]["value"]["x"].as_f64().unwrap(), 5.0));
    assert!(close(values["transform.position"]["value"]["y"].as_f64().unwrap(), 6.0));

    let frame_five = ok(&session, &["animation", "evaluate", "card", "--frame", "5"]);
    assert_eq!(time_pair(&frame_five["time"]), (1, 6));
    assert_eq!(frame_five["frame"], 5);
    assert!(
        close(frame_five["values"]["opacity"]["value"].as_f64().unwrap(), 0.5),
        "{frame_five}"
    );

    let filtered = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--frame",
            "5",
            "--path",
            "opacity",
        ],
    );
    assert_eq!(filtered["path"], "opacity");
    let filtered_values = filtered["values"].as_object().unwrap();
    assert_eq!(filtered_values.len(), 1);
    assert_eq!(filtered_values["opacity"]["type"], "scalar");
    assert!(close(filtered_values["opacity"]["value"].as_f64().unwrap(), 0.5));

    let clipped_filter = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--frame",
            "5",
            "--path",
            "transform",
        ],
    );
    assert_eq!(clipped_filter["path"], "transform");
    assert!(
        clipped_filter["values"].as_object().unwrap().is_empty(),
        "path filter with no active channel yields empty values: {clipped_filter}"
    );

    let late = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--clip",
            "late",
            "--frame",
            "15",
            "--path",
            "opacity",
        ],
    );
    assert_eq!(late["node"], "card");
    assert_eq!(late["animated"], true);
    assert_eq!(late["clip_id"], "late");
    assert_eq!(late["active"], true);
    assert_eq!(late["clip"]["id"], "late");
    assert_eq!(late["clip"]["name"], "late");
    assert_eq!(time_pair(&late["clip"]["start"]), (1, 3));
    assert_eq!(time_pair(&late["clip"]["duration"]), (2, 3));
    assert_eq!(time_pair(&late["local_time"]), (1, 6));
    assert_eq!(late["path"], "opacity");
    assert!(close(late["values"]["opacity"]["value"].as_f64().unwrap(), 0.5));
    assert_eq!(late["values"].as_object().unwrap().len(), 1);

    let late_by_time = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--clip",
            "late",
            "--time",
            "1/2",
            "--fps",
            "30",
        ],
    );
    assert_eq!(late_by_time["active"], true);
    assert_eq!(time_pair(&late_by_time["local_time"]), (1, 6));
    assert!(late_by_time["path"].is_null());
    assert!(close(late_by_time["values"]["opacity"]["value"].as_f64().unwrap(), 0.5));

    let late_end = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--clip",
            "late",
            "--frame",
            "30",
            "--path",
            "opacity",
        ],
    );
    assert_eq!(late_end["active"], true, "clip range is inclusive at end");
    assert_eq!(time_pair(&late_end["local_time"]), (2, 3));
    assert!(close(late_end["values"]["opacity"]["value"].as_f64().unwrap(), 1.0));

    let inactive_before = ok(
        &session,
        &["animation", "evaluate", "card", "--clip", "late", "--frame", "9"],
    );
    assert_eq!(inactive_before["active"], false);
    assert!(inactive_before["local_time"].is_null());
    assert!(inactive_before["values"].as_object().unwrap().is_empty());
    assert_eq!(inactive_before["clip"]["id"], "late");
    assert!(inactive_before["path"].is_null());

    let inactive_after = ok(
        &session,
        &["animation", "evaluate", "card", "--clip", "late", "--frame", "31"],
    );
    assert_eq!(inactive_after["active"], false);
    assert!(inactive_after["values"].as_object().unwrap().is_empty());

    let fps_override = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--frame",
            "30",
            "--fps",
            "60",
            "--path",
            "opacity",
        ],
    );
    assert_eq!(fps_override["frame"], 30);
    assert_eq!(fps_override["fps"], "60/1");
    assert_eq!(time_pair(&fps_override["time"]), (1, 2));
    assert!(
        close(fps_override["values"]["opacity"]["value"].as_f64().unwrap(), 0.5),
        "later active clip overrides earlier clip for the same path: {fps_override}"
    );

    let time_eval = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--time",
            "0.5",
            "--fps",
            "30",
            "--path",
            "opacity",
        ],
    );
    assert_eq!(time_pair(&time_eval["time"]), (1, 2));
    assert_eq!(time_eval["frame"], 15);
    assert_eq!(time_eval["fps"], "30/1");
    assert!(close(time_eval["values"]["opacity"]["value"].as_f64().unwrap(), 0.5));

    let project_eval = ok(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--frame",
            "0",
            "--project",
            &path_str(&project),
        ],
    );
    assert_eq!(project_eval["node"], "card");

    let plain = ok(&session, &["animation", "evaluate", "plain", "--frame", "5"]);
    assert_eq!(plain["animated"], false);
    assert!(plain["values"].as_object().unwrap().is_empty());

    err(
        &session,
        &["animation", "evaluate", "missing-node", "--frame", "0"],
        "not_found",
    );
    err(
        &session,
        &["animation", "evaluate", "card", "--clip", "missing", "--frame", "0"],
        "not_found",
    );
    err(
        &session,
        &[
            "animation",
            "evaluate",
            "card",
            "--frame",
            "5",
            "--time",
            "0.5",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &["animation", "evaluate", "card", "--path", "not.a.path", "--frame", "0"],
        "invalid_argument",
    );
    err(
        &session,
        &["animation", "evaluate", "card", "--fps", "0", "--frame", "0"],
        "invalid_argument",
    );
}

#[test]
fn capabilities_metadata_for_m25_commands() {
    let session = TestSession::new("m25-capabilities");
    let capabilities = global_ok(&session, &["capabilities"]);
    let entries = capabilities.as_array().expect("capabilities array");
    let find = |name: &str| {
        entries
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    let flag = |entry: &Value, name: &str| -> Value {
        let flags = entry["flags"].as_array().expect("flags array");
        flags
            .iter()
            .find(|flag| flag["long"] == name || flag["name"] == name)
            .unwrap_or_else(|| panic!("missing flag {name}: {flags:?}"))
            .clone()
    };

    for (name, requires_session, mutating) in [
        ("codec.jpeg", true, true),
        ("codec.ogg", true, true),
        ("codec.convert", true, true),
        ("font.list", false, false),
        ("text.measure", false, false),
        ("animation.evaluate", true, false),
        ("codec.probe", true, false),
        ("codec.capabilities", false, false),
        ("codec.frames", true, true),
    ] {
        let entry = find(name);
        assert_eq!(entry["implemented"], true, "{name} must be implemented");
        assert_eq!(entry["requires_session"], requires_session, "{name}");
        assert_eq!(entry["mutating"], mutating, "{name}");
        assert!(
            entry["summary"].as_str().is_some_and(|summary| !summary.is_empty()),
            "{name} summary missing"
        );
    }

    let jpeg = find("codec.jpeg");
    assert_eq!(flag(jpeg, "quality")["default"], "85");
    assert_eq!(flag(jpeg, "input")["positional"], true);
    assert_eq!(flag(jpeg, "output")["positional"], true);
    let ogg = find("codec.ogg");
    assert_eq!(flag(ogg, "quality")["default"], "80");
    let convert = find("codec.convert");
    assert_eq!(flag(convert, "quality")["takes_value"], true);
    assert!(flag(convert, "quality")["default"].is_null());
    assert_eq!(flag(convert, "bitrate")["takes_value"], true);
    assert!(flag(convert, "bitrate")["default"].is_null());

    let font_list = find("font.list");
    assert_eq!(flag(font_list, "contains")["takes_value"], true);
    assert_eq!(flag(font_list, "contains")["required"], false);

    let measure = find("text.measure");
    assert_eq!(flag(measure, "content")["required"], true);
    assert_eq!(flag(measure, "font-family")["default"], "sans-serif");
    assert_eq!(flag(measure, "font-size")["default"], "16");
    assert_eq!(flag(measure, "font-weight")["default"], "400");
    assert_eq!(flag(measure, "line-height")["default"], "1.2");
    assert_eq!(flag(measure, "letter-spacing")["default"], "0");
    assert_eq!(flag(measure, "align")["default"], "left");
    assert_eq!(
        flag(measure, "align")["possible_values"],
        json!(["left", "center", "right", "justify"])
    );
    assert_eq!(flag(measure, "box-size")["default"], "auto");
    assert_eq!(flag(measure, "anchor")["default"], "0,0");
    assert_eq!(flag(measure, "anchor-mode")["default"], "legacy");
    assert_eq!(
        flag(measure, "anchor-mode")["possible_values"],
        json!(["legacy", "pivot"])
    );
    assert_eq!(flag(measure, "max-width")["required"], false);

    let evaluate = find("animation.evaluate");
    assert_eq!(flag(evaluate, "node")["positional"], true);
    assert_eq!(flag(evaluate, "node")["required"], true);
    for name in ["clip", "path", "frame", "time", "fps", "project"] {
        assert_eq!(flag(evaluate, name)["takes_value"], true, "--{name}");
    }

    let filtered = global_ok(&session, &["capabilities", "text.measure"]);
    let filtered_entries = filtered.as_array().expect("filtered capabilities");
    assert_eq!(filtered_entries.len(), 1);
    assert_eq!(filtered_entries[0]["command"], "text.measure");
}
