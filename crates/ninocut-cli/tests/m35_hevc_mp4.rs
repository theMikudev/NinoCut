//! M35 phase 1 CLI coverage: HEVC-in-MP4 encode/probe/decode, codec hevc
//! .mp4 targets, audio variants, render .mp4 --video-codec hevc, and
//! capabilities.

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

fn write_frames(directory: &Path, frames: &[ninocut_codec::Frame]) {
    ninocut_codec::write_png_sequence(frames, directory).expect("write png sequence");
}

fn two_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    let mut pixels = vec![0u8; (width * height) as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            pixels[index] = (x * 200 / width.max(1)) as u8;
            pixels[index + 1] = (y * 200 / height.max(1)) as u8;
            pixels[index + 2] = 120;
            pixels[index + 3] = 255;
        }
    }
    let first = ninocut_codec::Frame::new(width, height, pixels).expect("frame");
    let second = ninocut_codec::Frame::new(
        width,
        height,
        [20u8, 60, 220, 255].repeat((width * height) as usize),
    )
    .expect("frame");
    vec![first, second]
}

fn write_tone_wav(path: &Path, sample_rate: u32, channels: u16, frames: usize) {
    let sample_count = frames * usize::from(channels);
    let samples: Vec<i16> = (0..sample_count)
        .map(|index| {
            let channel = index % usize::from(channels);
            let frame = index / usize::from(channels);
            let time = frame as f32 / sample_rate as f32;
            let frequency = 220.0 + 110.0 * channel as f32;
            ((std::f32::consts::TAU * frequency * time).sin() * 12_000.0) as i16
        })
        .collect();
    let audio = ninocut_codec::AudioBuffer::new(sample_rate, channels, samples)
        .expect("valid audio buffer");
    std::fs::write(path, ninocut_codec::encode_wav_pcm16(&audio).expect("encode wav"))
        .expect("write wav");
}

#[test]
fn m35_hevc_mp4_codec_round_trip_probe_frames_and_errors() {
    let session = TestSession::new("m35-hevc-mp4");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir, &two_frames(16, 16));

    let mp4 = root.join("out.mp4");
    let encoded = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&mp4),
            "--fps", "10", "--quality", "70",
        ],
    );
    assert_eq!(encoded["codec"], "hevc");
    assert_eq!(encoded["container"], "mp4");
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "10/1");
    assert_eq!(encoded["quality"], 70);
    assert_eq!(encoded["audio"], false);
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let bytes = std::fs::read(&mp4).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|window| window == b"hvc1"));
    assert!(bytes.windows(4).any(|window| window == b"hvcC"));
    assert!(bytes.windows(4).any(|window| window == b"mdat"));
    assert!(!bytes.windows(4).any(|window| window == b"avc1"));

    let repeated = root.join("repeat.mp4");
    ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&repeated),
            "--fps", "10", "--quality", "70",
        ],
    );
    assert_eq!(
        std::fs::read(&mp4).unwrap(),
        std::fs::read(&repeated).unwrap(),
        "CLI HEVC MP4 encoding must be deterministic"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&mp4)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["video_codec"], "hevc");
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([10, 1]));
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["duration_ms"], 200);

    let decoded_dir = root.join("decoded");
    let decoded = ok(
        &session,
        &["codec", "frames", &path_str(&mp4), &path_str(&decoded_dir)],
    );
    assert_eq!(decoded["format"], "mp4");
    assert_eq!(decoded["frames"], 2);
    assert_eq!(decoded["width"], 16);
    assert_eq!(decoded["height"], 16);
    assert!(decoded_dir.join("frame-000000.png").is_file());
    assert!(decoded_dir.join("frame-000001.png").is_file());
    let decoded_again = root.join("decoded-again");
    ok(
        &session,
        &["codec", "frames", &path_str(&mp4), &path_str(&decoded_again)],
    );
    for index in 0..2 {
        let name = format!("frame-{index:06}.png");
        assert_eq!(
            std::fs::read(decoded_dir.join(&name)).unwrap(),
            std::fs::read(decoded_again.join(&name)).unwrap(),
            "HEVC MP4 frame decoding must be deterministic"
        );
    }

    // Annex-B target remains available with the same command.
    let annexb = root.join("out.hevc");
    let encoded_annexb = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&annexb),
            "--fps", "10",
        ],
    );
    assert_eq!(encoded_annexb["codec"], "hevc");
    assert!(encoded_annexb.get("container").is_none());
    let annexb_probe = ok(&session, &["codec", "probe", &path_str(&annexb)]);
    assert_eq!(annexb_probe["format"], "hevc");
    assert_eq!(annexb_probe["info"]["video_codec"], "hevc");
    let annexb_frames = root.join("annexb-frames");
    let annexb_decoded = ok(
        &session,
        &["codec", "frames", &path_str(&annexb), &path_str(&annexb_frames)],
    );
    assert_eq!(annexb_decoded["frames"], 2);

    // Typed errors for unsupported targets, audio on Annex-B, bad quality,
    // and malformed/truncated MP4 data.
    err(
        &session,
        &["codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad.avi"))],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad-audio.hevc")),
            "--fps", "10", "--audio", &path_str(&root.join("missing.wav")),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad-bitrate.mp4")),
            "--fps", "10", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad-quality.mp4")),
            "--fps", "10", "--quality", "0",
        ],
        "invalid_argument",
    );
    let truncated = root.join("truncated.mp4");
    std::fs::write(&truncated, &bytes[..bytes.len() - 8]).unwrap();
    err(
        &session,
        &["codec", "frames", &path_str(&truncated), &path_str(&root.join("truncated-frames"))],
        "invalid_argument",
    );
    let mut corrupted = bytes.clone();
    let hvcc = corrupted.windows(4).position(|window| window == b"hvcC").unwrap();
    corrupted[hvcc + 4] = 2;
    let corrupted_path = root.join("corrupted.mp4");
    std::fs::write(&corrupted_path, &corrupted).unwrap();
    err(
        &session,
        &["codec", "frames", &path_str(&corrupted_path), &path_str(&root.join("corrupted-frames"))],
        "invalid_argument",
    );
}

