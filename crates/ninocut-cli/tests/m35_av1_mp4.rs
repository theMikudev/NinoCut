//! M35 CLI integration coverage: AV1-in-MP4 codec av1 .mp4 encode (silent and
//! PCM/AAC-LC/HE-AAC audio), probe, frames extraction, render .mp4
//! --video-codec av1, scene video assets, and capabilities.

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

fn ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session_output(session, args);
    let value = common::json(&output);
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
    let value = common::json(&output);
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
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected error envelope: {value}");
    value["data"].clone()
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn three_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    let mut frames = Vec::new();
    for phase in 0..3u32 {
        let mut pixels = vec![0u8; (width * height) as usize * 4];
        for y in 0..height {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                pixels[index] = ((x * 255 / width.max(1)) as u8).wrapping_add((phase * 40) as u8);
                pixels[index + 1] =
                    ((y * 255 / height.max(1)) as u8).wrapping_add((phase * 20) as u8);
                pixels[index + 2] = if (x + y + phase) % 2 == 0 { 190 } else { 60 };
                pixels[index + 3] = 255;
            }
        }
        frames.push(ninocut_codec::Frame::new(width, height, pixels).expect("frame"));
    }
    frames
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

fn create_project(session: &TestSession) -> PathBuf {
    let created = ok(session, &["project", "create", "M35AV1MP4"]);
    let project = PathBuf::from(created["project"].as_str().unwrap());
    ok(
        session,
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
        session,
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
        ],
    );
    project
}

