//! M24 CLI integration coverage: expanded codecs, GIF/WebP assets, render
//! formats and dry-run plans, bulk import/precision commands, node queries, and
//! capability metadata.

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

fn global(session: &TestSession, args: &[&str]) -> Value {
    let output = session.command().args(args).output().expect("run ninocut");
    let value = parse(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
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

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() < 0.05
}

#[test]
fn codec_capabilities_and_new_codec_roundtrips() {
    let session = TestSession::new("m24-codec");

    let capabilities = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    assert!(
        capabilities.status.success(),
        "codec capabilities must work without a session: {}",
        String::from_utf8_lossy(&capabilities.stdout)
    );
    let capabilities = parse(&capabilities);
    assert_eq!(capabilities["ok"], true);
    assert_eq!(capabilities["command"], "codec.capabilities");
    let formats = capabilities["data"]["formats"]
        .as_array()
        .expect("formats array");
    for name in [
        "png", "apng", "gif", "webp", "mjpeg-avi", "mjpeg-mp4", "h264-aac-mp4",
        "h264-pcm-mp4", "vp9-webm", "vp9-opus-webm", "pcm16-wav", "mp3", "flac",
    ] {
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
    assert_eq!(
        capabilities["data"]["render_outputs"],
        json!(["png", "mp4", "webm", "mkv", "gif", "webp", "jpg", "jpeg", "mov", "ogv", "ivf", "hevc"])
    );
    assert!(capabilities["data"]["notes"].as_array().unwrap().len() >= 2);

    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = vec![
        ninocut_codec::Frame::new(8, 8, vec![255, 0, 0, 255].repeat(64)).unwrap(),
        ninocut_codec::Frame::new(8, 8, vec![0, 0, 255, 255].repeat(64)).unwrap(),
    ];
    ninocut_codec::write_png_sequence(&frames, &frames_dir).unwrap();

    let gif_path = root.join("clip.gif");
    let gif = ok(
        &session,
        &[
            "codec",
            "gif",
            &path_str(&frames_dir),
            &path_str(&gif_path),
            "--fps",
            "10",
        ],
    );
    assert_eq!(gif["frames"], 2);
    assert_eq!(gif["width"], 8);
    assert_eq!(gif["height"], 8);
    assert_eq!(gif["fps"], "10/1");
    assert_eq!(gif["loop_forever"], true);
    assert!(gif["bytes"].as_u64().unwrap() > 0);
    assert!(std::fs::read(&gif_path).unwrap().starts_with(b"GIF89a"));
    let probed = ok(&session, &["codec", "probe", &path_str(&gif_path)]);
    assert_eq!(probed["format"], "gif");
    let extracted = root.join("gif-frames");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&gif_path),
            &path_str(&extracted),
        ],
    );
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["width"], 8);
    assert_eq!(decoded["height"], 8);
    assert!(extracted.join("frame-000000.png").is_file());
    assert!(extracted.join("frame-000001.png").is_file());
    let audio_out = root.join("gif-audio.wav");
    err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&gif_path),
            &path_str(&root.join("gif-frames-audio")),
            "--audio",
            &path_str(&audio_out),
        ],
        "invalid_argument",
    );
    let once_path = root.join("once.gif");
    let once = ok(
        &session,
        &[
            "codec",
            "gif",
            &path_str(&frames_dir),
            &path_str(&once_path),
            "--fps",
            "10",
            "--once",
        ],
    );
    assert_eq!(once["loop_forever"], false);
    err(
        &session,
        &[
            "codec",
            "gif",
            &path_str(&frames_dir),
            &path_str(&root.join("bad-output.mp4")),
            "--fps",
            "10",
        ],
        "invalid_argument",
    );

    let png_path = root.join("still.png");
    let png_frame =
        ninocut_codec::Frame::new(4, 3, vec![10, 20, 30, 255].repeat(12)).unwrap();
    std::fs::write(&png_path, ninocut_codec::encode_png(&png_frame).unwrap()).unwrap();
    let webp_path = root.join("still.webp");
    let encoded = ok(
        &session,
        &[
            "codec",
            "webp",
            &path_str(&png_path),
            &path_str(&webp_path),
        ],
    );
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["width"], 4);
    assert_eq!(encoded["height"], 3);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&webp_path)])["format"],
        "webp"
    );
    let webp_png_path = root.join("decoded.png");
    let decoded_webp = ok(
        &session,
        &[
            "codec",
            "webp",
            &path_str(&webp_path),
            &path_str(&webp_png_path),
        ],
    );
    assert_eq!(decoded_webp["direction"], "decode");
    assert_eq!(decoded_webp["width"], 4);
    assert_eq!(decoded_webp["height"], 3);
    let decoded_frame =
        ninocut_codec::decode_png(&std::fs::read(&webp_png_path).unwrap()).unwrap();
    assert_eq!(decoded_frame.rgba(), png_frame.rgba());
    let webp_extracted = root.join("webp-frames");
    let webp_frames = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&webp_path),
            &path_str(&webp_extracted),
        ],
    );
    assert_eq!(webp_frames["frames"], 1);
    assert!(webp_extracted.join("frame-000000.png").is_file());
    err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&webp_path),
            &path_str(&root.join("webp-frames-audio")),
            "--audio",
            &path_str(&audio_out),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "webp",
            &path_str(&png_path),
            &path_str(&root.join("wrong.png")),
        ],
        "invalid_argument",
    );

    let wav_path = root.join("tone.wav");
    write_tone_wav(&wav_path, 8_000, 1, 1_600);
    let mp3_path = root.join("tone.mp3");
    let mp3 = ok(
        &session,
        &[
            "codec",
            "mp3",
            &path_str(&wav_path),
            &path_str(&mp3_path),
            "--bitrate",
            "128",
        ],
    );
    assert_eq!(mp3["direction"], "encode");
    assert_eq!(mp3["sample_rate"], 8_000);
    assert_eq!(mp3["channels"], 1);
    assert_eq!(mp3["frames"], 1_600);
    assert_eq!(mp3["bitrate_kbps"], 128);
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&mp3_path)])["format"],
        "mp3"
    );
    let mp3_wav_path = root.join("decoded-mp3.wav");
    let decoded_mp3 = ok(
        &session,
        &[
            "codec",
            "mp3",
            &path_str(&mp3_path),
            &path_str(&mp3_wav_path),
        ],
    );
    assert_eq!(decoded_mp3["direction"], "decode");
    assert_eq!(decoded_mp3["sample_rate"], 8_000);
    assert_eq!(decoded_mp3["channels"], 1);
    assert!(decoded_mp3["frames"].as_u64().unwrap() > 0);
    assert!(decoded_mp3.get("bitrate_kbps").is_none());
    assert!(std::fs::read(&mp3_wav_path).unwrap().starts_with(b"RIFF"));
    let out_of_range = session_output(
        &session,
        &[
            "codec",
            "mp3",
            &path_str(&wav_path),
            &path_str(&root.join("bad.mp3")),
            "--bitrate",
            "999",
        ],
    );
    assert!(!out_of_range.status.success());

    let flac_path = root.join("tone.flac");
    let flac = ok(
        &session,
        &[
            "codec",
            "flac",
            &path_str(&wav_path),
            &path_str(&flac_path),
        ],
    );
    assert_eq!(flac["direction"], "encode");
    assert_eq!(flac["sample_rate"], 8_000);
    assert_eq!(flac["channels"], 1);
    assert_eq!(flac["frames"], 1_600);
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&flac_path)])["format"],
        "flac"
    );
    let flac_wav_path = root.join("decoded-flac.wav");
    let decoded_flac = ok(
        &session,
        &[
            "codec",
            "flac",
            &path_str(&flac_path),
            &path_str(&flac_wav_path),
        ],
    );
    assert_eq!(decoded_flac["direction"], "decode");
    assert_eq!(decoded_flac["sample_rate"], 8_000);
    assert_eq!(decoded_flac["channels"], 1);
    assert_eq!(decoded_flac["frames"], 1_600);
    let original_pcm =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav_path).unwrap()).unwrap();
    let roundtrip_pcm =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&flac_wav_path).unwrap()).unwrap();
    assert_eq!(original_pcm.samples(), roundtrip_pcm.samples());
    err(
        &session,
        &[
            "codec",
            "flac",
            &path_str(&wav_path),
            &path_str(&root.join("wrong.mp3")),
        ],
        "invalid_argument",
    );
}

