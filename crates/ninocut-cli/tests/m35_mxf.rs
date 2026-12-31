//! M35 CLI integration coverage for MXF (SMPTE ST 377-1) with VC-3
//! (DNxHD/DNxHR) picture and PCM audio: codec mxf OP1a/OP-Atom profiles and
//! audio, probe, codec frames, codec convert, audio analyze, capabilities
//! metadata, typed errors, and timeline .mxf video/audio assets.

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
fn codec_mxf_op1a_profiles_audio_probe_frames_convert_analyze_capabilities_and_errors() {
    let session = TestSession::new("m35-mxf-cli");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let wav = root.join("tone.wav");
    // 2 frames at 10 fps = 0.2 s -> 9600 sample frames at 48 kHz stereo.
    let original = write_tone_wav(&wav, 48_000, 2, 9_600);

    // Default OP1a profile (hq) with PCM16 audio; audio_codec auto and pcm
    // agree.
    let mxf = root.join("out.mxf");
    let encoded = ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&mxf),
            "--fps",
            "10",
            "--audio",
            &path_str(&wav),
            "--audio-codec",
            "pcm",
        ],
    );
    assert_eq!(encoded["codec"], "mxf");
    assert_eq!(encoded["profile"], "hq");
    assert_eq!(encoded["pattern"], "op1a");
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "10/1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "pcm");
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let mxf_bytes = std::fs::read(&mxf).unwrap();
    assert_eq!(&mxf_bytes[..4], &[0x06, 0x0E, 0x2B, 0x34]);
    assert_eq!(encoded["bytes"].as_u64().unwrap() as usize, mxf_bytes.len());

    let mxf_again = root.join("out-again.mxf");
    let encoded_again = ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&mxf_again),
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
    assert_eq!(encoded_again["pattern"], "op1a");
    assert_eq!(encoded_again["audio_codec"], "pcm");
    assert_eq!(std::fs::read(&mxf_again).unwrap(), mxf_bytes);

    // Silent OP1a output remains silent.
    let silent = root.join("silent.mxf");
    let silent_encoded = ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&silent),
            "--fps",
            "10",
        ],
    );
    assert_eq!(silent_encoded["codec"], "mxf");
    assert_eq!(silent_encoded["profile"], "hq");
    assert_eq!(silent_encoded["pattern"], "op1a");
    assert_eq!(silent_encoded["audio"], false);
    assert!(silent_encoded["audio_codec"].is_null());

    // Every encoder profile produces probeable OP1a MXF output.
    for profile in ["lb", "sq", "hqx", "444"] {
        let profile_mxf = root.join(format!("profile-{profile}.mxf"));
        let profile_encoded = ok(
            &session,
            &[
                "codec",
                "mxf",
                &path_str(&frames_dir),
                &path_str(&profile_mxf),
                "--fps",
                "10",
                "--profile",
                profile,
            ],
        );
        assert_eq!(profile_encoded["codec"], "mxf");
        assert_eq!(profile_encoded["profile"], profile);
        assert_eq!(profile_encoded["pattern"], "op1a");
        assert_eq!(profile_encoded["audio"], false);
        let probed = ok(&session, &["codec", "probe", &path_str(&profile_mxf)]);
        assert_eq!(probed["format"], "mxf");
        assert_eq!(probed["info"]["container"], "mxf");
        assert_eq!(probed["info"]["video_codec"], "dnxhr");
        assert_eq!(probed["info"]["has_video"], true);
        assert_eq!(probed["info"]["has_audio"], false);
        assert_eq!(probed["info"]["width"], 16);
        assert_eq!(probed["info"]["height"], 16);
        assert_eq!(probed["info"]["frame_rate"], json!([10, 1]));
        assert_eq!(probed["info"]["frame_count"], 2);
        assert_eq!(probed["info"]["duration_ms"], 200);
    }

    // OP-Atom is a deterministic single-essence clip-wrapped picture file.
    let atom = root.join("atom.mxf");
    let atom_encoded = ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&atom),
            "--fps",
            "10",
            "--profile",
            "hqx",
            "--op-atom",
        ],
    );
    assert_eq!(atom_encoded["codec"], "mxf");
    assert_eq!(atom_encoded["profile"], "hqx");
    assert_eq!(atom_encoded["pattern"], "op-atom");
    assert_eq!(atom_encoded["audio"], false);
    assert!(atom_encoded["audio_codec"].is_null());
    let atom_bytes = std::fs::read(&atom).unwrap();
    assert_ne!(atom_bytes, std::fs::read(&root.join("profile-hqx.mxf")).unwrap());
    let atom_again = root.join("atom-again.mxf");
    ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&atom_again),
            "--fps",
            "10",
            "--profile",
            "hqx",
            "--op-atom",
        ],
    );
    assert_eq!(std::fs::read(&atom_again).unwrap(), atom_bytes);
    let atom_probe = ok(&session, &["codec", "probe", &path_str(&atom)]);
    assert_eq!(atom_probe["format"], "mxf");
    assert_eq!(atom_probe["info"]["container"], "mxf");
    assert_eq!(atom_probe["info"]["video_codec"], "dnxhr");
    assert_eq!(atom_probe["info"]["width"], 16);
    assert_eq!(atom_probe["info"]["height"], 16);
    assert_eq!(atom_probe["info"]["frame_rate"], json!([10, 1]));
    assert_eq!(atom_probe["info"]["frame_count"], 2);
    assert_eq!(atom_probe["info"]["duration_ms"], 200);
    let atom_frames_dir = root.join("atom-frames");
    let atom_frames = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&atom),
            &path_str(&atom_frames_dir),
        ],
    );
    assert_eq!(atom_frames["format"], "mxf");
    assert_eq!(atom_frames["frames"], 2);
    assert!(atom_frames["audio"].is_null());
    assert!(atom_frames_dir.join("frame-000001.png").is_file());

    // Probe metadata for OP1a video + PCM audio.
    let probed = ok(&session, &["codec", "probe", &path_str(&mxf)]);
    assert_eq!(probed["format"], "mxf");
    let info = &probed["info"];
    assert_eq!(info["container"], "mxf");
    assert_eq!(info["video_codec"], "dnxhr");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([10, 1]));
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["duration_ms"], 200);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_codec"], "pcm");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 2);
    assert_eq!(info["audio_bits_per_sample"], 16);
    assert_eq!(info["audio_sample_frames"], 9_600);
    assert_eq!(info["audio_duration_ms"], 200);

    // codec frames extracts video PNGs and PCM audio WAV.
    let decoded_dir = root.join("decoded");
    let extracted_wav = root.join("extracted.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&mxf),
            &path_str(&decoded_dir),
            "--audio",
            &path_str(&extracted_wav),
        ],
    );
    assert_eq!(decoded["format"], "mxf");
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
    assert!(first_png.rgba()[center] > 120, "MXF decoded red frame");
    assert!(first_png.rgba()[center] > first_png.rgba()[center + 2]);
    assert_eq!(first_png.rgba()[center + 3], 255);
    let second_png = ninocut_codec::decode_png(
        &std::fs::read(decoded_dir.join("frame-000001.png")).unwrap(),
    )
    .unwrap();
    assert!(
        second_png.rgba()[center + 2] > second_png.rgba()[center],
        "MXF decoded blue frame"
    );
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
            &path_str(&mxf),
            &path_str(&converted_wav),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "mxf");
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["sample_rate"], 48_000);
    assert_eq!(converted["channels"], 2);
    assert_eq!(converted["frames"], 9_600);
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
        .contains("MXF file without an audio track"));

    // audio analyze works on MXF PCM16 audio.
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&mxf)]);
    assert_eq!(analyzed["format"], "mxf");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert_eq!(analyzed["analysis"]["frames"], 9_600);
    let silent_analyze = err(
        &session,
        &["audio", "analyze", &path_str(&silent)],
        "invalid_argument",
    );
    assert!(silent_analyze["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("MXF file has no audio stream"));

    // Output extension and audio/profile/pattern flags reject with typed
    // invalid_argument.
    let bad_extension = err(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&root.join("bad.mov")),
        ],
        "invalid_argument",
    );
    assert!(bad_extension["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains(".mxf"));
    let bad_profile = session_output(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&root.join("bad-profile.mxf")),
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
    assert!(!root.join("bad-profile.mxf").exists());

    let op_atom_audio = root.join("atom-audio.mxf");
    let rejected = err(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&op_atom_audio),
            "--op-atom",
            "--audio",
            &path_str(&wav),
        ],
        "invalid_argument",
    );
    let rejected_message = rejected["error"]["message"].as_str().unwrap_or("");
    assert!(rejected_message.contains("--op-atom"), "{rejected_message}");
    assert!(rejected_message.contains("single-essence"), "{rejected_message}");
    assert!(!op_atom_audio.exists());

    let both_patterns = root.join("both-patterns.mxf");
    let conflict = session_output(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&both_patterns),
            "--op1a",
            "--op-atom",
        ],
    );
    assert!(!conflict.status.success());
    let conflict_value = parse(&conflict);
    assert_eq!(conflict_value["ok"], false);
    assert_eq!(conflict_value["command"], "cli");
    assert_eq!(conflict_value["error"]["code"], "invalid_argument");
    assert!(!both_patterns.exists());

    for (index, extra) in [
        vec!["--audio-codec", "aac"],
        vec!["--audio-codec", "heaac"],
        vec!["--audio-bitrate", "128"],
    ]
    .into_iter()
    .enumerate()
    {
        let bad = root.join(format!("bad-audio-{index}.mxf"));
        let bad_text = path_str(&bad);
        let frames_text = path_str(&frames_dir);
        let wav_text = path_str(&wav);
        let mut args = vec![
            "codec",
            "mxf",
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
            "mxf",
            &path_str(&frames_dir),
            &path_str(&root.join("no-audio-codec.mxf")),
            "--audio-codec",
            "pcm",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&root.join("no-audio-bitrate.mxf")),
            "--audio-bitrate",
            "128",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&root.join("op-atom-codec.mxf")),
            "--op-atom",
            "--audio-codec",
            "pcm",
        ],
        "invalid_argument",
    );

    // Capabilities metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let mxf_format = formats
        .iter()
        .find(|entry| entry["name"] == "mxf")
        .expect("mxf format capability");
    assert_eq!(mxf_format["container_format"], "mxf");
    assert_eq!(mxf_format["kind"], "video");
    assert_eq!(mxf_format["extensions"], json!(["mxf"]));
    assert_eq!(mxf_format["encode"], true);
    assert_eq!(mxf_format["decode"], true);
    assert_eq!(
        mxf_format["codecs"],
        json!(["vc3", "dnxhd", "dnxhr", "pcm"])
    );
    assert_eq!(
        mxf_format["limits"]["profiles"],
        json!(["lb", "sq", "hq", "hqx", "444"])
    );
    assert_eq!(mxf_format["limits"]["patterns"], json!(["op1a", "op-atom"]));
    assert_eq!(
        mxf_format["limits"]["codecs"],
        json!(["vc3", "dnxhd", "dnxhr", "pcm16"])
    );
    assert_eq!(mxf_format["limits"]["max_frames"], 100_000);
    assert_eq!(mxf_format["limits"]["max_side"], 16_384);
    assert_eq!(mxf_format["limits"]["max_bytes"], 1_073_741_824u64);
    assert_eq!(mxf_format["limits"]["max_audio_bytes"], 268_435_456u64);
    assert_eq!(mxf_format["limits"]["max_audio_frames"], 64_000_000u64);
    assert_eq!(mxf_format["limits"]["max_decoded_bytes"], 8_589_934_592u64);
    assert_eq!(
        mxf_format["limits"]["audio_sample_rates"],
        "8000..=192000"
    );
    assert_eq!(mxf_format["limits"]["audio_channels"], "1..=8");
    assert_eq!(mxf_format["limits"]["audio_codecs"], json!(["pcm"]));
    let notes = mxf_format["notes"].as_str().expect("mxf notes");
    assert!(notes.contains("MXF"));
    assert!(notes.contains("OP1a"));
    assert!(notes.contains("OP-Atom"));
    assert!(notes.contains("VC-3"));
    assert!(notes.contains("PCM16"));
    assert!(notes.contains("not a render output extension"));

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
    let mxf_command = find("codec.mxf");
    assert_eq!(mxf_command["implemented"], true);
    assert_eq!(mxf_command["requires_session"], true);
    assert_eq!(mxf_command["mutating"], true);
    assert_eq!(flag(mxf_command, "fps")["default"], "30");
    assert_eq!(flag(mxf_command, "profile")["default"], "hq");
    assert_eq!(
        flag(mxf_command, "profile")["possible_values"],
        json!(["lb", "sq", "hq", "hqx", "444"])
    );
    for name in ["audio", "audio-codec", "audio-bitrate"] {
        assert_eq!(flag(mxf_command, name)["takes_value"], true, "{name}");
    }
    for name in ["op1a", "op-atom"] {
        let flag_value = flag(mxf_command, name);
        assert_eq!(flag_value["takes_value"], false, "{name}");
        assert!(flag_value["long"].is_string(), "{name}");
    }
    let global_notes = capabilities["notes"].as_array().expect("notes");
    assert!(global_notes
        .iter()
        .filter_map(Value::as_str)
        .any(|note| note.contains("MXF (.mxf, container_format mxf)")));
}