#[test]
fn m35_av1_mp4_codec_encode_probe_frames_and_audio() {
    let session = TestSession::new("m35-av1-mp4-codec");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    let frames = three_frames(17, 9);
    ninocut_codec::write_png_sequence(&frames, &frames_dir).expect("write png sequence");
    let wav = root.join("audio.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);

    let silent = root.join("silent.mp4");
    let encoded = ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&silent).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["container"], "mp4");
    assert_eq!(encoded["frames"], 3);
    assert_eq!(encoded["width"], 17);
    assert_eq!(encoded["height"], 9);
    assert_eq!(encoded["fps"], "24/1");
    assert_eq!(encoded["quality"], 70);
    assert_eq!(encoded["audio"], false);
    assert!(encoded["audio_codec"].is_null());
    let bytes = std::fs::read(&silent).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert_eq!(&bytes[8..12], b"isom");
    assert!(find_subslice(&bytes, b"mp42").is_some());
    assert!(find_subslice(&bytes, b"av01").is_some());
    assert!(find_subslice(&bytes, b"av1C").is_some());
    assert!(find_subslice(&bytes, b"colr").is_some());
    assert!(find_subslice(&bytes, b"mdat").is_some());
    assert!(find_subslice(&bytes, b"avc1").is_none());
    assert!(find_subslice(&bytes, b"hvc1").is_none());
    assert!(find_subslice(&bytes, b"hvcC").is_none());

    let silent_again = root.join("silent-again.mp4");
    ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&silent_again).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
        ],
    );
    assert_eq!(bytes, std::fs::read(&silent_again).unwrap());

    let probed = ok(&session, &["codec", "probe", path_str(&silent).as_str()]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["video_codec"], "av1");
    assert_eq!(info["width"], 17);
    assert_eq!(info["height"], 9);
    assert_eq!(info["frame_count"], 3);
    assert_eq!(info["frame_rate"], json!([24, 1]));
    assert_eq!(info["duration_ms"], 125);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);
    assert!(info["audio_codec"].is_null());

    let decode_dir = root.join("decoded");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&decode_dir).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert_eq!(decoded["format"], "mp4");
    assert_eq!(decoded["width"], 17);
    assert_eq!(decoded["height"], 9);
    assert!(decode_dir.join("frame-000000.png").is_file());
    assert!(decode_dir.join("frame-000002.png").is_file());
    let decode_dir_again = root.join("decoded-again");
    ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&decode_dir_again).as_str(),
        ],
    );
    assert_eq!(
        std::fs::read(decode_dir.join("frame-000001.png")).unwrap(),
        std::fs::read(decode_dir_again.join("frame-000001.png")).unwrap()
    );

    // PCM16 audio round-trips byte-identically.
    let pcm = root.join("pcm.mp4");
    let encoded = ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&pcm).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "pcm",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["container"], "mp4");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "pcm");
    let pcm_bytes = std::fs::read(&pcm).unwrap();
    assert!(find_subslice(&pcm_bytes, b"av01").is_some());
    assert!(find_subslice(&pcm_bytes, b"sowt").is_some());
    let probed = ok(&session, &["codec", "probe", path_str(&pcm).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_codec"], "pcm");
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    assert_eq!(probed["info"]["audio_channels"], 2);
    let pcm_frames = root.join("pcm-frames");
    let pcm_wav = root.join("pcm-decoded.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&pcm).as_str(),
            path_str(&pcm_frames).as_str(),
            "--audio",
            path_str(&pcm_wav).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert_eq!(decoded["audio"], common::display_canonical(&pcm_wav));
    assert_eq!(
        std::fs::read(&pcm_wav).unwrap(),
        std::fs::read(&wav).unwrap(),
        "PCM16 audio round-trip must preserve WAV bytes"
    );

    // AAC-LC audio with extraction and audio analyze.
    let aac = root.join("aac.mp4");
    let encoded = ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&aac).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "aac",
            "--audio-bitrate",
            "64",
        ],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "aac");
    assert_eq!(encoded["audio_profile"], "aac_lc");
    assert_eq!(encoded["audio_bitrate_kbps"], 64);
    let aac_bytes = std::fs::read(&aac).unwrap();
    assert!(find_subslice(&aac_bytes, b"av01").is_some());
    assert!(find_subslice(&aac_bytes, b"mp4a").is_some());
    assert!(find_subslice(&aac_bytes, b"esds").is_some());
    let aac_again = root.join("aac-again.mp4");
    ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&aac_again).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "aac",
            "--audio-bitrate",
            "64",
        ],
    );
    assert_eq!(aac_bytes, std::fs::read(&aac_again).unwrap());
    let probed = ok(&session, &["codec", "probe", path_str(&aac).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_codec"], "aac");
    assert_eq!(probed["info"]["audio_profile"], "aac_lc");
    assert_eq!(probed["info"]["has_audio"], true);
    let aac_frames = root.join("aac-frames");
    let aac_wav = root.join("aac-decoded.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&aac).as_str(),
            path_str(&aac_frames).as_str(),
            "--audio",
            path_str(&aac_wav).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert!(std::fs::read(&aac_wav).unwrap().starts_with(b"RIFF"));
    let analyzed = ok(&session, &["audio", "analyze", path_str(&aac).as_str()]);
    assert_eq!(analyzed["format"], "mp4");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);
    let converted_wav = root.join("converted.wav");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            path_str(&aac).as_str(),
            path_str(&converted_wav).as_str(),
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "mp4");
    assert_eq!(converted["output_format"], "wav");
    assert!(std::fs::read(&converted_wav).unwrap().starts_with(b"RIFF"));

    // HE-AAC v1 audio.
    let heaac = root.join("heaac.mp4");
    let encoded = ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&heaac).as_str(),
            "--fps",
            "24",
            "--quality",
            "70",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "heaac",
            "--audio-bitrate",
            "32",
        ],
    );
    assert_eq!(encoded["audio_codec"], "heaac");
    assert_eq!(encoded["audio_profile"], "heaac_v1");
    assert_eq!(encoded["audio_bitrate_kbps"], 32);
    let he_probe = ok(&session, &["codec", "probe", path_str(&heaac).as_str()]);
    assert_eq!(he_probe["info"]["video_codec"], "av1");
    assert_eq!(he_probe["info"]["audio_profile"], "heaac_v1");
    let he_frames = root.join("heaac-frames");
    let he_wav = root.join("heaac-decoded.wav");
    let he_decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&heaac).as_str(),
            path_str(&he_frames).as_str(),
            "--audio",
            path_str(&he_wav).as_str(),
        ],
    );
    assert_eq!(he_decoded["frames"], 3);
    assert!(std::fs::read(&he_wav).unwrap().starts_with(b"RIFF"));
    let analyzed = ok(&session, &["audio", "analyze", path_str(&heaac).as_str()]);
    assert_eq!(analyzed["format"], "mp4");
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);

    // Existing .ivf and .webm targets remain available and reject audio flags.
    let av1_webm = root.join("av1-direct.webm");
    ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&av1_webm).as_str(),
            "--fps",
            "24",
        ],
    );
    assert!(find_subslice(&std::fs::read(&av1_webm).unwrap(), b"V_AV1").is_some());
    let av1_ivf = root.join("av1-direct.ivf");
    ok(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&av1_ivf).as_str(),
            "--fps",
            "24",
        ],
    );
    assert_eq!(&std::fs::read(&av1_ivf).unwrap()[8..12], b"AV01");
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("aud-webm.webm")).as_str(),
            "--audio",
            path_str(&wav).as_str(),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("aud-ivf.ivf")).as_str(),
            "--audio",
            path_str(&wav).as_str(),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad.avi")).as_str(),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad-bitrate.mp4")).as_str(),
            "--audio-bitrate",
            "64",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad-pcm.mp4")).as_str(),
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "pcm",
            "--audio-bitrate",
            "64",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad-aac.mp4")).as_str(),
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "aac",
            "--audio-bitrate",
            "200",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec",
            "av1",
            path_str(&frames_dir).as_str(),
            path_str(&root.join("bad-heaac.mp4")).as_str(),
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "heaac",
            "--audio-bitrate",
            "7",
        ],
        "invalid_argument",
    );

    let truncated = root.join("truncated.mp4");
    std::fs::write(&truncated, &bytes[..bytes.len() - 8]).unwrap();
    err(
        &session,
        &[
            "codec",
            "frames",
            path_str(&truncated).as_str(),
            path_str(&root.join("truncated-frames")).as_str(),
        ],
        "invalid_argument",
    );
    let mut ten_bit = bytes.clone();
    let av1c = find_subslice(&ten_bit, b"av1C").unwrap() + 4;
    ten_bit[av1c + 2] |= 0x40;
    let ten_bit_path = root.join("ten-bit.mp4");
    std::fs::write(&ten_bit_path, &ten_bit).unwrap();
    err(
        &session,
        &[
            "codec",
            "frames",
            path_str(&ten_bit_path).as_str(),
            path_str(&root.join("ten-bit-frames")).as_str(),
        ],
        "not_implemented",
    );
}