#[test]
fn asset_import_gif_webp_mp3_flac_images_and_timeline_audio() {
    let session = TestSession::new("m24-assets");
    let project = create_project(&session, "Assets");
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
    let root = session.root.clone();

    let webp_frame =
        ninocut_codec::Frame::new(4, 4, vec![20, 200, 40, 255].repeat(16)).unwrap();
    let webp_path = root.join("still.webp");
    std::fs::write(
        &webp_path,
        ninocut_codec::encode_webp(&webp_frame).unwrap(),
    )
    .unwrap();
    let gif_frames = vec![
        ninocut_codec::Frame::new(4, 4, vec![255, 255, 255, 255].repeat(16)).unwrap(),
        ninocut_codec::Frame::new(4, 4, vec![0, 0, 0, 255].repeat(16)).unwrap(),
    ];
    let gif_path = root.join("anim.gif");
    std::fs::write(
        &gif_path,
        ninocut_codec::encode_gif(&gif_frames, 30, 1, true).unwrap(),
    )
    .unwrap();

    let webp_import = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&webp_path),
            "--id",
            "still",
            "--filename",
            "still.webp",
        ],
    );
    assert_eq!(webp_import["kind"], "image_webp");
    assert_eq!(webp_import["path"], "assets/still.webp");
    let gif_import = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&gif_path),
            "--id",
            "anim",
            "--filename",
            "anim.gif",
        ],
    );
    assert_eq!(gif_import["kind"], "image_gif");
    assert_eq!(gif_import["path"], "assets/anim.gif");

    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "webp_node",
            "--asset",
            "still",
            "--size",
            "8,8",
            "--position",
            "0,0",
            "--fit",
            "fill",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "gif_node",
            "--asset",
            "anim",
            "--size",
            "8,8",
            "--position",
            "8,0",
            "--fit",
            "fill",
        ],
    );
    let png_path = root.join("images.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&png_path),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "png");
    assert_eq!(rendered["video_codec"], "png");
    assert!(rendered["audio_codec"].is_null());
    assert_eq!(rendered["dry_run"], false);
    let warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(
        !warnings.iter().any(|warning| warning["code"]
            .as_str()
            .is_some_and(|code| code.contains("unsupported"))),
        "unexpected warnings: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&png_path).unwrap()).unwrap();
    assert_eq!(image.width(), 16);
    assert_eq!(image.height(), 16);
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        let index = ((y * image.width() + x) * 4) as usize;
        [
            image.rgba()[index],
            image.rgba()[index + 1],
            image.rgba()[index + 2],
            image.rgba()[index + 3],
        ]
    };
    let webp_pixel = pixel(2, 2);
    assert!(webp_pixel[0].abs_diff(20) <= 2, "{webp_pixel:?}");
    assert!(webp_pixel[1].abs_diff(200) <= 2, "{webp_pixel:?}");
    assert!(webp_pixel[2].abs_diff(40) <= 2, "{webp_pixel:?}");
    assert_eq!(webp_pixel[3], 255);
    let gif_pixel = pixel(10, 2);
    assert!(gif_pixel[0] >= 250 && gif_pixel[1] >= 250 && gif_pixel[2] >= 250, "{gif_pixel:?}");
    assert_eq!(gif_pixel[3], 255);

    ok(
        &session,
        &["timeline", "create", "--duration", "0.2"],
    );
    ok(
        &session,
        &["timeline", "track", "add", "--id", "media", "--kind", "video"],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "media",
            "--id",
            "stillclip",
            "--kind",
            "image",
            "--asset",
            "anim",
            "--start",
            "0",
            "--duration",
            "0.2",
        ],
    );
    let timeline_png = root.join("timeline-image.png");
    let timeline_render = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&timeline_png),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    let timeline_warnings = timeline_render["warnings"].as_array().unwrap();
    assert!(
        !timeline_warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_missing_asset"),
        "timeline GIF image asset must resolve: {timeline_warnings:?}"
    );

    let wav_path = root.join("tone.wav");
    write_tone_wav(&wav_path, 48_000, 2, 9_600);
    let audio_buffer =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&wav_path).unwrap()).unwrap();
    let mp3_path = root.join("tone.mp3");
    std::fs::write(
        &mp3_path,
        ninocut_codec::encode_mp3(&audio_buffer, 128).unwrap(),
    )
    .unwrap();
    let flac_path = root.join("tone.flac");
    std::fs::write(
        &flac_path,
        ninocut_codec::encode_flac(&audio_buffer).unwrap(),
    )
    .unwrap();
    let mp3_import = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&mp3_path),
            "--id",
            "tone_mp3",
            "--filename",
            "tone.mp3",
        ],
    );
    assert_eq!(mp3_import["kind"], "audio_mp3");
    let flac_import = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&flac_path),
            "--id",
            "tone_flac",
            "--filename",
            "tone.flac",
        ],
    );
    assert_eq!(flac_import["kind"], "audio_flac");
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
            "mp3clip",
            "--kind",
            "audio",
            "--asset",
            "tone_mp3",
            "--start",
            "0",
            "--duration",
            "0.2",
        ],
    );
    ok(
        &session,
        &["timeline", "track", "add", "--id", "audio-flac", "--kind", "audio"],
    );
    ok(
        &session,
        &[
            "timeline",
            "clip",
            "add",
            "audio-flac",
            "--id",
            "flacclip",
            "--kind",
            "audio",
            "--asset",
            "tone_flac",
            "--start",
            "0",
            "--duration",
            "0.2",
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
        "MP3/FLAC timeline audio must decode: {audio_warnings:?}"
    );

    let bad_file = root.join("bad.svg");
    std::fs::write(&bad_file, b"BM").unwrap();
    let unsupported = err(
        &session,
        &[
            "asset",
            "import",
            &path_str(&bad_file),
            "--id",
            "bad",
            "--filename",
            "bad.svg",
        ],
        "invalid_argument",
    );
    let message = unsupported["error"]["message"].as_str().unwrap();
    assert!(message.contains("gif"), "{message}");
    assert!(message.contains("webp"), "{message}");
    assert!(message.contains("mp3"), "{message}");
    assert!(message.contains("flac"), "{message}");

    let validate = session_output(&session, &["project", "validate"]);
    let validate_value = parse(&validate);
    assert_eq!(validate_value["ok"], true, "{validate_value}");
    let _ = project;
}

