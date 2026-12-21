//! M35 CLI integration coverage for optional PCM16 audio in ProRes MOV:
//! render/codec mux, codec frames/convert extraction, audio analyze, timeline
//! audio from .mov video assets, split determinism, capabilities, and errors.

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
    ok(
        session,
        &[
            "project",
            "update",
            "--width",
            "16",
            "--height",
            "16",
            "--fps",
            "10",
        ],
    );
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) -> ninocut_codec::AudioBuffer {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| {
            let value = ((index as f32 * 0.05).sin() * 10_000.0) as i32
                + ((index as i32 * 29) % 173)
                - 86;
            value.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
    audio
}

fn write_frames(directory: &Path) -> Vec<ninocut_codec::Frame> {
    let frames = vec![
        ninocut_codec::Frame::new(16, 16, [200u8, 30, 40, 255].repeat(256)).expect("frame"),
        ninocut_codec::Frame::new(16, 16, [20u8, 80, 220, 255].repeat(256)).expect("frame"),
    ];
    ninocut_codec::write_png_sequence(&frames, directory).expect("write frames");
    frames
}

#[test]
fn render_prores_mov_audio_silent_split_and_errors() {
    let session = TestSession::new("m35-prores-audio-render");
    let root = session.root.clone();
    create_project(&session, "ProResAudioRender");
    let wav = root.join("tone.wav");
    let original = write_tone_wav(&wav, 48_000, 2, 12_000);

    // Silent MOV output remains silent and unchanged.
    let silent = root.join("silent.mov");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&silent),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mov");
    assert_eq!(rendered["video_codec"], "prores");
    assert!(rendered["audio_codec"].is_null());
    let probed = ok(&session, &["codec", "probe", &path_str(&silent)]);
    assert_eq!(probed["format"], "prores");
    assert_eq!(probed["info"]["video_codec"], "prores");
    assert_eq!(probed["info"]["has_audio"], false);
    assert!(probed["info"]["audio_codec"].is_null());

    // MOV with PCM16 audio via --audio (default/auto and explicit pcm).
    let with_audio = root.join("audio.mov");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&with_audio),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--audio",
            &path_str(&wav),
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mov");
    assert_eq!(rendered["video_codec"], "prores");
    assert_eq!(rendered["audio_codec"], "pcm");
    assert_eq!(rendered["frames"], 4);
    assert!(with_audio.is_file());
    let first_bytes = std::fs::read(&with_audio).expect("read mov audio");
    assert!(first_bytes.windows(4).any(|window| window == b"soun"));
    assert!(first_bytes.windows(4).any(|window| window == b"sowt"));
    assert!(!first_bytes.windows(4).any(|window| window == b"elst"));

    let probed = ok(&session, &["codec", "probe", &path_str(&with_audio)]);
    assert_eq!(probed["format"], "prores");
    let info = &probed["info"];
    assert_eq!(info["container"], "prores");
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["video_codec"], "prores");
    assert_eq!(info["audio_codec"], "pcm");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_bits_per_sample"], 16);
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);
    assert_eq!(info["duration_ms"], 400); // video is 4 frames at 10 fps

    // Deterministic normal render with explicit --audio-codec pcm.
    let again = root.join("audio-again.mov");
    let rendered_again = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&again),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered_again["audio_codec"], "pcm");
    assert_eq!(std::fs::read(&again).unwrap(), first_bytes);

    // Split render with audio produces the same deterministic MOV bytes.
    let split = root.join("audio-split.mov");
    let rendered_split = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&split),
            "--frames",
            "0:4",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered_split["audio_codec"], "pcm");
    assert_eq!(rendered_split["split_jobs"], 2);
    assert_eq!(std::fs::read(&split).unwrap(), first_bytes);
    let split_audio = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&split),
            &path_str(&root.join("split-frames")),
            "--audio",
            &path_str(&root.join("split.wav")),
        ],
    );
    assert_eq!(split_audio["audio"].as_str().is_some(), true);
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(root.join("split.wav")).unwrap()).unwrap(),
        original
    );

    // Unsupported audio codec/bitrate flags are typed invalid_argument.
    for (index, extra) in [
        vec!["--audio-codec", "aac"],
        vec!["--audio-codec", "heaac"],
        vec!["--audio-bitrate", "128"],
    ]
    .into_iter()
    .enumerate()
    {
        let bad = root.join(format!("bad-audio-{index}.mov"));
        let bad_text = path_str(&bad);
        let wav_text = path_str(&wav);
        let mut args = vec![
            "render",
            "start",
            "--output",
            bad_text.as_str(),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--audio",
            wav_text.as_str(),
            "--backend",
            "cpu",
        ];
        args.extend(extra);
        err(&session, &args, "invalid_argument");
        assert!(!bad.exists());
    }
}