#[test]
fn m35_av1_mp4_render_probe_split_audio_and_capabilities() {
    let session = TestSession::new("m35-av1-mp4-render");
    create_project(&session);
    let root = session.root.clone();
    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats");
    let entry = formats
        .iter()
        .find(|entry| entry["name"] == "av1-mp4")
        .expect("missing av1-mp4 format");
    assert_eq!(entry["container_format"], "mp4");
    assert_eq!(entry["kind"], "video");
    assert_eq!(entry["extensions"], json!(["mp4"]));
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    let notes = entry["notes"].as_str().unwrap();
    assert!(notes.contains("av01"), "{notes}");
    assert!(notes.contains("av1C"), "{notes}");
    assert!(notes.contains("colr"), "{notes}");
    assert!(notes.contains("configOBUs"), "{notes}");
    assert!(notes.contains("AAC-LC"), "{notes}");
    assert!(entry["limits"].is_object());
    let commands = global_ok(&session, &["capabilities"]);
    let entries = commands.as_array().expect("capabilities array");
    let find_command = |name: &str| {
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
    let av1_command = find_command("codec.av1");
    assert_eq!(
        flag(av1_command, "audio-codec")["possible_values"],
        json!(["aac", "heaac", "pcm", "opus", "flac"])
    );
    assert_eq!(flag(av1_command, "audio-bitrate")["takes_value"], true);
    let render = find_command("render.start");
    let render_codec = flag(render, "video-codec");
    assert_eq!(
        render_codec["possible_values"],
        json!(["auto", "vp8", "av1", "hevc", "h264", "vp9"])
    );
    let help = render_codec["help"].as_str().unwrap();
    assert!(help.contains(".mp4"), "{help}");
    assert!(help.contains(".webm"), "{help}");

    // Silent AV1-in-MP4 render and deterministic decode.
    let silent = root.join("render-av1.mp4");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&silent).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["video_codec"], "av1");
    assert_eq!(rendered["frames"], 3);
    assert!(rendered["audio_codec"].is_null());
    let silent_bytes = std::fs::read(&silent).unwrap();
    assert!(find_subslice(&silent_bytes, b"av01").is_some());
    assert!(find_subslice(&silent_bytes, b"av1C").is_some());
    assert!(find_subslice(&silent_bytes, b"colr").is_some());
    assert!(find_subslice(&silent_bytes, b"mp42").is_some());
    assert!(find_subslice(&silent_bytes, b"avc1").is_none());
    assert!(find_subslice(&silent_bytes, b"hvc1").is_none());
    let probed = ok(&session, &["codec", "probe", path_str(&silent).as_str()]);
    assert_eq!(probed["format"], "mp4");
    assert_eq!(probed["info"]["container"], "mp4");
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["width"], 8);
    assert_eq!(probed["info"]["height"], 8);
    assert_eq!(probed["info"]["frame_count"], 3);
    assert_eq!(probed["info"]["frame_rate"], json!([10, 1]));
    assert_eq!(probed["info"]["duration_ms"], 300);
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&silent).as_str(),
            path_str(&root.join("render-decoded")).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);

    // Split worker output matches single-process bytes.
    let split = root.join("render-av1-split.mp4");
    let split_rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&split).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--split",
            "2",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(split_rendered["video_codec"], "av1");
    assert_eq!(split_rendered["split_jobs"], 2);
    assert_eq!(silent_bytes, std::fs::read(&split).unwrap());

    // AV1 + AAC render with audio.
    let with_audio = root.join("render-av1-aac.mp4");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&with_audio).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-bitrate",
            "64",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["video_codec"], "av1");
    assert_eq!(rendered["audio_codec"], "aac");
    let probed = ok(&session, &["codec", "probe", path_str(&with_audio).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_codec"], "aac");
    assert_eq!(probed["info"]["audio_profile"], "aac_lc");
    assert_eq!(probed["info"]["has_audio"], true);
    let audio_frames = root.join("render-audio-frames");
    let audio_wav = root.join("render-audio.wav");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            path_str(&with_audio).as_str(),
            path_str(&audio_frames).as_str(),
            "--audio",
            path_str(&audio_wav).as_str(),
        ],
    );
    assert_eq!(decoded["frames"], 3);
    assert!(std::fs::read(&audio_wav).unwrap().starts_with(b"RIFF"));

    // AV1 + HE-AAC render with audio.
    let with_heaac = root.join("render-av1-heaac.mp4");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&with_heaac).as_str(),
            "--frames",
            "0:3",
            "--fps",
            "10",
            "--video-quality",
            "70",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--audio-codec",
            "heaac",
            "--audio-bitrate",
            "32",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["audio_codec"], "heaac");
    let probed = ok(&session, &["codec", "probe", path_str(&with_heaac).as_str()]);
    assert_eq!(probed["info"]["video_codec"], "av1");
    assert_eq!(probed["info"]["audio_profile"], "heaac_v1");

    let plan_path = root.join("plan-av1.mp4");
    let plan = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            path_str(&plan_path).as_str(),
            "--frames",
            "0:2",
            "--fps",
            "10",
            "--video-codec",
            "av1",
            "--audio",
            path_str(&wav).as_str(),
            "--dry-run",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "mp4");
    assert_eq!(plan["video_codec"], "av1");
    assert_eq!(plan["audio_plan"]["codec"], "aac");
    assert!(!plan_path.exists());

    for (extension, value) in [("mov", "av1"), ("webm", "hevc"), ("mp4", "vp8")] {
        let output_path = root.join(format!("bad-{extension}-{value}.{extension}"));
        let failure = err(
            &session,
            &[
                "render",
                "start",
                "--output",
                path_str(&output_path).as_str(),
                "--frames",
                "0:2",
                "--fps",
                "10",
                "--video-codec",
                value,
                "--backend",
                "cpu",
            ],
            "invalid_argument",
        );
        assert!(failure["error"]["message"].as_str().is_some());
        assert!(!output_path.exists());
    }
}