#[test]
fn render_gif_webm_webp_and_audio_combinations() {
    let session = TestSession::new("m24-render-formats");
    create_project(&session, "Formats");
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
            "10",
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
            "box",
            "--size",
            "4,4",
            "--fill",
            "#ffffff",
            "--position",
            "0,0",
        ],
    );
    let root = session.root.clone();
    let tone = root.join("tone.wav");
    ok(
        &session,
        &[
            "audio",
            "synth",
            "--output",
            &path_str(&tone),
            "--waveform",
            "sine",
            "--duration",
            "0.2",
            "--frequency",
            "440",
            "--amplitude",
            "0.5",
            "--sample-rate",
            "48000",
        ],
    );

    let gif_path = root.join("output.gif");
    let gif = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&gif_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(gif["format"], "gif");
    assert_eq!(gif["video_codec"], "gif");
    assert!(gif["audio_codec"].is_null());
    assert_eq!(gif["frames"], 2);
    assert_eq!(gif["width"], 8);
    assert_eq!(gif["height"], 8);
    assert!(std::fs::read(&gif_path).unwrap().starts_with(b"GIF"));
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&gif_path)])["format"],
        "gif"
    );
    let gif_frames = root.join("gif-rendered-frames");
    let decoded_gif = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&gif_path),
            &path_str(&gif_frames),
        ],
    );
    assert_eq!(decoded_gif["frames"], 2);
    assert_eq!(decoded_gif["width"], 8);
    assert_eq!(decoded_gif["height"], 8);
    let tone_str = path_str(&tone);
    let bad_gif_str = path_str(&root.join("bad.gif"));
    let error_cases: Vec<Vec<&str>> = vec![
        vec!["--audio", tone_str.as_str()],
        vec!["--normalize-audio"],
        vec!["--audio-bitrate", "96"],
    ];
    for args in error_cases {
        let mut command: Vec<&str> = vec!["render", "start", "--output", bad_gif_str.as_str()];
        command.extend(["--frame", "0"]);
        command.extend(args);
        err(&session, &command, "invalid_argument");
    }
    let split_gif_path = root.join("split.gif");
    let split_gif = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&split_gif_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(split_gif["split_jobs"], 2);
    assert_eq!(split_gif["frames"], 2);
    assert!(split_gif_path.is_file());

    let webp_path = root.join("output.webp");
    let webp = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&webp_path),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(webp["format"], "webp");
    assert_eq!(webp["video_codec"], "webp");
    assert!(webp["audio_codec"].is_null());
    assert_eq!(webp["frames"], 1);
    assert!(std::fs::read(&webp_path).unwrap().starts_with(b"RIFF"));
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&webp_path)])["format"],
        "webp"
    );
    let webp_frames = root.join("webp-rendered-frames");
    let decoded_webp = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&webp_path),
            &path_str(&webp_frames),
        ],
    );
    assert_eq!(decoded_webp["frames"], 1);
    assert!(webp_frames.join("frame-000000.png").is_file());
    err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("range.webp")),
            "--frames",
            "0:2",
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("audio.webp")),
            "--frame",
            "0",
            "--audio",
            &path_str(&tone),
            "--backend",
            "cpu",
        ],
        "invalid_argument",
    );

    let webm_path = root.join("output.webm");
    let webm = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&webm_path),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--backend",
            "cpu",
            "--audio",
            &path_str(&tone),
            "--audio-bitrate",
            "96",
            "--normalize-audio",
            "--target-lufs",
            "-16",
        ],
    );
    assert_eq!(webm["format"], "webm");
    assert_eq!(webm["video_codec"], "vp9");
    assert_eq!(webm["audio_codec"], "opus");
    assert_eq!(webm["frames"], 2);
    assert!(webm["audio"]["normalization"].is_object());
    assert!(webm["encoding"]["audio_quality"].is_number());
    assert!(webm["encoding"]["audio_bitrate_effective_kbps"].is_number());
    assert!(webm["encoding"]["audio_bitrate_mapping"]
        .as_str()
        .unwrap()
        .contains("Opus quality"));
    let webm_bytes = std::fs::read(&webm_path).unwrap();
    assert!(webm_bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
    assert_eq!(
        ok(&session, &["codec", "probe", &path_str(&webm_path)])["format"],
        "webm"
    );
    let webm_frames = root.join("webm-decoded-frames");
    let webm_wav = root.join("webm-decoded.wav");
    let decoded_webm = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&webm_path),
            &path_str(&webm_frames),
            "--audio",
            &path_str(&webm_wav),
        ],
    );
    assert_eq!(decoded_webm["frames"], 2);
    assert!(webm_wav.is_file());
    assert!(std::fs::read(&webm_wav).unwrap().starts_with(b"RIFF"));

    let silent_webm = root.join("silent.webm");
    let silent = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&silent_webm),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(silent["format"], "webm");
    assert_eq!(silent["video_codec"], "vp9");
    assert!(silent["audio_codec"].is_null());
    assert!(silent_webm.is_file());
    let split_webm_path = root.join("split.webm");
    let split_webm = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&split_webm_path),
            "--frames",
            "0:2",
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(split_webm["format"], "webm");
    assert_eq!(split_webm["split_jobs"], 2);
    assert_eq!(split_webm["frames"], 2);
    assert!(split_webm_path.is_file());
}

