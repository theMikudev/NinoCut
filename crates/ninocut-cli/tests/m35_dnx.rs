//! M35 CLI integration coverage for DNxHD/DNxHR (VC-3) MOV:
//! codec dnx profiles/audio, probe, codec frames, codec convert, audio analyze,
//! capabilities metadata, typed errors, and timeline .mov video/audio assets.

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

fn write_tone_wav(
    path: &Path,
    sample_rate: u32,
    channels: u16,
    frames: usize,
) -> ninocut_codec::AudioBuffer {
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
fn codec_dnx_profiles_audio_probe_frames_convert_analyze_capabilities_and_errors() {
    let session = TestSession::new("m35-dnx-cli");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let wav = root.join("tone.wav");
    let original = write_tone_wav(&wav, 48_000, 2, 12_000);

    // Default profile (hq) with PCM16 audio; audio_codec auto and pcm agree.
    let mov = root.join("out.mov");
    let encoded = ok(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&mov),
            "--fps",
            "10",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
        ],
    );
    assert_eq!(encoded["codec"], "dnx");
    assert_eq!(encoded["profile"], "hq");
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "10/1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "pcm");
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let mov_bytes = std::fs::read(&mov).unwrap();
    assert!(mov_bytes.windows(4).any(|window| window == b"AVdn"));
    assert!(mov_bytes.windows(4).any(|window| window == b"fiel"));
    assert!(mov_bytes.windows(4).any(|window| window == b"colr"));
    assert!(mov_bytes.windows(4).any(|window| window == b"soun"));
    assert!(mov_bytes.windows(4).any(|window| window == b"sowt"));
    assert!(!mov_bytes.windows(4).any(|window| window == b"elst"));

    let mov_again = root.join("out-again.mov");
    let encoded_again = ok(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&mov_again),
            "--fps",
            "10",
            "--profile",
            "hq",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "auto",
        ],
    );
    assert_eq!(encoded_again["profile"], "hq");
    assert_eq!(encoded_again["audio_codec"], "pcm");
    assert_eq!(std::fs::read(&mov_again).unwrap(), mov_bytes);

    // Silent output remains silent.
    let silent = root.join("silent.mov");
    let silent_encoded = ok(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&silent),
            "--fps",
            "10",
        ],
    );
    assert_eq!(silent_encoded["codec"], "dnx");
    assert_eq!(silent_encoded["profile"], "hq");
    assert_eq!(silent_encoded["audio"], false);
    assert!(silent_encoded["audio_codec"].is_null());
    let silent_bytes = std::fs::read(&silent).unwrap();
    assert!(!silent_bytes.windows(4).any(|window| window == b"soun"));

    // Every encoder profile produces probeable DNx MOV output.
    for profile in ["lb", "sq", "hqx", "444"] {
        let profile_mov = root.join(format!("profile-{profile}.mov"));
        let profile_encoded = ok(
            &session,
            &[
                "codec",
                "dnx",
                &path_str(&frames_dir),
                &path_str(&profile_mov),
                "--fps",
                "10",
                "--profile",
                profile,
            ],
        );
        assert_eq!(profile_encoded["codec"], "dnx");
        assert_eq!(profile_encoded["profile"], profile);
        assert_eq!(profile_encoded["audio"], false);
        let probed = ok(&session, &["codec", "probe", &path_str(&profile_mov)]);
        assert_eq!(probed["format"], "dnx");
        assert_eq!(probed["info"]["container"], "dnx");
        assert_eq!(probed["info"]["video_codec"], "dnxhr");
        assert_eq!(probed["info"]["has_video"], true);
        assert_eq!(probed["info"]["has_audio"], false);
        assert_eq!(probed["info"]["width"], 16);
        assert_eq!(probed["info"]["height"], 16);
        assert_eq!(probed["info"]["frame_rate"], json!([10, 1]));
        assert_eq!(probed["info"]["frame_count"], 2);
        assert_eq!(probed["info"]["duration_ms"], 200);
    }

    // High sample rates use the lpcm v2 sound sample entry.
    let wav_96k = root.join("tone-96k.wav");
    let original_96k = write_tone_wav(&wav_96k, 96_000, 2, 4_800);
    let lpcm_mov = root.join("lpcm.mov");
    ok(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&lpcm_mov),
            "--fps",
            "10",
            "--profile",
            "hqx",
            "--audio",
            &path_str(&wav_96k),
        ],
    );
    let lpcm_bytes = std::fs::read(&lpcm_mov).unwrap();
    assert!(lpcm_bytes.windows(4).any(|window| window == b"lpcm"));
    let lpcm_probe = ok(&session, &["codec", "probe", &path_str(&lpcm_mov)]);
    assert_eq!(lpcm_probe["info"]["audio_sample_rate"], 96_000);
    assert_eq!(lpcm_probe["info"]["audio_channels"], 2);
    assert_eq!(lpcm_probe["info"]["audio_sample_frames"], 4_800);
    assert_eq!(lpcm_probe["info"]["audio_duration_ms"], 50);
    let lpcm_wav = root.join("lpcm-extracted.wav");
    ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&lpcm_mov),
            &path_str(&root.join("lpcm-frames")),
            "--audio",
            &path_str(&lpcm_wav),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&lpcm_wav).unwrap()).unwrap(),
        original_96k
    );
    let _ = original_96k;

    // Probe metadata.
    let probed = ok(&session, &["codec", "probe", &path_str(&mov)]);
    assert_eq!(probed["format"], "dnx");
    let info = &probed["info"];
    assert_eq!(info["container"], "dnx");
    assert_eq!(info["video_codec"], "dnxhr");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([10, 1]));
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["duration_ms"], 250);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_codec"], "pcm");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_bits_per_sample"], 16);
    assert_eq!(info["audio_sample_frames"], 12_000);
    assert_eq!(info["audio_duration_ms"], 250);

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
    let first_png = ninocut_codec::decode_png(
        &std::fs::read(decoded_dir.join("frame-000000.png")).unwrap(),
    )
    .unwrap();
    assert_eq!((first_png.width(), first_png.height()), (16, 16));
    let center = (8 * 16 + 8) * 4;
    assert!(first_png.rgba()[center] > 120, "DNx decoded red frame");
    assert!(first_png.rgba()[center] > first_png.rgba()[center + 2]);
    assert_eq!(first_png.rgba()[center + 3], 255);
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&extracted_wav).unwrap()).unwrap(),
        original
    );
    let no_audio = err(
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
    assert!(no_audio["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("audio"));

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
    assert_eq!(converted["input_format"], "dnx");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["frames"], 12_000);
    assert_eq!(
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&converted_wav).unwrap()).unwrap(),
        original
    );
    let silent_convert = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&silent),
            &path_str(&root.join("silent-convert.wav")),
        ],
        "invalid_argument",
    );
    assert!(silent_convert["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("DNx MOV file without an audio track"));

    // audio analyze works on DNx MOV PCM16 audio.
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&mov)]);
    assert_eq!(analyzed["format"], "dnx");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 12_000);
    err(
        &session,
        &["audio", "analyze", &path_str(&silent)],
        "invalid_argument",
    );

    // Output extension and audio flags reject with typed invalid_argument.
    let bad_extension = err(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&root.join("bad.avi")),
        ],
        "invalid_argument",
    );
    assert!(bad_extension["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains(".mov"));
    let bad_profile = session_output(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&root.join("bad-profile.mov")),
            "--profile",
            "nope",
        ],
    );
    assert_eq!(bad_profile.status.code(), Some(2));
    let bad_profile_value = parse(&bad_profile);
    assert_eq!(bad_profile_value["ok"], false);
    assert_eq!(bad_profile_value["command"], "cli");
    assert_eq!(bad_profile_value["error"]["code"], "invalid_argument");
    assert!(bad_profile_value["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("possible values"));
    assert!(!root.join("bad-profile.mov").exists());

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
        let frames_text = path_str(&frames_dir);
        let wav_text = path_str(&wav);
        let mut args = vec![
            "codec",
            "dnx",
            frames_text.as_str(),
            bad_text.as_str(),
            "--audio",
            wav_text.as_str(),
        ];
        args.extend(extra);
        err(&session, &args, "invalid_argument");
        assert!(!bad.exists());
    }
    err(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&root.join("no-audio-codec.mov")),
            "--audio-codec",
            "pcm",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "dnx",
            &path_str(&frames_dir),
            &path_str(&root.join("no-audio-bitrate.mov")),
            "--audio-bitrate",
            "128",
        ],
        "invalid_argument",
    );

    // Capabilities metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let dnx_mov = formats
        .iter()
        .find(|entry| entry["name"] == "dnx-mov")
        .expect("dnx-mov format capability");
    assert_eq!(dnx_mov["container_format"], "dnx");
    assert_eq!(dnx_mov["kind"], "video");
    assert_eq!(dnx_mov["extensions"], json!(["mov"]));
    assert_eq!(dnx_mov["encode"], true);
    assert_eq!(dnx_mov["decode"], true);
    assert_eq!(dnx_mov["limits"]["profiles"], json!(["lb", "sq", "hq", "hqx", "444"]));
    assert_eq!(dnx_mov["limits"]["max_frames"], 100_000);
    assert_eq!(dnx_mov["limits"]["max_side"], 16_384);
    assert_eq!(dnx_mov["limits"]["max_bytes"], 1_073_741_824u64);
    assert_eq!(dnx_mov["limits"]["max_audio_bytes"], 268_435_456u64);
    assert_eq!(dnx_mov["limits"]["max_audio_frames"], 64_000_000u64);
    assert_eq!(dnx_mov["limits"]["audio_sample_rates"], "8000..=192000");
    assert_eq!(dnx_mov["limits"]["audio_channels"], "1..=8");
    assert_eq!(dnx_mov["limits"]["audio_codecs"], json!(["pcm"]));
    let notes = dnx_mov["notes"].as_str().expect("dnx notes");
    assert!(notes.contains("DNxHD"));
    assert!(notes.contains("DNxHR"));
    assert!(notes.contains("AVdn"));
    assert!(notes.contains("AVdh"));
    assert!(notes.contains("PCM16"));
    assert!(notes.contains("sowt"));
    assert!(notes.contains("lpcm"));
    assert!(notes.contains("no edit lists"));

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
    let dnx_command = find("codec.dnx");
    assert_eq!(dnx_command["implemented"], true);
    assert_eq!(dnx_command["requires_session"], true);
    assert_eq!(dnx_command["mutating"], true);
    assert_eq!(flag(dnx_command, "fps")["default"], "30");
    assert_eq!(flag(dnx_command, "profile")["default"], "hq");
    assert_eq!(
        flag(dnx_command, "profile")["possible_values"],
        json!(["lb", "sq", "hq", "hqx", "444"])
    );
    for name in ["audio", "audio-codec", "audio-bitrate"] {
        assert_eq!(flag(dnx_command, name)["takes_value"], true, "{name}");
    }
    let global_notes = capabilities["notes"].as_array().expect("notes");
    assert!(global_notes
        .iter()
        .filter_map(Value::as_str)
        .any(|note| note.contains("DNx MOV (.mov, container_format dnx)")));
}