#[test]
fn m35_av1_mp4_scene_video_asset_decodes() {
    use ninocut_core::{AssetId, NodeId, Vec2};
    use ninocut_engine::Project;
    use ninocut_render::Frame;
    use ninocut_scene::{Node, NodeKind};

    let session = TestSession::new("m35-av1-mp4-scene-video");
    let root = session.root.clone();
    std::fs::create_dir_all(root.join("assets")).expect("create asset directory");
    let video_path = root.join("assets").join("clip.mp4");
    let mut codec_frames = Vec::new();
    for _ in 0..6 {
        let mut rgba = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            rgba.extend_from_slice(&[220u8, 30, 30, 255]);
        }
        codec_frames.push(ninocut_codec::Frame::new(16, 16, rgba).expect("source frame"));
    }
    let video_bytes =
        ninocut_codec::encode_av1_mp4(&codec_frames, 10, 1, 90, None).expect("encode clip");
    std::fs::write(&video_path, video_bytes).expect("write source video");

    let asset = AssetId::new("clip").expect("valid asset id");
    let mut project = Project::new("SceneAV1MP4", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(asset.clone(), "assets/clip.mp4".to_string());
    project
        .scene
        .add_node(Node::new(
            NodeId::new("video").expect("valid node id"),
            NodeKind::video(asset, Vec2::new(16.0, 16.0)),
        ))
        .expect("add video node");
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let output = root.join("frame.png");
    let response = ok(
        &session,
        &[
            "render",
            "start",
            path_str(&project_path).as_str(),
            "--output",
            path_str(&output).as_str(),
            "--frame",
            "3",
            "--backend",
            "cpu",
        ],
    );
    let warnings = response["warnings"]
        .as_array()
        .expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert_ne!(code, "unsupported_video", "unexpected warning: {warning}");
        assert_ne!(code, "missing_video_asset", "unexpected warning: {warning}");
        assert_ne!(code, "scene_video_decode", "unexpected warning: {warning}");
    }
    let frame = Frame::load_png(&output).expect("load rendered frame");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[0] > 180 && pixel[1] < 100 && pixel[2] < 100,
        "frame should show decoded red AV1 MP4 source frame, got {pixel:?}"
    );
    assert_eq!(pixel[3], 255);
}