#[test]
fn render_dry_run_plan_does_not_write_output() {
    let session = TestSession::new("m24-dry-run");
    create_project(&session, "DryRun");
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
            "box",
            "--size",
            "4,4",
        ],
    );
    let root = session.root.clone();
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 9_600);
    ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&tone),
            "--id",
            "tone",
            "--filename",
            "tone.wav",
        ],
    );
    ok(&session, &["timeline", "create", "--duration", "0.5"]);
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
            "bed",
            "--kind",
            "audio",
            "--asset",
            "tone",
            "--start",
            "0",
            "--duration",
            "0.2",
        ],
    );

    let nested_output = root.join("nested").join("dir").join("plan.mp4");
    let plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&nested_output),
            "--frames",
            "0:4",
            "--quality",
            "preview",
            "--video-quality",
            "70",
            "--encoding-preset",
            "balanced",
            "--normalize-audio",
            "--target-lufs",
            "-16",
            "--split",
            "2",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    let expected_nested = std::fs::canonicalize(&root)
        .unwrap()
        .join("nested")
        .join("dir")
        .join("plan.mp4");
    assert_eq!(plan["output"], common::display_canonical(&expected_nested));
    assert_eq!(plan["format"], "mp4");
    assert_eq!(plan["video_codec"], "h264");
    assert_eq!(plan["audio_codec"], "aac");
    assert_eq!(plan["width"], 8);
    assert_eq!(plan["height"], 6);
    assert_eq!(plan["fps"], "30/1");
    assert_eq!(plan["frames"], 4);
    assert_eq!(plan["range"], json!({"start": 0, "end": 4}));
    assert!(plan.get("frame").is_none());
    assert_eq!(plan["quality"], "preview");
    assert_eq!(plan["encoding"]["video_quality"], 70);
    assert_eq!(plan["encoding"]["audio_bitrate_kbps"], 128);
    assert_eq!(plan["encoding"]["preset"], "balanced");
    assert_eq!(plan["audio_plan"]["source"], "timeline");
    assert_eq!(plan["audio_plan"]["timeline_audio"], true);
    assert_eq!(plan["audio_plan"]["codec"], "aac");
    assert_eq!(plan["audio_plan"]["normalize_audio"], true);
    assert_eq!(plan["audio_plan"]["target_lufs"], -16.0);
    assert_eq!(plan["audio_plan"]["bitrate_kbps"], 128);
    assert_eq!(plan["split_jobs"], 2);
    let chunks = plan["split_chunks"].as_array().expect("split chunks");
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0]["start"], 0);
    assert_eq!(chunks[0]["end"], 2);
    assert_eq!(chunks[1]["start"], 2);
    assert_eq!(chunks[1]["end"], 4);
    assert_eq!(plan["fonts"]["source"], "system+bundled");
    assert!(plan["fonts"]["faces"].as_u64().unwrap() >= 1);
    assert_eq!(plan["backend"], "cpu");
    assert_eq!(plan["warnings"], json!([]));
    assert!(!nested_output.exists());
    assert!(!nested_output.parent().unwrap().exists());

    let existing = root.join("existing.mp4");
    std::fs::write(&existing, b"sentinel").unwrap();
    let existing_plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&existing),
            "--frames",
            "0:1",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(existing_plan["dry_run"], true);
    assert_eq!(existing_plan["format"], "mp4");
    assert_eq!(existing_plan["audio_codec"], "aac");
    assert_eq!(existing_plan["range"], json!({"start": 0, "end": 1}));
    assert_eq!(existing_plan["frame"], 0);
    assert_eq!(std::fs::read(&existing).unwrap(), b"sentinel");

    let gif_path = root.join("plan.gif");
    let gif_plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&gif_path),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(gif_plan["dry_run"], true);
    assert_eq!(gif_plan["format"], "gif");
    assert_eq!(gif_plan["video_codec"], "gif");
    assert!(gif_plan["audio_codec"].is_null());
    assert_eq!(gif_plan["frames"], 3);
    assert_eq!(gif_plan["range"], json!({"start": 0, "end": 3}));
    assert_eq!(gif_plan["quality"], "final");
    assert_eq!(gif_plan["encoding"]["video_quality"], 85);
    assert_eq!(gif_plan["audio_plan"]["source"], "none");
    assert_eq!(gif_plan["audio_plan"]["timeline_audio"], true);
    assert!(gif_plan["audio_plan"]["codec"].is_null());
    assert_eq!(gif_plan["warnings"], json!([]));
    assert!(!gif_path.exists());

    let webm_path = root.join("plan.webm");
    let webm_plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&webm_path),
            "--frame",
            "0",
            "--audio",
            &path_str(&tone),
            "--normalize-audio",
            "--target-lufs",
            "-15",
            "--audio-bitrate",
            "96",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(webm_plan["format"], "webm");
    assert_eq!(webm_plan["video_codec"], "vp9");
    assert_eq!(webm_plan["audio_codec"], "opus");
    assert_eq!(webm_plan["frame"], 0);
    assert_eq!(webm_plan["audio_plan"]["source"], "file");
    assert_eq!(webm_plan["audio_plan"]["explicit_audio"], common::display_canonical(&tone));
    assert_eq!(webm_plan["audio_plan"]["codec"], "opus");
    assert_eq!(webm_plan["audio_plan"]["normalize_audio"], true);
    assert_eq!(webm_plan["audio_plan"]["target_lufs"], -15.0);
    assert_eq!(webm_plan["audio_plan"]["bitrate_kbps"], 96);
    assert!(webm_plan["encoding"]["audio_quality"].is_number());
    assert!(webm_plan["encoding"]["audio_bitrate_effective_kbps"].is_number());
    assert!(!webm_path.exists());

    err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("bad-dry.gif")),
            "--frame",
            "0",
            "--audio",
            &path_str(&tone),
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("bad-dry.webp")),
            "--frames",
            "0:2",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
    let split_plan_path = root.join("bad-dry.webm");
    let split_plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&split_plan_path),
            "--frames",
            "0:2",
            "--split",
            "2",
            "--backend",
            "cpu",
            "--dry-run",
        ],
    );
    assert_eq!(split_plan["dry_run"], true);
    assert_eq!(split_plan["format"], "webm");
    assert_eq!(split_plan["split_jobs"], 2);
    assert_eq!(split_plan["split_chunks"].as_array().unwrap().len(), 2);
    assert!(!split_plan_path.exists());
    err(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&root.join("bad-dry.mp4")),
            "--frames",
            "0:1",
            "--encoding-preset",
            "invalid",
            "--backend",
            "cpu",
            "--dry-run",
        ],
        "invalid_argument",
    );
}