#[test]
fn codec_prores_audio_frames_convert_analyze_and_capabilities() {
    let session = TestSession::new("m35-prores-audio-codec");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let wav = root.join("tone.wav");
    let original = write_tone_wav(&wav, 48_000, 2, 12_000);

    let mov = root.join("out.mov");
    let encoded = ok(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&mov),
            "--fps",
            "10",
            "--profile",
            "422hq",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
        ],
    );
    assert_eq!(encoded["codec"], "prores");
    assert_eq!(encoded["profile"], "422hq");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "pcm");
    let mov_bytes = std::fs::read(&mov).unwrap();
    assert!(mov_bytes.windows(4).any(|window| window == b"soun"));
    let mov_again = root.join("out-again.mov");
    ok(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&mov_again),
            "--fps",
            "10",
            "--profile",
            "422hq",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
        ],
    );
    assert_eq!(std::fs::read(&mov_again).unwrap(), mov_bytes);

    // Silent codec prores stays silent.
    let silent = root.join("silent.mov");
    let silent_encoded = ok(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&silent),
            "--fps",
            "10",
        ],
    );
    assert_eq!(silent_encoded["audio"], false);

    // Reject unsupported audio flags for codec prores.
    err(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&root.join("bad-codec.mov")),
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "aac",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&root.join("bad-bitrate.mov")),
            "--audio",
            &path_str(&wav),
            "--audio-bitrate",
            "128",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&root.join("no-audio-codec.mov")),
            "--audio-codec",
            "pcm",
        ],
        "invalid_argument",
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&mov)]);
    assert_eq!(probed["format"], "prores");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_bits_per_sample"], 16);
    assert_eq!(probed["info"]["audio_sample_frames"], 12_000);
    assert_eq!(probed["info"]["audio_duration_ms"], 250);
    assert_eq!(probed["info"]["duration_ms"], 250);

    // codec frames extracts video PNGs and PCM audio WAV.
    let decoded_dir = root.join("decoded");
    let extracted_wav = root.join("extracted.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&mov),
            &path_str(&decoded_dir),
            "--audio",
            &path_str(&extracted_wav),
        ],
    );
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["audio"].as_str().is_some(), true);
    assert!(decoded_dir.join("frame-000000.png").is_file());
    assert!(decoded_dir.join("frame-000001.png").is_file());
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&extracted_wav).unwrap()).unwrap(),
        original
    );
    err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&silent),
            &path_str(&root.join("silent-frames")),
            "--audio",
            &path_str(&root.join("silent.wav")),
        ],
        "not_found",
    );

    // codec convert audio extraction.
    let converted_wav = root.join("converted.wav");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&mov),
            &path_str(&converted_wav),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "prores");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["frames"], 12_000);
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&converted_wav).unwrap()).unwrap(),
        original
    );
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&silent),
            &path_str(&root.join("silent-convert.wav")),
        ],
        "invalid_argument",
    );

    // audio analyze works on ProRes MOV audio.
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&mov)]);
    assert_eq!(analyzed["format"], "prores");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 12_000);
    err(
        &session,
        &["audio", "analyze", &path_str(&silent)],
        "invalid_argument",
    );

    // Capabilities metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let prores_mov = formats
        .iter()
        .find(|entry| entry["name"] == "prores-mov")
        .expect("prores-mov format capability");
    assert_eq!(prores_mov["container_format"], "prores");
    assert_eq!(prores_mov["kind"], "video");
    assert_eq!(prores_mov["extensions"], json!(["mov"]));
    assert_eq!(prores_mov["limits"]["audio_codecs"], json!(["pcm"]));
    assert_eq!(prores_mov["limits"]["audio_channels"], "1..=8");
    assert_eq!(prores_mov["limits"]["audio_sample_rates"], "8000..=192000");
    assert_eq!(prores_mov["limits"]["max_audio_frames"], 64_000_000u64);
    assert_eq!(prores_mov["limits"]["max_audio_bytes"], 268_435_456u64);
    let notes = prores_mov["notes"].as_str().expect("prores notes");
    assert!(notes.contains("PCM16"));
    assert!(notes.contains("sowt"));
    assert!(notes.contains("lpcm"));
    assert!(notes.contains("no edit lists"));
    assert!(notes.contains("AAC"));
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
    let prores_command = find("codec.prores");
    assert_eq!(flag(prores_command, "audio")["takes_value"], true);
    assert_eq!(flag(prores_command, "audio-codec")["takes_value"], true);
    assert_eq!(flag(prores_command, "audio-bitrate")["takes_value"], true);
    let render = find("render.start");
    assert_eq!(
        flag(render, "audio-codec")["possible_values"],
        json!(["auto", "aac", "heaac", "pcm", "opus", "flac"])
    );
    assert!(
        flag(render, "audio")["help"]
            .as_str()
            .unwrap_or("")
            .contains("MOV")
    );
    let global_notes = capabilities["notes"].as_array().expect("notes");
    assert!(global_notes
        .iter()
        .filter_map(Value::as_str)
        .any(|note| note.contains("ProRes MOV (.mov) carries optional PCM16")));
}

