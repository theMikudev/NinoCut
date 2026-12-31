//! M35 CLI integration coverage for raw APV (Advanced Professional Video,
//! RFC 9924 `.apv`): codec apv profiles/aliases/QP, probe, codec frames,
//! codec convert and audio analyze rejection, capabilities metadata, typed
//! errors, editor `video_apv` assets, timeline render, native scene video
//! asset decode, and reference video inspect without FFmpeg.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use ninocut_core::{AssetId, Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_scene::{Node, NodeKind, Scene};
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

fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&pixel);
    }
    ninocut_codec::Frame::new(width, height, rgba).expect("solid frame")
}

fn write_frames(directory: &Path) {
    let frames = vec![
        solid_frame(16, 16, [200, 30, 40, 255]),
        solid_frame(16, 16, [20, 80, 220, 255]),
    ];
    ninocut_codec::write_png_sequence(&frames, directory).expect("write frames");
}

fn primary_payload_offset(bytes: &[u8]) -> usize {
    assert_eq!(&bytes[4..8], b"aPv1");
    let au = &bytes[4..];
    let mut pos = 4usize;
    loop {
        let pbu_size = u32::from_be_bytes(au[pos..pos + 4].try_into().unwrap()) as usize;
        let pbu_type = au[pos + 4];
        if matches!(pbu_type, 1 | 2 | 25) {
            return 4 + pos + 8;
        }
        pos += 4 + pbu_size;
    }
}

fn mutate_payload(bytes: &[u8], offset: usize, value: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let base = primary_payload_offset(&out) + offset;
    out[base..base + value.len()].copy_from_slice(value);
    out
}

fn run_without_ffmpeg(session: &TestSession, empty_path: &Path, args: &[&str]) -> Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .env("PATH", empty_path)
        .env_remove("NINOCUT_FFMPEG")
        .output()
        .expect("run ninocut without FFmpeg")
}