#[test]
fn node_import_replace_hierarchy_and_errors() {
    let session = TestSession::new("m24-node-import");
    create_project(&session, "NodeImport");
    let root = session.root.clone();
    let tree_file = root.join("tree.json");
    std::fs::write(
        &tree_file,
        serde_json::to_string_pretty(&json!({
            "nodes": [
                {
                    "id": "parent",
                    "kind": "group",
                    "name": "Parent",
                    "children": ["kid"]
                },
                {
                    "id": "kid",
                    "kind": "rect",
                    "name": "Kid",
                    "size": {"x": 4.0, "y": 4.0}
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let imported = ok(
        &session,
        &["node", "import", &path_str(&tree_file)],
    );
    assert_eq!(imported["ids"], json!(["parent", "kid"]));
    assert_eq!(imported["count"], 2);
    assert_eq!(imported["replaced"], json!([]));
    assert!(imported["parent"].is_null());
    assert_eq!(imported["nodes"], 2);
    let kid = ok(&session, &["node", "show", "kid"]);
    assert_eq!(kid["node"]["parent"], "parent");
    let parent = ok(&session, &["node", "show", "parent"]);
    assert_eq!(parent["node"]["children"], json!(["kid"]));

    ok(&session, &["node", "create", "--kind", "group", "--id", "holder"]);
    let list_file = root.join("list.json");
    std::fs::write(
        &list_file,
        serde_json::to_string_pretty(&json!([
            {"id": "a", "kind": "rect", "name": "A", "size": {"x": 10.0, "y": 20.0}},
            {"id": "b", "kind": "ellipse", "name": "B", "radii": {"x": 3.0, "y": 3.0}}
        ]))
        .unwrap(),
    )
    .unwrap();
    let under_holder = ok(
        &session,
        &[
            "node",
            "import",
            &path_str(&list_file),
            "--parent",
            "holder",
        ],
    );
    assert_eq!(under_holder["ids"], json!(["a", "b"]));
    assert_eq!(under_holder["parent"], "holder");
    assert_eq!(under_holder["nodes"], 5);
    let holder = ok(&session, &["node", "show", "holder"]);
    assert_eq!(holder["node"]["children"], json!(["a", "b"]));
    assert_eq!(
        ok(&session, &["node", "show", "a"])["node"]["parent"],
        "holder"
    );

    err(
        &session,
        &["node", "import", &path_str(&list_file)],
        "invalid_state",
    );
    let replace_file = root.join("replace.json");
    std::fs::write(
        &replace_file,
        serde_json::to_string_pretty(&json!([
            {
                "id": "a",
                "kind": "rect",
                "name": "A2",
                "parent": "holder",
                "size": {"x": 20.0, "y": 10.0}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    let replaced = ok(
        &session,
        &[
            "node",
            "import",
            &path_str(&replace_file),
            "--replace",
        ],
    );
    assert_eq!(replaced["ids"], json!(["a"]));
    assert_eq!(replaced["replaced"], json!(["a"]));
    assert_eq!(replaced["nodes"], 5);
    let updated_a = ok(&session, &["node", "show", "a"]);
    assert_eq!(updated_a["node"]["name"], "A2");
    assert_eq!(updated_a["node"]["size"]["x"], 20.0);
    assert_eq!(updated_a["node"]["parent"], "holder");

    let omit_child_file = root.join("omit-child.json");
    std::fs::write(
        &omit_child_file,
        serde_json::to_string_pretty(&json!([
            {"id": "parent", "kind": "group", "name": "Parent2"}
        ]))
        .unwrap(),
    )
    .unwrap();
    let omitted = err(
        &session,
        &[
            "node",
            "import",
            &path_str(&omit_child_file),
            "--replace",
        ],
        "invalid_state",
    );
    assert!(omitted["error"]["message"]
        .as_str()
        .unwrap()
        .contains("omits existing child"));
    let parent_after = ok(&session, &["node", "show", "parent"]);
    assert_eq!(parent_after["node"]["name"], "Parent");
    assert_eq!(parent_after["node"]["children"], json!(["kid"]));

    let null_child_file = root.join("null-child.json");
    std::fs::write(
        &null_child_file,
        serde_json::to_string(&json!({
            "nodes": [{"id": "parent", "kind": "group", "children": [null]}]
        }))
        .unwrap(),
    )
    .unwrap();
    let null_child = err(
        &session,
        &["node", "import", &path_str(&null_child_file)],
        "invalid_argument",
    );
    let null_message = null_child["error"]["message"].as_str().unwrap_or_default();
    assert!(
        null_message.contains("node `parent`")
            && null_message.contains("children[0]")
            && null_message.contains("null"),
        "unexpected node import diagnostic: {null_message}"
    );
    let duplicate_file = root.join("duplicate.json");
    std::fs::write(
        &duplicate_file,
        serde_json::to_string_pretty(&json!([
            {"id": "dup", "kind": "rect", "size": {"x": 1.0, "y": 1.0}},
            {"id": "dup", "kind": "rect", "size": {"x": 2.0, "y": 2.0}}
        ]))
        .unwrap(),
    )
    .unwrap();
    err(
        &session,
        &["node", "import", &path_str(&duplicate_file)],
        "invalid_argument",
    );
    let empty_file = root.join("empty.json");
    std::fs::write(&empty_file, "[]").unwrap();
    err(
        &session,
        &["node", "import", &path_str(&empty_file)],
        "invalid_argument",
    );
    let malformed_file = root.join("malformed.json");
    std::fs::write(&malformed_file, "{not json").unwrap();
    err(
        &session,
        &["node", "import", &path_str(&malformed_file)],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "node",
            "import",
            &path_str(&replace_file),
            "--parent",
            "missing-parent",
            "--replace",
        ],
        "not_found",
    );
    let outside = session
        .root
        .parent()
        .unwrap()
        .join(format!("outside-m24-{}.json", session.id));
    std::fs::write(
        &outside,
        serde_json::to_string(&json!([
            {"id": "outside_node", "kind": "rect", "size": {"x": 1.0, "y": 1.0}}
        ]))
        .unwrap(),
    )
    .unwrap();
    err(
        &session,
        &["node", "import", &path_str(&outside)],
        "invalid_state",
    );
    let _ = std::fs::remove_file(&outside);
}

#[test]
fn animation_clip_import_channel_set_keyframes_and_errors() {
    let session = TestSession::new("m24-animation-import");
    create_project(&session, "AnimImport");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "rect",
            "--id",
            "mover",
            "--size",
            "10,10",
        ],
    );
    let root = session.root.clone();
    let clip_file = root.join("clip.json");
    std::fs::write(
        &clip_file,
        serde_json::to_string_pretty(&json!({
            "id": "intro",
            "name": "Intro",
            "start": {"numerator": 0, "denominator": 1},
            "duration": {"numerator": 1, "denominator": 1},
            "channels": [{
                "path": {"channel": "opacity"},
                "keyframes": [
                    {
                        "time": {"numerator": 0, "denominator": 1},
                        "value": {"type": "scalar", "value": 0.25}
                    },
                    {
                        "time": {"numerator": 1, "denominator": 2},
                        "value": {"type": "scalar", "value": 0.75}
                    }
                ]
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let imported = ok(
        &session,
        &[
            "animation",
            "clip",
            "import",
            "mover",
            "--file",
            &path_str(&clip_file),
        ],
    );
    assert_eq!(imported["node"], "mover");
    assert_eq!(imported["id"], "intro");
    assert_eq!(imported["replaced"], false);
    assert_eq!(imported["channels"], 1);
    assert_eq!(imported["keyframes"], 2);
    assert_eq!(imported["modifiers"], 0);
    assert_eq!(imported["clip"]["name"], "Intro");
    err(
        &session,
        &[
            "animation",
            "clip",
            "import",
            "mover",
            "--file",
            &path_str(&clip_file),
        ],
        "invalid_state",
    );
    let replace_clip_file = root.join("clip-replace.json");
    std::fs::write(
        &replace_clip_file,
        serde_json::to_string_pretty(&json!({
            "id": "intro",
            "name": "Intro v2",
            "duration": {"numerator": 2, "denominator": 1},
            "channels": [{
                "path": {"channel": "opacity"},
                "keyframes": [
                    {
                        "time": {"numerator": 0, "denominator": 1},
                        "value": {"type": "scalar", "value": 0.5}
                    }
                ]
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let replaced = ok(
        &session,
        &[
            "animation",
            "clip",
            "import",
            "mover",
            "--file",
            &path_str(&replace_clip_file),
            "--replace",
        ],
    );
    assert_eq!(replaced["replaced"], true);
    assert_eq!(replaced["clip"]["name"], "Intro v2");
    assert_eq!(replaced["keyframes"], 1);
    let invalid_clip_file = root.join("clip-invalid.json");
    std::fs::write(
        &invalid_clip_file,
        serde_json::to_string_pretty(&json!({
            "id": "bad",
            "name": "Bad",
            "duration": {"numerator": 1, "denominator": 1},
            "channels": [{
                "path": {"channel": "opacity"},
                "keyframes": [{
                    "time": {"numerator": 2, "denominator": 1},
                    "value": {"type": "scalar", "value": 0.5}
                }]
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    err(
        &session,
        &[
            "animation",
            "clip",
            "import",
            "mover",
            "--file",
            &path_str(&invalid_clip_file),
        ],
        "invalid_argument",
    );

    ok(
        &session,
        &[
            "animation",
            "modifier",
            "add",
            "mover",
            "intro",
            "--path",
            "opacity",
            "--type",
            "loop",
            "--count",
            "2",
        ],
    );
    let keyframes_file = root.join("keyframes.json");
    std::fs::write(
        &keyframes_file,
        serde_json::to_string_pretty(&json!([
            {
                "time": {"numerator": 0, "denominator": 1},
                "value": {"type": "scalar", "value": 0.2}
            },
            {
                "time": {"numerator": 1, "denominator": 1},
                "value": {"type": "scalar", "value": 0.8}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    let updated = ok(
        &session,
        &[
            "animation",
            "channel",
            "set-keyframes",
            "mover",
            "intro",
            "--path",
            "opacity",
            "--file",
            &path_str(&keyframes_file),
        ],
    );
    assert_eq!(updated["created"], false);
    assert_eq!(updated["keyframes"], 2);
    assert_eq!(updated["modifiers"], 1);
    assert_eq!(updated["channel"]["modifiers"][0]["type"], "loop");
    assert_eq!(updated["channel"]["keyframes"][0]["time"]["numerator"], 0);
    assert_eq!(updated["channel"]["keyframes"][1]["time"]["numerator"], 1);

    let create_file = root.join("create-keyframes.json");
    std::fs::write(
        &create_file,
        serde_json::to_string_pretty(&json!({
            "keyframes": [
                {
                    "time": {"numerator": 0, "denominator": 1},
                    "value": {"type": "vec3", "value": {"x": 0.0, "y": 0.0, "z": 0.0}}
                },
                {
                    "time": {"numerator": 1, "denominator": 1},
                    "value": {"type": "vec3", "value": {"x": 50.0, "y": 0.0, "z": 0.0}}
                }
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    err(
        &session,
        &[
            "animation",
            "channel",
            "set-keyframes",
            "mover",
            "intro",
            "--path",
            "transform.position",
            "--file",
            &path_str(&create_file),
        ],
        "not_found",
    );
    let created = ok(
        &session,
        &[
            "animation",
            "channel",
            "set-keyframes",
            "mover",
            "intro",
            "--path",
            "transform.position",
            "--file",
            &path_str(&create_file),
            "--create",
        ],
    );
    assert_eq!(created["created"], true);
    assert_eq!(created["keyframes"], 2);
    assert_eq!(created["modifiers"], 0);
    assert_eq!(created["path"], "transform.position");

    let unsorted_file = root.join("unsorted.json");
    std::fs::write(
        &unsorted_file,
        serde_json::to_string_pretty(&json!([
            {
                "time": {"numerator": 1, "denominator": 1},
                "value": {"type": "scalar", "value": 0.2}
            },
            {
                "time": {"numerator": 0, "denominator": 1},
                "value": {"type": "scalar", "value": 0.8}
            }
        ]))
        .unwrap(),
    )
    .unwrap();
    err(
        &session,
        &[
            "animation",
            "channel",
            "set-keyframes",
            "mover",
            "intro",
            "--path",
            "opacity",
            "--file",
            &path_str(&unsorted_file),
        ],
        "invalid_argument",
    );
    let empty_file = root.join("empty-keyframes.json");
    std::fs::write(&empty_file, "[]").unwrap();
    err(
        &session,
        &[
            "animation",
            "channel",
            "set-keyframes",
            "mover",
            "intro",
            "--path",
            "opacity",
            "--file",
            &path_str(&empty_file),
        ],
        "invalid_argument",
    );
    let listed = ok(&session, &["animation", "channel", "list", "mover", "intro"]);
    assert_eq!(listed["count"], 2);
    let opacity = listed["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|channel| channel["path"]["channel"] == "opacity")
        .expect("opacity channel");
    assert_eq!(opacity["keyframes"].as_array().unwrap().len(), 2);
    assert_eq!(opacity["modifiers"][0]["type"], "loop");
    assert!(close(
        opacity["keyframes"][0]["value"]["value"].as_f64().unwrap(),
        0.2
    ));
}

#[test]
fn node_query_filters_measured_bounds_and_animation() {
    let session = TestSession::new("m24-node-query");
    create_project(&session, "NodeQuery");
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "200",
            "--height",
            "100",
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
            "group",
            "--id",
            "group",
            "--name",
            "Group Root",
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
            "mover",
            "--parent",
            "group",
            "--name",
            "Mover",
            "--size",
            "20,10",
            "--position",
            "0,0",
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
            "hidden",
            "--name",
            "Hidden",
            "--size",
            "5,5",
            "--visible",
            "false",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "text",
            "--id",
            "title",
            "--parent",
            "group",
            "--name",
            "Title Card",
            "--content",
            "Hello",
            "--font-size",
            "16",
            "--position",
            "10,10",
            "--box-size",
            "auto",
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
            "masked",
            "--name",
            "Masked",
            "--size",
            "10,10",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "mask",
            "add",
            "masked",
            "--id",
            "m1",
            "--shape",
            "rect",
            "--x",
            "0",
            "--y",
            "0",
            "--width",
            "5",
            "--height",
            "5",
        ],
    );
    ok(
        &session,
        &[
            "node",
            "effect",
            "add",
            "masked",
            "--type",
            "blur",
            "--radius",
            "1",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "clip",
            "add",
            "mover",
            "--id",
            "move",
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
            "mover",
            "move",
            "--path",
            "transform.position",
            "--frame",
            "0",
            "--value",
            "0,0",
        ],
    );
    ok(
        &session,
        &[
            "animation",
            "keyframe",
            "add",
            "mover",
            "move",
            "--path",
            "transform.position",
            "--frame",
            "10",
            "--value",
            "100,0",
        ],
    );

    let animated = ok(
        &session,
        &[
            "node",
            "query",
            "--animated",
            "true",
            "--frame",
            "5",
        ],
    );
    assert_eq!(animated["count"], 1);
    let mover = &animated["nodes"][0];
    assert_eq!(mover["id"], "mover");
    assert_eq!(mover["name"], "Mover");
    assert_eq!(mover["kind"], "rect");
    assert_eq!(mover["parent"], "group");
    assert_eq!(mover["child_count"], 0);
    assert_eq!(mover["visible"], true);
    assert_eq!(mover["animated"], true);
    assert_eq!(mover["has_masks"], false);
    assert_eq!(mover["has_effects"], false);
    assert_eq!(mover["anchor_mode"], "legacy");
    assert_eq!(mover["effective_visible"], true);
    assert!(close(mover["opacity"].as_f64().unwrap(), 1.0));
    assert!(close(mover["effective_opacity"].as_f64().unwrap(), 1.0));
    assert!(close(mover["world_bounds"]["x"].as_f64().unwrap(), 50.0));
    assert!(close(mover["world_bounds"]["width"].as_f64().unwrap(), 20.0));
    assert!(mover["text_metrics"].is_null());
    assert_eq!(animated["filters"]["animated"], true);
    assert_eq!(animated["filters"]["frame"], 5);
    assert_eq!(animated["filters"]["fps"], "30/1");

    let hidden = ok(
        &session,
        &["node", "query", "--visible", "false"],
    );
    assert_eq!(hidden["count"], 1);
    assert_eq!(hidden["nodes"][0]["id"], "hidden");
    assert_eq!(hidden["nodes"][0]["effective_visible"], false);

    let masked = ok(
        &session,
        &[
            "node",
            "query",
            "--has-masks",
            "true",
            "--has-effects",
            "true",
        ],
    );
    assert_eq!(masked["count"], 1);
    assert_eq!(masked["nodes"][0]["id"], "masked");
    assert_eq!(masked["nodes"][0]["has_masks"], true);
    assert_eq!(masked["nodes"][0]["has_effects"], true);

    let roots = ok(&session, &["node", "query", "--root"]);
    let root_ids: Vec<&str> = roots["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["id"].as_str().unwrap())
        .collect();
    assert_eq!(root_ids, vec!["group", "hidden", "masked"]);

    let children = ok(&session, &["node", "query", "--parent", "group"]);
    let child_ids: Vec<&str> = children["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["id"].as_str().unwrap())
        .collect();
    assert_eq!(child_ids, vec!["mover", "title"]);

    let titles = ok(
        &session,
        &[
            "node",
            "query",
            "--kind",
            "text",
            "--name-contains",
            "TITLE",
        ],
    );
    assert_eq!(titles["count"], 1);
    let title = &titles["nodes"][0];
    assert_eq!(title["id"], "title");
    assert_eq!(title["kind"], "text");
    assert_eq!(title["has_masks"], false);
    assert_eq!(title["animated"], false);
    assert_eq!(title["text_metrics"]["auto_size"], true);
    assert!(title["text_metrics"]["width"].as_f64().unwrap() > 0.0);

    let still = ok(
        &session,
        &[
            "node",
            "query",
            "--animated",
            "false",
            "--kind",
            "rect",
        ],
    );
    let still_ids: Vec<&str> = still["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|node| node["id"].as_str().unwrap())
        .collect();
    assert!(!still_ids.contains(&"mover"));
    assert!(still_ids.contains(&"hidden"));
    assert!(still_ids.contains(&"masked"));

    err(
        &session,
        &["node", "query", "--fps", "30"],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "query", "--parent", "missing-parent"],
        "not_found",
    );
    err(
        &session,
        &["node", "query", "--kind", "banana"],
        "invalid_argument",
    );
}

#[test]
fn capabilities_new_commands_and_render_flags() {
    let session = TestSession::new("m24-caps");
    let all = global(&session, &["capabilities", "--json"]);
    let commands = all["data"].as_array().expect("capabilities array");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    for name in [
        "codec.gif",
        "codec.webp",
        "codec.mp3",
        "codec.flac",
        "codec.capabilities",
        "node.import",
        "node.query",
        "animation.clip.import",
        "animation.channel.set-keyframes",
    ] {
        assert_eq!(find(name)["implemented"], true, "{name}");
    }
    let codec_caps = find("codec.capabilities");
    assert_eq!(codec_caps["requires_session"], false);
    assert_eq!(codec_caps["mutating"], false);
    assert_eq!(find("codec.gif")["requires_session"], true);
    assert_eq!(find("codec.gif")["mutating"], true);
    let gif_flags = find("codec.gif")["flags"].as_array().unwrap();
    let gif_fps = gif_flags
        .iter()
        .find(|flag| flag["long"] == "fps")
        .expect("gif --fps");
    assert_eq!(gif_fps["default"], "30");
    assert!(gif_flags.iter().any(|flag| flag["long"] == "once" && flag["takes_value"] == false));
    let mp3_flags = find("codec.mp3")["flags"].as_array().unwrap();
    let bitrate = mp3_flags
        .iter()
        .find(|flag| flag["long"] == "bitrate")
        .expect("mp3 --bitrate");
    assert_eq!(bitrate["default"], "192");
    assert_eq!(find("codec.mp3")["requires_session"], true);
    assert_eq!(find("codec.webp")["mutating"], true);
    assert_eq!(find("codec.flac")["mutating"], true);

    let render = find("render.start");
    assert_eq!(render["requires_session"], true);
    assert_eq!(render["mutating"], true);
    let render_flags = render["flags"].as_array().unwrap();
    let dry_run = render_flags
        .iter()
        .find(|flag| flag["long"] == "dry-run")
        .expect("render --dry-run");
    assert_eq!(dry_run["takes_value"], false);
    assert!(render_flags.iter().any(|flag| flag["long"] == "audio-codec" || flag["long"] == "audio-bitrate"));

    let node_import = find("node.import");
    assert_eq!(node_import["requires_session"], true);
    assert_eq!(node_import["mutating"], true);
    let import_flags = node_import["flags"].as_array().unwrap();
    for long in ["parent", "replace", "project"] {
        assert!(
            import_flags.iter().any(|flag| flag["long"] == long),
            "node.import missing --{long}"
        );
    }
    assert!(import_flags.iter().any(|flag| flag["name"] == "file" && flag["positional"] == true));

    let node_query = find("node.query");
    assert_eq!(node_query["requires_session"], true);
    assert_eq!(node_query["mutating"], false);
    let query_flags = node_query["flags"].as_array().unwrap();
    for long in [
        "kind",
        "parent",
        "root",
        "name-contains",
        "visible",
        "animated",
        "has-masks",
        "has-effects",
        "frame",
        "fps",
        "project",
    ] {
        assert!(
            query_flags.iter().any(|flag| flag["long"] == long),
            "node.query missing --{long}"
        );
    }

    let clip_import = find("animation.clip.import");
    assert_eq!(clip_import["requires_session"], true);
    assert_eq!(clip_import["mutating"], true);
    let clip_flags = clip_import["flags"].as_array().unwrap();
    for long in ["file", "replace", "project"] {
        assert!(
            clip_flags.iter().any(|flag| flag["long"] == long),
            "animation.clip.import missing --{long}"
        );
    }
    let set_keyframes = find("animation.channel.set-keyframes");
    assert_eq!(set_keyframes["requires_session"], true);
    assert_eq!(set_keyframes["mutating"], true);
    let keyframe_flags = set_keyframes["flags"].as_array().unwrap();
    for long in ["path", "file", "create", "project"] {
        assert!(
            keyframe_flags.iter().any(|flag| flag["long"] == long),
            "animation.channel.set-keyframes missing --{long}"
        );
    }
}