#[test]
fn timeline_mov_video_asset_decodes_pcm16_audio() {
    let session = TestSession::new("m35-prores-audio-timeline");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let wav = root.join("tone.wav");
    let original = write_tone_wav(&wav, 48_000, 2, 12_000);
    let mov = root.join("clip.mov");
    ok(
        &session,
        &[
            "codec",
            "prores",
            &path_str(&frames_dir),
            &path_str(&mov),
            "--fps",
            "10",
            "--audio",
            &path_str(&wav),
        ],
    );

    create_project(&session, "ProResAudioTimeline");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&mov),
            "--id",
            "clip_mov",
            "--filename",
            "clip.mov",
        ],
    );
    assert_eq!(imported["kind"], "video_mov");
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
            "bed_mov",
            "--kind",
            "audio",
            "--asset",
            "clip_mov",
            "--start",
            "0",
            "--duration",
            "0.25",
        ],
    );
    let report = ok(&session, &["timeline", "audio"]);
    assert_eq!(report["clip_count"], 1);
    assert!(report["missing_assets"].as_array().unwrap().is_empty());
    let clip = &report["clips"][0];
    assert_eq!(clip["asset_available"], true);
    let warnings = report["warnings"].as_array().unwrap();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"] == "timeline_audio_decode"),
        "ProRes MOV timeline audio must decode: {warnings:?}"
    );

    // Rendering from the timeline muxes the decoded .mov audio into out.mov.
    let rendered_mov = root.join("timeline-out.mov");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&rendered_mov),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--width",
            "16",
            "--height",
            "16",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["audio_codec"], "pcm");
    let probed = ok(&session, &["codec", "probe", &path_str(&rendered_mov)]);
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    let extracted = root.join("timeline-out.wav");
    ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&rendered_mov),
            &path_str(&root.join("timeline-out-frames")),
            "--audio",
            &path_str(&extracted),
        ],
    );
    let decoded_audio =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&extracted).unwrap()).unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert!(decoded_audio.samples().iter().any(|sample| *sample != 0));
    let _ = original;
}