#[test]
fn codec_apv_encode_probe_frames_convert_capabilities_and_errors() {
    let session = TestSession::new("m35-apv-cli");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);

    // Default 422-10 encode with au_size framing and deterministic output.
    let clip = root.join("clip.apv");
    let encoded = ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&clip),
        ],
    );
    assert_eq!(encoded["codec"], "apv");
    assert_eq!(encoded["profile"], "422-10");
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert!(encoded["qp"].is_null());
    let clip_bytes = std::fs::read(&clip).unwrap();
    assert_eq!(encoded["bytes"].as_u64().unwrap() as usize, clip_bytes.len());
    assert_eq!(&clip_bytes[4..8], b"aPv1");
    let first_au_size =
        u32::from_be_bytes(clip_bytes[0..4].try_into().unwrap()) as usize;
    assert!(first_au_size > 4 && first_au_size + 4 < clip_bytes.len());

    let clip_again = root.join("clip-again.apv");
    ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&clip_again),
        ],
    );
    assert_eq!(std::fs::read(&clip_again).unwrap(), clip_bytes);

    // Probe metadata: container apv, video_codec apv, frame_rate null.
    let probed = ok(&session, &["codec", "probe", &path_str(&clip)]);
    assert_eq!(probed["format"], "apv");
    let info = &probed["info"];
    assert_eq!(info["container"], "apv");
    assert_eq!(info["video_codec"], "apv");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert!(info["frame_rate"].is_null());
    assert_eq!(info["frame_count"], 2);
    assert!(info["duration_ms"].is_null());
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);

    // Every RFC 9924 profile encodes and probes with profile_idc ordering.
    let profiles = [
        "422-10", "422-12", "444-10", "444-12", "4444-10", "4444-12", "400-10",
    ];
    for profile in profiles {
        let profile_path = root.join(format!("profile-{profile}.apv"));
        let value = ok(
            &session,
            &[
                "codec",
                "apv",
                &path_str(&frames_dir),
                &path_str(&profile_path),
                "--profile",
                profile,
                "--qp",
                "20",
            ],
        );
        assert_eq!(value["codec"], "apv");
        assert_eq!(value["profile"], profile);
        assert_eq!(value["qp"], 20);
        assert_eq!(value["frames"], 2);
        let profile_probe = ok(&session, &["codec", "probe", &path_str(&profile_path)]);
        assert_eq!(profile_probe["format"], "apv");
        assert_eq!(profile_probe["info"]["container"], "apv");
        assert_eq!(profile_probe["info"]["video_codec"], "apv");
        assert_eq!(profile_probe["info"]["width"], 16);
        assert_eq!(profile_probe["info"]["height"], 16);
        assert!(profile_probe["info"]["frame_rate"].is_null());
        assert_eq!(profile_probe["info"]["frame_count"], 2);
        assert_eq!(profile_probe["info"]["has_video"], true);
        assert_eq!(profile_probe["info"]["has_audio"], false);
    }

    // Profile aliases resolve to the same deterministic encoding.
    for (alias, canonical) in [
        ("APV 444-10", "444-10"),
        ("p422-10", "422-10"),
        ("77", "4444-10"),
    ] {
        let alias_path = root.join(format!("alias-{canonical}.apv"));
        let alias_value = ok(
            &session,
            &[
                "codec",
                "apv",
                &path_str(&frames_dir),
                &path_str(&alias_path),
                "--profile",
                alias,
                "--qp",
                "20",
            ],
        );
        assert_eq!(alias_value["profile"], canonical, "alias {alias}");
        assert_eq!(
            std::fs::read(&alias_path).unwrap(),
            std::fs::read(root.join(format!("profile-{canonical}.apv"))).unwrap(),
            "alias {alias} must match canonical profile bytes"
        );
    }

    // Maximum QP per bit depth is accepted; above-max QP is rejected.
    let qp10 = root.join("qp10.apv");
    let qp10_value = ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&qp10),
            "--profile",
            "422-10",
            "--qp",
            "63",
        ],
    );
    assert_eq!(qp10_value["qp"], 63);
    let qp12 = root.join("qp12.apv");
    let qp12_value = ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&qp12),
            "--profile",
            "422-12",
            "--qp",
            "75",
        ],
    );
    assert_eq!(qp12_value["qp"], 75);
    let bad_qp10 = root.join("bad-qp10.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&bad_qp10),
            "--profile",
            "422-10",
            "--qp",
            "64",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("--qp must be 0..=63"), "{failure}");
    assert!(!bad_qp10.exists());
    let bad_qp12 = root.join("bad-qp12.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&bad_qp12),
            "--profile",
            "444-12",
            "--qp",
            "76",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("--qp must be 0..=75"), "{failure}");
    assert!(!bad_qp12.exists());

    // --fps and audio flags are rejected with invalid_argument.
    let fps_out = root.join("fps.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&fps_out),
            "--fps",
            "30",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("--fps is not supported for APV output"), "{failure}");
    assert!(!fps_out.exists());
    let audio_wav = root.join("tone.wav");
    let audio_out = root.join("audio-flag.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&audio_out),
            "--audio",
            &path_str(&audio_wav),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("does not support audio flags"), "{failure}");
    assert!(!audio_out.exists());
    let codec_out = root.join("audio-codec-flag.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&codec_out),
            "--audio-codec",
            "pcm",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("does not support audio flags"), "{failure}");
    assert!(!codec_out.exists());
    let bitrate_out = root.join("audio-bitrate-flag.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&bitrate_out),
            "--audio-bitrate",
            "128",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("does not support audio flags"), "{failure}");
    assert!(!bitrate_out.exists());

    // Output extension and unknown profile reject with invalid_argument.
    let bad_extension = root.join("bad.mov");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&bad_extension),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains(".apv"), "{failure}");
    assert!(!bad_extension.exists());
    let bad_profile = root.join("bad-profile.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&bad_profile),
            "--profile",
            "nope",
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("unknown APV profile 'nope'"), "{failure}");
    assert!(!bad_profile.exists());

    // 4:2:2 profiles reject odd widths (encode unsupported -> not_implemented);
    // 4:4:4 profiles accept odd widths.
    let odd_dir = root.join("odd");
    let odd_frame = solid_frame(15, 15, [100, 150, 200, 255]);
    ninocut_codec::write_png_sequence(std::slice::from_ref(&odd_frame), &odd_dir)
        .expect("write odd frames");
    let odd_422 = root.join("odd-422.apv");
    let failure = err(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&odd_dir),
            &path_str(&odd_422),
            "--profile",
            "422-10",
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("even width"), "{failure}");
    assert!(!odd_422.exists());
    let odd_444 = root.join("odd-444.apv");
    let odd_value = ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&odd_dir),
            &path_str(&odd_444),
            "--profile",
            "444-10",
        ],
    );
    assert_eq!(odd_value["width"], 15);
    assert_eq!(odd_value["height"], 15);
    let odd_probe = ok(&session, &["codec", "probe", &path_str(&odd_444)]);
    assert_eq!(odd_probe["format"], "apv");
    assert_eq!(odd_probe["info"]["width"], 15);
    assert_eq!(odd_probe["info"]["height"], 15);
    assert_eq!(odd_probe["info"]["frame_count"], 1);

    // codec frames extracts video PNGs and reports format apv with no audio.
    let decoded_dir = root.join("decoded");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip),
            &path_str(&decoded_dir),
        ],
    );
    assert_eq!(decoded["format"], "apv");
    assert_eq!(decoded["frames"], 2);
    assert!(decoded["audio"].is_null());
    assert!(decoded_dir.join("frame-000000.png").is_file());
    assert!(decoded_dir.join("frame-000001.png").is_file());
    let first_png = ninocut_codec::decode_png(
        &std::fs::read(decoded_dir.join("frame-000000.png")).unwrap(),
    )
    .unwrap();
    assert_eq!((first_png.width(), first_png.height()), (16, 16));
    let center = (8 * 16 + 8) * 4;
    assert!(
        first_png.rgba()[center] > 100
            && first_png.rgba()[center] > first_png.rgba()[center + 2] + 30,
        "APV decoded red frame {:?}",
        &first_png.rgba()[center..center + 4]
    );
    assert_eq!(first_png.rgba()[center + 3], 255);
    let second_png = ninocut_codec::decode_png(
        &std::fs::read(decoded_dir.join("frame-000001.png")).unwrap(),
    )
    .unwrap();
    assert!(
        second_png.rgba()[center + 2] > 100
            && second_png.rgba()[center + 2] > second_png.rgba()[center] + 30,
        "APV decoded blue frame {:?}",
        &second_png.rgba()[center..center + 4]
    );

    // A direct 'aPv1' Access Unit (no au_size prefix) probes and decodes as
    // a single frame.
    let direct = root.join("direct.apv");
    std::fs::write(&direct, &clip_bytes[4..4 + first_au_size]).unwrap();
    let direct_probe = ok(&session, &["codec", "probe", &path_str(&direct)]);
    assert_eq!(direct_probe["format"], "apv");
    assert_eq!(direct_probe["info"]["container"], "apv");
    assert_eq!(direct_probe["info"]["video_codec"], "apv");
    assert_eq!(direct_probe["info"]["frame_count"], 1);
    assert_eq!(direct_probe["info"]["width"], 16);
    assert_eq!(direct_probe["info"]["height"], 16);
    let direct_dir = root.join("direct-frames");
    let direct_decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&direct),
            &path_str(&direct_dir),
        ],
    );
    assert_eq!(direct_decoded["frames"], 1);
    assert!(direct_dir.join("frame-000000.png").is_file());

    // codec frames rejects --audio, codec convert and audio analyze reject
    // APV as video-only.
    let audio_frames = root.join("audio-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip),
            &path_str(&audio_frames),
            "--audio",
            &path_str(&audio_wav),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("APV has no audio stream"), "{failure}");
    assert!(!audio_frames.exists());
    let converted = root.join("converted.wav");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&clip),
            &path_str(&converted),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("APV file (video-only, no audio track)"),
        "{failure}"
    );
    assert!(!converted.exists());
    let failure = err(
        &session,
        &["audio", "analyze", &path_str(&clip)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("APV input is video-only"), "{failure}");

    // Truncated, trailing, malformed, and unsupported-profile inputs return
    // typed errors without creating outputs.
    let truncated = root.join("truncated.apv");
    std::fs::write(&truncated, &clip_bytes[..clip_bytes.len() - 1]).unwrap();
    let truncated_frames = root.join("truncated-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&truncated),
            &path_str(&truncated_frames),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("truncated APV bitstream"), "{failure}");
    assert!(!truncated_frames.exists());

    let mut trailing_bytes = clip_bytes.clone();
    trailing_bytes.extend_from_slice(&[0, 1, 2]);
    let trailing = root.join("trailing.apv");
    std::fs::write(&trailing, &trailing_bytes).unwrap();
    let trailing_frames = root.join("trailing-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&trailing),
            &path_str(&trailing_frames),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("truncated APV bitstream"), "{failure}");
    assert!(!trailing_frames.exists());

    let malformed = root.join("malformed.apv");
    std::fs::write(&malformed, [0u8, 0, 0, 0, b'a', b'P', b'v', b'1']).unwrap();
    let malformed_frames = root.join("malformed-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&malformed),
            &path_str(&malformed_frames),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("invalid au_size"), "{failure}");
    assert!(!malformed_frames.exists());

    let unsupported = root.join("unsupported.apv");
    std::fs::write(&unsupported, mutate_payload(&clip_bytes, 0, &[200])).unwrap();
    let unsupported_frames = root.join("unsupported-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&unsupported),
            &path_str(&unsupported_frames),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("profile_idc 200"), "{failure}");
    assert!(!unsupported_frames.exists());

    // codec probe falls back to magic classification without info metadata
    // when the detailed APV probe rejects a malformed or unsupported payload.
    for path in [&truncated, &trailing, &malformed, &unsupported] {
        let fallback = ok(&session, &["codec", "probe", &path_str(path)]);
        assert_eq!(fallback["format"], "apv");
        assert!(fallback["info"].is_null());
    }

    // Capabilities metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let apv_format = formats
        .iter()
        .find(|entry| entry["name"] == "apv")
        .expect("apv format capability");
    assert_eq!(apv_format["container_format"], "apv");
    assert_eq!(apv_format["kind"], "video");
    assert_eq!(apv_format["extensions"], json!(["apv"]));
    assert_eq!(apv_format["encode"], true);
    assert_eq!(apv_format["decode"], true);
    assert_eq!(apv_format["codecs"], json!(["apv"]));
    assert_eq!(apv_format["limits"]["max_frames"], 100_000);
    assert_eq!(apv_format["limits"]["max_side"], 16_384);
    assert_eq!(apv_format["limits"]["max_pixels_per_frame"], 67_108_864);
    assert_eq!(apv_format["limits"]["max_bytes"], 1_073_741_824u64);
    assert_eq!(apv_format["limits"]["max_pbus_per_au"], 4096);
    assert_eq!(apv_format["limits"]["max_decoded_bytes"], 8_589_934_592u64);
    assert_eq!(apv_format["limits"]["profiles"], json!(profiles));
    let notes = apv_format["notes"].as_str().expect("apv notes");
    assert!(notes.contains("APV"));
    assert!(notes.contains("aPv1"));
    assert!(notes.contains("filmcraft-apv"));
    assert!(notes.contains("video_apv"));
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
    let apv_command = find("codec.apv");
    assert_eq!(apv_command["implemented"], true);
    assert_eq!(apv_command["requires_session"], true);
    assert_eq!(apv_command["mutating"], true);
    assert_eq!(flag(apv_command, "profile")["default"], "422-10");
    assert_eq!(flag(apv_command, "qp")["takes_value"], true);
    for name in ["fps", "audio", "audio-codec", "audio-bitrate"] {
        assert_eq!(flag(apv_command, name)["takes_value"], true, "{name}");
    }
    let global_notes = capabilities["notes"].as_array().expect("notes");
    assert!(global_notes
        .iter()
        .filter_map(Value::as_str)
        .any(|note| note.contains("APV (.apv, container_format apv)")));
}