#[test]
fn timeline_dnx_mov_video_and_pcm_audio_assets_render() {
    let session = TestSession::new("m35-dnx-timeline");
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
            "dnx",
            &path_str(&frames_dir),
            &path_str(&mov),
            "--fps",
            "10",
            "--audio",
            &path_str(&wav),
        ],
    );

    create_project(&session, "DnxTimeline");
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
            "video.main",
            "--kind",
            "video",
        ],
    );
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
            "video.main",
            "--id",
            "shot",
            "--kind",
            "video",
            "--asset",
            "clip_mov",
            "--start",
            "0",
            "--duration",
            "0.2",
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
        "DNx MOV timeline audio must decode: {warnings:?}"
    );

    // Rendering from the timeline uses the DNx video frames and PCM16 audio.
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
    assert_eq!(rendered["format"], "mov");
    assert_eq!(rendered["audio_codec"], "pcm");
    let render_warnings = rendered["warnings"]
        .as_array()
        .expect("render warnings array");
    assert!(
        render_warnings.is_empty(),
        "DNx timeline render warnings: {render_warnings:?}"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&rendered_mov)]);
    assert_eq!(probed["format"], "prores");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["audio_codec"], "pcm");

    let out_frames = root.join("timeline-out-frames");
    let out_wav = root.join("timeline-out.wav");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&rendered_mov),
            &path_str(&out_frames),
            "--audio",
            &path_str(&out_wav),
        ],
    );
    assert_eq!(extracted["frames"], 2);
    let rendered_png = ninocut_codec::decode_png(
        &std::fs::read(out_frames.join("frame-000000.png")).unwrap(),
    )
    .unwrap();
    let center = (8 * 16 + 8) * 4;
    assert!(
        rendered_png.rgba()[center] > 120 && rendered_png.rgba()[center] > rendered_png.rgba()[center + 2],
        "timeline DNx video frame was {:?}",
        &rendered_png.rgba()[center..center + 4]
    );
    let decoded_audio =
        ninocut_codec::decode_wav_pcm16(&std::fs::read(&out_wav).unwrap()).unwrap();
    assert_eq!(decoded_audio.sample_rate(), 48_000);
    assert_eq!(decoded_audio.channels(), 2);
    assert!(decoded_audio
        .samples()
        .iter()
        .any(|sample| i32::from(*sample).abs() > 300));
    let _ = original;
}