#[test]
fn timeline_mxf_video_and_pcm_audio_assets_render() {
    let session = TestSession::new("m35-mxf-timeline");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let wav = root.join("tone.wav");
    let original = write_tone_wav(&wav, 48_000, 2, 9_600);
    let mxf = root.join("clip.mxf");
    ok(
        &session,
        &[
            "codec",
            "mxf",
            &path_str(&frames_dir),
            &path_str(&mxf),
            "--fps",
            "10",
            "--audio",
            &path_str(&wav),
        ],
    );

    create_project(&session, "MxfTimeline");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&mxf),
            "--id",
            "clip_mxf",
            "--filename",
            "clip.mxf",
        ],
    );
    assert_eq!(imported["kind"], "video_mxf");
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
            "clip_mxf",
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
            "bed_mxf",
            "--kind",
            "audio",
            "--asset",
            "clip_mxf",
            "--start",
            "0",
            "--duration",
            "0.2",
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
        "MXF timeline audio must decode: {warnings:?}"
    );

    // Rendering from the timeline uses the MXF video frames and PCM16 audio.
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
        "MXF timeline render warnings: {render_warnings:?}"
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
        rendered_png.rgba()[center] > 120
            && rendered_png.rgba()[center] > rendered_png.rgba()[center + 2],
        "timeline MXF video frame was {:?}",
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