#[test]
fn timeline_apv_video_asset_imports_and_renders() {
    let session = TestSession::new("m35-apv-timeline");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir);
    let clip = root.join("clip.apv");
    ok(
        &session,
        &[
            "codec",
            "apv",
            &path_str(&frames_dir),
            &path_str(&clip),
        ],
    );

    create_project(&session, "ApvTimeline");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&clip),
            "--id",
            "clip_apv",
            "--filename",
            "clip.apv",
        ],
    );
    assert_eq!(imported["kind"], "video_apv");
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
            "clip",
            "add",
            "video.main",
            "--id",
            "shot",
            "--kind",
            "video",
            "--asset",
            "clip_apv",
            "--start",
            "0",
            "--duration",
            "0.2",
        ],
    );

    // Rendering from the timeline decodes the APV video asset natively.
    let rendered_mp4 = root.join("timeline-out.mp4");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&rendered_mp4),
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
    assert_eq!(rendered["format"], "mp4");
    let render_warnings = rendered["warnings"]
        .as_array()
        .expect("render warnings array");
    assert!(
        render_warnings.is_empty(),
        "APV timeline render warnings: {render_warnings:?}"
    );
    let probed = ok(&session, &["codec", "probe", &path_str(&rendered_mp4)]);
    assert_eq!(probed["format"], "mp4");
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);

    let out_frames = root.join("timeline-out-frames");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&rendered_mp4),
            &path_str(&out_frames),
        ],
    );
    assert_eq!(extracted["frames"], 2);
    let first_png = ninocut_codec::decode_png(
        &std::fs::read(out_frames.join("frame-000000.png")).unwrap(),
    )
    .unwrap();
    let center = (8 * 16 + 8) * 4;
    assert!(
        first_png.rgba()[center] > 100
            && first_png.rgba()[center] > first_png.rgba()[center + 2] + 20,
        "timeline APV video frame 0 was {:?}",
        &first_png.rgba()[center..center + 4]
    );
    let second_png = ninocut_codec::decode_png(
        &std::fs::read(out_frames.join("frame-000001.png")).unwrap(),
    )
    .unwrap();
    assert!(
        second_png.rgba()[center + 2] > 100
            && second_png.rgba()[center + 2] > second_png.rgba()[center] + 20,
        "timeline APV video frame 1 was {:?}",
        &second_png.rgba()[center..center + 4]
    );
}