#[test]
fn m35_hevc_mp4_audio_render_and_capabilities() {
    let session = TestSession::new("m35-hevc-mp4-audio");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir, &two_frames(16, 16));
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 1, 4_800);

    let pcm_mp4 = root.join("pcm.mp4");
    let encoded = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&pcm_mp4),
            "--fps", "30", "--audio", &path_str(&tone), "--audio-codec", "pcm",
        ],
    );
    assert_eq!(encoded["audio"], true);
    assert_eq!(encoded["audio_codec"], "pcm");
    let probed = ok(&session, &["codec", "probe", &path_str(&pcm_mp4)]);
    let info = &probed["info"];
    assert_eq!(info["video_codec"], "hevc");
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_codec"], "pcm");
    assert_eq!(info["audio_sample_rate"], 48_000);
    assert_eq!(info["audio_channels"], 1);
    assert_eq!(info["audio_sample_frames"], 4_800);
    assert_eq!(info["audio_duration_ms"], 100);
    let pcm_frames = root.join("pcm-frames");
    let pcm_wav = root.join("pcm-decoded.wav");
    let pcm_decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&pcm_mp4), &path_str(&pcm_frames),
            "--audio", &path_str(&pcm_wav),
        ],
    );
    assert_eq!(pcm_decoded["frames"], 2);
    assert_eq!(
        std::fs::read(&pcm_wav).unwrap(),
        std::fs::read(&tone).unwrap(),
        "PCM16 audio round-trip must preserve WAV bytes"
    );

    let aac_mp4 = root.join("aac.mp4");
    let encoded = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&aac_mp4),
            "--fps", "30", "--audio", &path_str(&tone),
        ],
    );
    assert_eq!(encoded["audio_codec"], "aac");
    assert_eq!(encoded["audio_profile"], "aac_lc");
    let bytes = std::fs::read(&aac_mp4).unwrap();
    assert!(bytes.windows(4).any(|window| window == b"hvc1"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));
    let aac_probe = ok(&session, &["codec", "probe", &path_str(&aac_mp4)]);
    assert_eq!(aac_probe["info"]["video_codec"], "hevc");
    assert_eq!(aac_probe["info"]["audio_profile"], "aac_lc");
    let aac_frames = root.join("aac-frames");
    let aac_wav = root.join("aac-decoded.wav");
    let aac_decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&aac_mp4), &path_str(&aac_frames),
            "--audio", &path_str(&aac_wav),
        ],
    );
    assert_eq!(aac_decoded["frames"], 2);
    assert!(std::fs::read(&aac_wav).unwrap().starts_with(b"RIFF"));

    let heaac_mp4 = root.join("heaac.mp4");
    let encoded = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&heaac_mp4),
            "--fps", "30", "--audio", &path_str(&tone),
            "--audio-codec", "heaac", "--audio-bitrate", "32",
        ],
    );
    assert_eq!(encoded["audio_codec"], "heaac");
    assert_eq!(encoded["audio_profile"], "heaac_v1");
    assert_eq!(encoded["audio_bitrate_kbps"], 32);
    let he_probe = ok(&session, &["codec", "probe", &path_str(&heaac_mp4)]);
    assert_eq!(he_probe["info"]["video_codec"], "hevc");
    assert_eq!(he_probe["info"]["audio_profile"], "heaac_v1");
    let he_frames = root.join("heaac-frames");
    let he_wav = root.join("heaac-decoded.wav");
    let he_decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&heaac_mp4), &path_str(&he_frames),
            "--audio", &path_str(&he_wav),
        ],
    );
    assert_eq!(he_decoded["frames"], 2);
    assert!(std::fs::read(&he_wav).unwrap().starts_with(b"RIFF"));
    let he_audio = ok(
        &session,
        &[
            "codec", "heaac", &path_str(&heaac_mp4), &path_str(&root.join("he-audio.wav")),
        ],
    );
    assert_eq!(he_audio["profile"], "heaac_v1");

    let bad_pcm = root.join("bad-pcm.mp4");
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&bad_pcm),
            "--fps", "30", "--audio", &path_str(&tone),
            "--audio-codec", "pcm", "--audio-bitrate", "64",
        ],
        "invalid_argument",
    );
    assert!(!bad_pcm.exists());
    let bad_heaac = root.join("bad-heaac.mp4");
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&bad_heaac),
            "--fps", "30", "--audio", &path_str(&tone),
            "--audio-codec", "heaac", "--audio-bitrate", "7",
        ],
        "invalid_argument",
    );
    assert!(!bad_heaac.exists());
    let bad_aac = root.join("bad-aac.mp4");
    err(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&bad_aac),
            "--fps", "30", "--audio", &path_str(&tone),
            "--audio-codec", "aac", "--audio-bitrate", "200",
        ],
        "invalid_argument",
    );
    assert!(!bad_aac.exists());

    // Render .mp4 --video-codec hevc (silent and with AAC audio).
    ok(&session, &["project", "create", "HevcRender"]);
    ok(
        &session,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "10"],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "box", "--size", "4,4", "--fill",
            "#ffffff",
        ],
    );
    let silent = root.join("render-hevc.mp4");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&silent), "--frames", "0:4",
            "--fps", "10", "--video-quality", "60", "--video-codec", "hevc",
            "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["video_codec"], "hevc");
    assert_eq!(rendered["frames"], 4);
    let rendered_bytes = std::fs::read(&silent).unwrap();
    assert!(rendered_bytes.windows(4).any(|window| window == b"hvc1"));
    assert!(rendered_bytes.windows(4).any(|window| window == b"hvcC"));
    let rendered_probe = ok(&session, &["codec", "probe", &path_str(&silent)]);
    assert_eq!(rendered_probe["info"]["video_codec"], "hevc");
    assert_eq!(rendered_probe["info"]["frame_count"], 4);
    let rendered_frames = root.join("render-frames");
    let rendered_decoded = ok(
        &session,
        &["codec", "frames", &path_str(&silent), &path_str(&rendered_frames)],
    );
    assert_eq!(rendered_decoded["frames"], 4);

    let with_audio = root.join("render-hevc-audio.mp4");
    let rendered_audio = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&with_audio), "--frames", "0:4",
            "--fps", "10", "--video-quality", "60", "--video-codec", "hevc",
            "--audio", &path_str(&tone), "--backend", "cpu",
        ],
    );
    assert_eq!(rendered_audio["format"], "mp4");
    assert_eq!(rendered_audio["video_codec"], "hevc");
    assert_eq!(rendered_audio["audio_codec"], "aac");
    let with_audio_probe = ok(&session, &["codec", "probe", &path_str(&with_audio)]);
    assert_eq!(with_audio_probe["info"]["video_codec"], "hevc");
    assert_eq!(with_audio_probe["info"]["has_audio"], true);

    let dry_path = root.join("dry-hevc.mp4");
    let plan = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&dry_path), "--frames", "0:2",
            "--fps", "10", "--video-codec", "hevc", "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "mp4");
    assert_eq!(plan["video_codec"], "hevc");
    assert!(!dry_path.exists());

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats");
    let hevc_mp4 = formats
        .iter()
        .find(|entry| entry["name"] == "hevc-mp4")
        .expect("hevc-mp4 format");
    assert_eq!(hevc_mp4["container_format"], "mp4");
    assert_eq!(hevc_mp4["kind"], "video");
    assert_eq!(hevc_mp4["extensions"], json!(["mp4"]));
    assert_eq!(hevc_mp4["encode"], true);
    assert_eq!(hevc_mp4["decode"], true);
    assert!(hevc_mp4["limits"].is_object());
    assert!(hevc_mp4["notes"].as_str().unwrap().contains("hvc1"));
    assert!(hevc_mp4["notes"].as_str().unwrap().contains("hvcC"));
    assert!(formats.iter().any(|entry| entry["name"] == "hevc-annexb"));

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
    let hevc = find("codec.hevc");
    assert_eq!(
        flag(hevc, "audio-codec")["possible_values"],
        json!(["aac", "heaac", "pcm", "opus", "flac"])
    );
    assert_eq!(flag(hevc, "audio-bitrate")["takes_value"], true);
    let render = find("render.start");
    assert!(flag(render, "video-codec")["possible_values"]
        .as_array()
        .unwrap()
        .contains(&json!("hevc")));
}
fn patch_heaac_asc_aot(bytes: &mut [u8], aot: u8) {
    fn descriptor(bytes: &[u8], pos: &mut usize) -> (u8, usize, usize) {
        let tag = bytes[*pos];
        *pos += 1;
        let mut length = 0usize;
        loop {
            let byte = bytes[*pos];
            *pos += 1;
            length = (length << 7) | usize::from(byte & 0x7f);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let start = *pos;
        let end = start + length;
        *pos = end;
        (tag, start, end)
    }

    let esds = bytes
        .windows(4)
        .position(|window| window == b"esds")
        .expect("esds box");
    let mut pos = esds + 4 + 4;
    let (tag, es_start, es_end) = descriptor(bytes, &mut pos);
    assert_eq!(tag, 0x03, "esds must start with an ES descriptor");
    let flags = bytes[es_start + 2];
    let mut inner = es_start + 3;
    if flags & 0x80 != 0 {
        inner += 2;
    }
    if flags & 0x40 != 0 {
        let url_length = usize::from(bytes[inner]);
        inner += 1 + url_length;
    }
    if flags & 0x20 != 0 {
        inner += 2;
    }
    let mut asc = None;
    while inner < es_end {
        let (tag, start, end) = descriptor(bytes, &mut inner);
        if tag == 0x04 {
            let mut nested = start + 13;
            while nested < end {
                let (nested_tag, nested_start, nested_end) = descriptor(bytes, &mut nested);
                if nested_tag == 0x05 {
                    asc = Some((nested_start, nested_end - nested_start));
                }
            }
        }
    }
    let (start, length) = asc.expect("AudioSpecificConfig descriptor");
    assert!(length >= 1);
    assert_eq!(bytes[start] >> 3, 5, "expected HE-AAC v1 AOT 5 ASC");
    bytes[start] = (aot << 3) | (bytes[start] & 0x07);
}

#[test]
fn m35_hevc_hvc1_heaac_v2_probe_reports_media_info() {
    let session = TestSession::new("m35-hevc-heaac-v2-probe");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir, &two_frames(16, 16));
    let tone = root.join("tone-44k-stereo.wav");
    write_tone_wav(&tone, 44_100, 2, 4_800);
    let v1 = root.join("v1.mp4");
    let encoded = ok(
        &session,
        &[
            "codec", "hevc", &path_str(&frames_dir), &path_str(&v1),
            "--fps", "30", "--audio", &path_str(&tone), "--audio-codec", "heaac",
            "--audio-bitrate", "32",
        ],
    );
    assert_eq!(encoded["audio_profile"], "heaac_v1");
    let mut bytes = std::fs::read(&v1).unwrap();
    assert!(bytes.windows(4).any(|window| window == b"hvc1"));
    assert!(bytes.windows(4).any(|window| window == b"mp4a"));
    assert!(bytes.windows(4).any(|window| window == b"esds"));
    patch_heaac_asc_aot(&mut bytes, 29);
    let v2 = root.join("heaac-v2.mp4");
    std::fs::write(&v2, &bytes).unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&v2)]);
    assert_eq!(probed["format"], "mp4");
    let info = &probed["info"];
    assert!(
        info.is_object(),
        "HEVC hvc1 + HE-AAC v2 probe info must not be null: {probed}"
    );
    assert_eq!(info["container"], "mp4");
    assert_eq!(info["video_codec"], "hevc");
    assert_eq!(info["audio_codec"], "aac");
    assert_eq!(info["audio_profile"], "heaac_v2");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([30, 1]));
    assert_eq!(info["frame_count"], 2);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], true);
    assert_eq!(info["audio_sample_rate"], 44_100);
    assert_eq!(info["audio_channels"], 2);
}