#[test]
fn scene_video_and_reference_apv_decode_without_ffmpeg() {
    let session = TestSession::new("m35-apv-native");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");

    // Scene video asset via Project + engine native decode path.
    let clip_path = root.join("clip.apv");
    let clip_frames = vec![
        solid_frame(16, 16, [255, 0, 0, 255]),
        solid_frame(16, 16, [0, 255, 0, 255]),
        solid_frame(16, 16, [0, 0, 255, 255]),
        solid_frame(16, 16, [255, 255, 0, 255]),
    ];
    let clip_bytes = ninocut_codec::encode_apv(
        &clip_frames,
        ninocut_codec::ApvProfile::P42210,
        Some(10),
    )
    .expect("encode APV fixture");
    std::fs::write(&clip_path, clip_bytes).expect("write APV fixture");

    let asset = AssetId::new("clip").expect("valid asset id");
    let mut project = Project::new("ApvScene", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(asset.clone(), "clip.apv".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("valid node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let first = root.join("frame-0.png");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            first.to_str().expect("output path must be UTF-8"),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        render.status.success(),
        "native APV scene render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&render.stdout),
        String::from_utf8_lossy(&render.stderr)
    );
    let envelope = parse(&render);
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["frames"], 1);
    assert_eq!(envelope["data"]["width"], 16);
    assert_eq!(envelope["data"]["height"], 16);
    let warnings = envelope["data"]["warnings"]
        .as_array()
        .expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert_ne!(code, "scene_video_probe", "unexpected warning: {warning}");
        assert_ne!(code, "scene_video_decode", "unexpected warning: {warning}");
        assert_ne!(code, "unsupported_video", "unexpected warning: {warning}");
        assert_ne!(code, "missing_video_asset", "unexpected warning: {warning}");
    }
    let frame = ninocut_render::Frame::load_png(&first).expect("load frame 0");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[0] > 150 && pixel[2] < 100,
        "frame 0 should show the decoded red APV source frame, got {pixel:?}"
    );

    let second = root.join("frame-2.png");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            second.to_str().expect("output path must be UTF-8"),
            "--frame",
            "2",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        render.status.success(),
        "native APV scene render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&render.stdout),
        String::from_utf8_lossy(&render.stderr)
    );
    let frame = ninocut_render::Frame::load_png(&second).expect("load frame 2");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[2] > 150 && pixel[0] < 100,
        "frame 2 should show the decoded blue APV source frame, got {pixel:?}"
    );
    assert_ne!(
        std::fs::read(&first).expect("read frame 0"),
        std::fs::read(&second).expect("read frame 2"),
        "video frames at different source times must differ"
    );

    // Native inspect --reference video decode for a .apv reference.
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("fill").expect("node id"), Vec2::new(32.0, 32.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("add node");
    let scene_path = root.join("scene.json");
    std::fs::write(
        &scene_path,
        scene.to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    let reference = root.join("reference.apv");
    let reference_frames = vec![
        solid_frame(32, 32, [255, 0, 0, 255]),
        solid_frame(32, 32, [255, 0, 0, 255]),
    ];
    let reference_bytes = ninocut_codec::encode_apv(
        &reference_frames,
        ninocut_codec::ApvProfile::P42210,
        Some(10),
    )
    .expect("encode APV reference");
    std::fs::write(&reference, reference_bytes).expect("write APV reference");

    let inspect = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "inspect",
            "--project",
            scene_path.to_str().expect("scene path must be UTF-8"),
            "--frame",
            "0",
            "--reference",
            reference.to_str().expect("reference path must be UTF-8"),
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        inspect.status.success(),
        "native APV reference inspect failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&inspect.stdout),
        String::from_utf8_lossy(&inspect.stderr)
    );
    let report = parse(&inspect);
    assert_eq!(report["ok"], true);
    let ssim = report["data"]["reference"]["comparison"]["ssim"]
        .as_f64()
        .expect("reference SSIM");
    assert!(ssim > 0.9, "APV video reference SSIM was {ssim}");
}