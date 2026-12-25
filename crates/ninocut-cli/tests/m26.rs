//! M26 CLI integration coverage: new codecs, capabilities/hardware, music
//! arranger, dynamic mastering, render mastering, and all-format split.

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

fn write_frames(directory: &Path, frames: &[ninocut_codec::Frame]) {
    ninocut_codec::write_png_sequence(frames, directory).expect("write png sequence");
}

fn two_frames(width: u32, height: u32) -> Vec<ninocut_codec::Frame> {
    let first = ninocut_codec::Frame::new(
        width,
        height,
        [220u8, 40, 30, 255].repeat((width * height) as usize),
    )
    .expect("frame");
    let second = ninocut_codec::Frame::new(
        width,
        height,
        [20u8, 60, 220, 255].repeat((width * height) as usize),
    )
    .expect("frame");
    vec![first, second]
}

fn assert_no_temp_split_dirs(session: &TestSession) {
    let work = session.root.join(".ninocut").join("tmp");
    if work.is_dir() {
        assert!(
            std::fs::read_dir(&work)
                .expect("read split temp")
                .next()
                .is_none(),
            "split work directories must be removed"
        );
    }
}

#[test]
fn m26_capabilities_hardware_and_instruments_are_global_and_documented() {
    let session = TestSession::new("m26-global");
    let hardware = global_ok(&session, &["codec", "hardware"]);
    assert_eq!(hardware["available"], false);
    assert_eq!(hardware["supported"], false);
    assert!(hardware["reason"].as_str().unwrap().to_lowercase().contains("hardware"));
    let software: Vec<&str> = hardware["software_codecs"]
        .as_array()
        .expect("software codecs")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for codec in ["vp8", "av1", "hevc", "prores", "theora", "vp9", "h264", "opus", "vorbis", "mp3", "flac", "aac"] {
        assert!(software.contains(&codec), "missing software codec {codec}: {software:?}");
    }

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    assert_eq!(capabilities["hardware_acceleration"]["available"], false);
    assert_eq!(capabilities["hardware_acceleration"]["supported"], false);
    assert!(capabilities["hardware_acceleration"]["reason"].is_string());
    assert!(capabilities["limits"].is_object());
    assert_eq!(
        capabilities["render_outputs"],
        json!(["png", "mp4", "webm", "mkv", "gif", "webp", "jpg", "jpeg", "mov", "ogv", "ivf", "hevc"])
    );
    let formats = capabilities["formats"].as_array().expect("formats");
    for name in [
        "png", "apng", "gif", "webp", "jpeg", "mjpeg-avi", "mjpeg-mp4",
        "h264-aac-mp4", "h264-pcm-mp4", "vp9-webm", "vp9-opus-webm", "pcm16-wav",
        "mp3", "flac", "ogg-opus", "ogg-vorbis", "ogg-flac", "vp8-ivf", "av1-ivf",
        "hevc-annexb", "prores-mov", "ogg-theora", "heaac-adts",
    ] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing codec format {name}"));
        assert!(entry["container_format"].is_string(), "{name}");
        assert!(entry["kind"].is_string(), "{name}");
        assert!(entry["extensions"].is_array(), "{name}");
        assert!(entry["encode"].is_boolean(), "{name}");
        assert!(entry["decode"].is_boolean(), "{name}");
        assert!(entry["limits"].is_object(), "{name}");
    }
    let vorbis = formats
        .iter()
        .find(|entry| entry["name"] == "ogg-vorbis")
        .unwrap();
    assert_eq!(vorbis["encode"], true);
    assert_eq!(vorbis["decode"], true);
    let flac = formats.iter().find(|entry| entry["name"] == "flac").unwrap();
    assert_eq!(flac["limits"]["bit_depth"], "8/16/24/32");
    assert_eq!(flac["limits"]["channels"], "1..=8");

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
    for (name, requires_session, mutating) in [
        ("codec.vp8", true, true),
        ("codec.av1", true, true),
        ("codec.hevc", true, true),
        ("codec.prores", true, true),
        ("codec.theora", true, true),
        ("codec.heaac", true, true),
        ("codec.hardware", false, false),
        ("audio.compose", true, true),
        ("audio.instruments", false, false),
        ("audio.master", true, true),
    ] {
        let entry = find(name);
        assert_eq!(entry["implemented"], true, "{name}");
        assert_eq!(entry["requires_session"], requires_session, "{name}");
        assert_eq!(entry["mutating"], mutating, "{name}");
    }
    let prores = find("codec.prores");
    assert_eq!(flag(prores, "profile")["default"], "422hq");
    assert_eq!(
        flag(prores, "profile")["possible_values"],
        json!(["proxy", "lt", "standard", "422", "422hq", "4444", "4444xq"])
    );
    let ogg = find("codec.ogg");
    assert_eq!(flag(ogg, "codec")["default"], "opus");
    assert_eq!(
        flag(ogg, "codec")["possible_values"],
        json!(["opus", "vorbis", "flac"])
    );
    let mp3 = find("codec.mp3");
    assert_eq!(flag(mp3, "mode")["default"], "cbr");
    assert_eq!(flag(mp3, "mode")["possible_values"], json!(["cbr", "vbr"]));
    assert_eq!(flag(mp3, "bitrate")["takes_value"], true);
    assert_eq!(flag(mp3, "quality")["takes_value"], true);
    let convert = find("codec.convert");
    assert_eq!(
        flag(convert, "codec")["possible_values"],
        json!(["opus", "vorbis", "flac", "alac"])
    );
    let heaac = find("codec.heaac");
    assert_eq!(flag(heaac, "bitrate")["default"], "96");
    let render = find("render.start");
    assert_eq!(flag(render, "mastering")["takes_value"], false);
    assert_eq!(flag(render, "target-lufs")["default"], "-14");
    let compose = find("audio.compose");
    assert_eq!(flag(compose, "score")["required"], true);
    assert_eq!(flag(compose, "output")["required"], true);
    let master = find("audio.master");
    for name in ["config", "target-lufs", "ceiling-dbfs", "no-multiband", "output-gain-db"] {
        assert_eq!(flag(master, name)["takes_value"], name != "no-multiband", "{name}");
    }

    let instruments = global_ok(&session, &["audio", "instruments"]);
    let list = instruments.as_array().expect("instrument array");
    assert_eq!(list.len(), 13);
    let names: Vec<&str> = list.iter().filter_map(|item| item["name"].as_str()).collect();
    assert_eq!(
        names,
        vec![
            "sine", "triangle", "saw", "square", "noise", "fm", "pluck", "kick", "snare",
            "hi_hat", "clap", "tom", "riser"
        ]
    );
    for instrument in list {
        assert!(instrument["description"].as_str().is_some_and(|text| !text.is_empty()));
        assert!(instrument["defaults"].is_object());
        assert!(instrument["defaults"]["kind"].is_string() || instrument["defaults"]["kind"].is_object());
    }
    let fm = list.iter().find(|item| item["name"] == "fm").unwrap();
    assert_eq!(fm["defaults"]["kind"]["fm"]["ratio"], 2.0);
    assert_eq!(fm["defaults"]["kind"]["fm"]["index"], 2.0);
}

#[test]
fn m26_video_codecs_probe_frames_and_errors() {
    let session = TestSession::new("m26-video");
    let root = session.root.clone();
    let frames_dir = root.join("frames");
    write_frames(&frames_dir, &two_frames(16, 16));

    let vp8 = root.join("vp8.ivf");
    let encoded = ok(
        &session,
        &[
            "codec", "vp8", &path_str(&frames_dir), &path_str(&vp8),
            "--fps", "10", "--quality", "60",
        ],
    );
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["width"], 16);
    assert_eq!(encoded["height"], 16);
    assert_eq!(encoded["fps"], "10/1");
    assert_eq!(encoded["quality"], 60);
    assert_eq!(encoded["codec"], "vp8");
    assert!(encoded["bytes"].as_u64().unwrap() > 0);
    let probed = ok(&session, &["codec", "probe", &path_str(&vp8)]);
    assert_eq!(probed["format"], "ivf-vp8");
    assert_eq!(probed["info"]["container"], "ivf-vp8");
    assert_eq!(probed["info"]["video_codec"], "vp8");
    assert_eq!(probed["info"]["frame_count"], 2);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    let vp8_frames = root.join("vp8-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&vp8), &path_str(&vp8_frames)]);
    assert_eq!(decoded["frames"], 2);
    assert!(vp8_frames.join("frame-000000.png").is_file());
    assert!(vp8_frames.join("frame-000001.png").is_file());
    err(
        &session,
        &[
            "codec", "frames", &path_str(&vp8), &path_str(&root.join("vp8-audio")),
            "--audio", &path_str(&root.join("vp8-audio.wav")),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &["codec", "vp8", &path_str(&frames_dir), &path_str(&root.join("bad.ivf")), "--quality", "0"],
        "invalid_argument",
    );
    assert!(!root.join("bad.ivf").exists());
    err(
        &session,
        &["codec", "vp8", &path_str(&frames_dir), &path_str(&root.join("bad.mp4"))],
        "invalid_argument",
    );
    assert!(!root.join("bad.mp4").exists());

    let hevc = root.join("out.hevc");
    let encoded = ok(&session, &["codec", "hevc", &path_str(&frames_dir), &path_str(&hevc), "--fps", "10"]);
    assert_eq!(encoded["codec"], "hevc");
    assert_eq!(encoded["quality"], 80);
    let probed = ok(&session, &["codec", "probe", &path_str(&hevc)]);
    assert_eq!(probed["format"], "hevc");
    assert_eq!(probed["info"]["video_codec"], "hevc");
    let hevc_frames = root.join("hevc-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&hevc), &path_str(&hevc_frames)]);
    assert_eq!(decoded["frames"], 2);
    err(
        &session,
        &[
            "codec", "frames", &path_str(&hevc), &path_str(&root.join("hevc-audio")),
            "--audio", &path_str(&root.join("hevc-audio.wav")),
        ],
        "invalid_argument",
    );
    err(
        &session,
        &["codec", "hevc", &path_str(&frames_dir), &path_str(&root.join("bad.hevc.avi"))],
        "invalid_argument",
    );

    let prores = root.join("out.mov");
    let encoded = ok(
        &session,
        &[
            "codec", "prores", &path_str(&frames_dir), &path_str(&prores),
            "--fps", "10", "--profile", "4444",
        ],
    );
    assert_eq!(encoded["codec"], "prores");
    assert_eq!(encoded["profile"], "4444");
    assert!(encoded.get("quality").is_none());
    let probed = ok(&session, &["codec", "probe", &path_str(&prores)]);
    assert_eq!(probed["format"], "prores");
    assert_eq!(probed["info"]["video_codec"], "prores");
    assert_eq!(probed["info"]["frame_count"], 2);
    let prores_frames = root.join("prores-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&prores), &path_str(&prores_frames)]);
    assert_eq!(decoded["frames"], 2);
    err(
        &session,
        &["codec", "prores", &path_str(&frames_dir), &path_str(&root.join("bad.mov")), "--profile", "bogus"],
        "invalid_argument",
    );
    assert!(!root.join("bad.mov").exists());
    err(
        &session,
        &["codec", "prores", &path_str(&frames_dir), &path_str(&root.join("bad.ogv"))],
        "invalid_argument",
    );

    let theora = root.join("out.ogv");
    let encoded = ok(&session, &["codec", "theora", &path_str(&frames_dir), &path_str(&theora), "--fps", "10"]);
    assert_eq!(encoded["codec"], "theora");
    assert_eq!(encoded["quality"], 80);
    let probed = ok(&session, &["codec", "probe", &path_str(&theora)]);
    assert_eq!(probed["format"], "ogg-theora");
    assert_eq!(probed["info"]["video_codec"], "theora");
    let theora_frames = root.join("theora-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&theora), &path_str(&theora_frames)]);
    assert_eq!(decoded["frames"], 2);
    err(
        &session,
        &[
            "codec", "frames", &path_str(&theora), &path_str(&root.join("theora-audio")),
            "--audio", &path_str(&root.join("theora-audio.wav")),
        ],
        "invalid_argument",
    );

    let av1 = root.join("out-av1.ivf");
    let encoded = ok(
        &session,
        &["codec", "av1", &path_str(&frames_dir), &path_str(&av1), "--fps", "10", "--quality", "50"],
    );
    assert_eq!(encoded["codec"], "av1");
    assert_eq!(encoded["frames"], 2);
    let probed = ok(&session, &["codec", "probe", &path_str(&av1)]);
    assert_eq!(probed["format"], "ivf-av1");
    assert_eq!(probed["info"]["video_codec"], "av1");
    let av1_frames = root.join("av1-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&av1), &path_str(&av1_frames)]);
    assert_eq!(decoded["frames"], 2);

    let still = root.join("still.png");
    std::fs::write(&still, std::fs::read(frames_dir.join("frame-000000.png")).unwrap()).unwrap();
    let png_frames = root.join("png-frames");
    let decoded = ok(&session, &["codec", "frames", &path_str(&still), &path_str(&png_frames)]);
    assert_eq!(decoded["frames"], 1);
    assert!(png_frames.join("frame-000000.png").is_file());
}

#[test]
fn m26_webp_audio_codecs_convert_and_analyze() {
    let session = TestSession::new("m26-audio");
    let root = session.root.clone();
    let png = root.join("source.png");
    let mut rgba = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            rgba.extend_from_slice(&[
                (x * 30) as u8,
                (y * 30) as u8,
                120,
                if (x + y) % 2 == 0 { 255 } else { 160 },
            ]);
        }
    }
    let frame = ninocut_codec::Frame::new(8, 8, rgba.clone()).unwrap();
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let lossless = root.join("lossless.webp");
    let encoded = ok(&session, &["codec", "webp", &path_str(&png), &path_str(&lossless)]);
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["animated"], false);
    assert_eq!(encoded["lossless"], true);
    assert_eq!(encoded["quality"], 80);
    let lossy = root.join("lossy.webp");
    let encoded = ok(
        &session,
        &["codec", "webp", &path_str(&png), &path_str(&lossy), "--lossy", "--quality", "70"],
    );
    assert_eq!(encoded["lossless"], false);
    assert_eq!(encoded["quality"], 70);
    let decoded_png = root.join("decoded.png");
    let decoded = ok(&session, &["codec", "webp", &path_str(&lossy), &path_str(&decoded_png)]);
    assert_eq!(decoded["direction"], "decode");
    assert!(decoded_png.is_file());

    let frames_dir = root.join("anim-frames");
    write_frames(&frames_dir, &two_frames(8, 8));
    let anim = root.join("anim.webp");
    let encoded = ok(
        &session,
        &[
            "codec", "webp", &path_str(&frames_dir), &path_str(&anim),
            "--fps", "10", "--lossy", "--quality", "75",
        ],
    );
    assert_eq!(encoded["animated"], true);
    assert_eq!(encoded["frames"], 2);
    assert_eq!(encoded["loop_forever"], true);
    assert_eq!(encoded["lossless"], false);
    let first_png = root.join("first-frame.png");
    let decoded = ok(&session, &["codec", "webp", &path_str(&anim), &path_str(&first_png)]);
    assert_eq!(decoded["direction"], "decode");
    assert!(first_png.is_file());
    let anim_frames = root.join("anim-out");
    let decoded = ok(&session, &["codec", "frames", &path_str(&anim), &path_str(&anim_frames)]);
    assert_eq!(decoded["frames"], 2);
    err(
        &session,
        &[
            "codec", "frames", &path_str(&anim), &path_str(&root.join("anim-audio-out")),
            "--audio", &path_str(&root.join("anim-audio.wav")),
        ],
        "invalid_argument",
    );
    let once = root.join("once.webp");
    let encoded = ok(
        &session,
        &[
            "codec", "webp", &path_str(&frames_dir), &path_str(&once),
            "--fps", "10", "--once",
        ],
    );
    assert_eq!(encoded["loop_forever"], false);
    assert_eq!(encoded["lossless"], true);
    err(
        &session,
        &["codec", "webp", &path_str(&png), &path_str(&root.join("bad.webp")), "--quality", "0"],
        "invalid_argument",
    );
    assert!(!root.join("bad.webp").exists());
    err(
        &session,
        &["codec", "webp", &path_str(&png), &path_str(&root.join("bad.png"))],
        "invalid_argument",
    );

    let wav = root.join("tone.wav");
    write_tone_wav(&wav, 48_000, 2, 4_800);

    let mp3 = root.join("tone.mp3");
    let encoded = ok(&session, &["codec", "mp3", &path_str(&wav), &path_str(&mp3)]);
    assert_eq!(encoded["mode"], "cbr");
    assert_eq!(encoded["bitrate_kbps"], 192);
    assert_eq!(encoded["frames"], 4_800);
    assert!(encoded.get("quality").is_none());
    let mp3_wav = root.join("mp3-decoded.wav");
    let decoded = ok(&session, &["codec", "mp3", &path_str(&mp3), &path_str(&mp3_wav)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["frames"], 4_800, "CBR gapless trim restores exact frames");
    assert!(decoded.get("bitrate_kbps").is_none());

    let vbr = root.join("tone-vbr.mp3");
    let encoded = ok(
        &session,
        &["codec", "mp3", &path_str(&wav), &path_str(&vbr), "--mode", "vbr", "--quality", "3"],
    );
    assert_eq!(encoded["mode"], "vbr");
    assert_eq!(encoded["quality"], 3);
    assert!(encoded.get("bitrate_kbps").is_none());
    let vbr_wav = root.join("vbr-decoded.wav");
    let decoded = ok(&session, &["codec", "mp3", &path_str(&vbr), &path_str(&vbr_wav)]);
    assert_eq!(decoded["frames"], 4_800, "VBR gapless trim restores exact frames");
    err(
        &session,
        &[
            "codec", "mp3", &path_str(&wav), &path_str(&root.join("bad-vbr.mp3")),
            "--mode", "vbr", "--bitrate", "128",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mp3", &path_str(&wav), &path_str(&root.join("bad-cbr.mp3")),
            "--mode", "cbr", "--quality", "4",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mp3", &path_str(&wav), &path_str(&root.join("bad-q.mp3")),
            "--mode", "vbr", "--quality", "10",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "codec", "mp3", &path_str(&wav), &path_str(&root.join("bad-b.mp3")),
            "--mode", "cbr", "--bitrate", "31",
        ],
        "invalid_argument",
    );

    let wav24 = root.join("tone24.wav");
    let samples24: Vec<i32> = (0..320)
        .map(|index| ((index as f32 * 0.2).sin() * 4_000_000.0) as i32)
        .collect();
    let flac24 = ninocut_codec::FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 24,
        samples_interleaved_i32: samples24.clone(),
    };
    std::fs::write(&wav24, ninocut_codec::encode_wav_pcm_extended(&flac24).unwrap()).unwrap();
    let flac = root.join("tone24.flac");
    let encoded = ok(&session, &["codec", "flac", &path_str(&wav24), &path_str(&flac)]);
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["bits_per_sample"], 24);
    assert_eq!(encoded["channels"], 2);
    assert_eq!(encoded["sample_rate"], 48_000);
    assert_eq!(encoded["frames"], 160);
    let probed = ok(&session, &["codec", "probe", &path_str(&flac)]);
    assert_eq!(probed["format"], "flac");
    assert_eq!(probed["info"]["audio_channels"], 2);
    assert_eq!(probed["info"]["audio_sample_rate"], 48_000);
    let wav24_out = root.join("tone24-out.wav");
    let decoded = ok(&session, &["codec", "flac", &path_str(&flac), &path_str(&wav24_out)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["bits_per_sample"], 24);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["frames"], 160);
    let roundtrip = ninocut_codec::decode_wav_pcm_extended(&std::fs::read(&wav24_out).unwrap()).unwrap();
    assert_eq!(roundtrip.samples_interleaved_i32, samples24);
    assert_eq!(roundtrip.bits_per_sample, 24);
    let probed_wav = ok(&session, &["codec", "probe", &path_str(&wav24_out)]);
    assert_eq!(probed_wav["format"], "wav");
    assert_eq!(probed_wav["info"]["audio_sample_frames"], 160);

    let wav8 = root.join("tone8.wav");
    let samples8: Vec<i32> = vec![-100, 0, 100, 50];
    let flac8 = ninocut_codec::FlacAudio {
        sample_rate: 8_000,
        channels: 1,
        bits_per_sample: 8,
        samples_interleaved_i32: samples8.clone(),
    };
    std::fs::write(&wav8, ninocut_codec::encode_wav_pcm_extended(&flac8).unwrap()).unwrap();
    let flac8_path = root.join("tone8.flac");
    let encoded = ok(&session, &["codec", "flac", &path_str(&wav8), &path_str(&flac8_path)]);
    assert_eq!(encoded["bits_per_sample"], 8);
    let decoded = ok(
        &session,
        &["codec", "flac", &path_str(&flac8_path), &path_str(&root.join("tone8-out.wav"))],
    );
    assert_eq!(decoded["bits_per_sample"], 8);
    assert_eq!(decoded["frames"], 4);
    let roundtrip8 =
        ninocut_codec::decode_wav_pcm_extended(&std::fs::read(root.join("tone8-out.wav")).unwrap()).unwrap();
    assert_eq!(roundtrip8.samples_interleaved_i32, samples8);

    let ogg_vorbis = root.join("tone-vorbis.ogg");
    let encoded = ok(
        &session,
        &[
            "codec", "ogg", &path_str(&wav), &path_str(&ogg_vorbis),
            "--codec", "vorbis", "--quality", "60",
        ],
    );
    assert_eq!(encoded["codec"], "vorbis");
    assert_eq!(encoded["quality"], 60);
    let probed = ok(&session, &["codec", "probe", &path_str(&ogg_vorbis)]);
    assert_eq!(probed["format"], "ogg");
    assert_eq!(probed["info"]["audio_codec"], "vorbis");
    let vorbis_wav = root.join("vorbis-decoded.wav");
    let decoded = ok(&session, &["codec", "ogg", &path_str(&ogg_vorbis), &path_str(&vorbis_wav)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["codec"], "vorbis");
    assert!(decoded["frames"].as_u64().unwrap() > 0);
    err(
        &session,
        &[
            "codec", "ogg", &path_str(&wav), &path_str(&root.join("bad-vorbis.opus")),
            "--codec", "vorbis",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-vorbis.opus").exists());

    let aac = root.join("tone.aac");
    let encoded = ok(
        &session,
        &["codec", "heaac", &path_str(&wav), &path_str(&aac), "--bitrate", "96"],
    );
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["codec"], "aac");
    assert_eq!(encoded["profile"], "heaac_v1");
    assert_eq!(encoded["bitrate_kbps"], 96);
    assert_eq!(encoded["sample_rate"], 48_000);
    assert_eq!(encoded["channels"], 2);
    let probed = ok(&session, &["codec", "probe", &path_str(&aac)]);
    assert_eq!(probed["format"], "aac-adts");
    assert_eq!(probed["info"]["audio_codec"], "aac");
    assert_eq!(probed["info"]["has_audio"], true);
    assert_eq!(probed["info"]["audio_sample_rate"], 24_000);
    let aac_wav = root.join("aac-decoded.wav");
    let decoded = ok(&session, &["codec", "heaac", &path_str(&aac), &path_str(&aac_wav)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["profile"], "heaac_v1");
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["channels"], 2);
    assert!(decoded["frames"].as_u64().unwrap() > 0);
    err(
        &session,
        &[
            "codec", "heaac", &path_str(&wav), &path_str(&root.join("bad.aac")),
            "--bitrate", "7",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad.aac").exists());
    err(
        &session,
        &["codec", "heaac", &path_str(&wav), &path_str(&root.join("bad.ogg"))],
        "invalid_argument",
    );

    let analyzed = ok(&session, &["audio", "analyze", &path_str(&aac)]);
    assert_eq!(analyzed["format"], "aac-adts");
    assert_eq!(analyzed["sample_rate"], 48_000);
    assert_eq!(analyzed["channels"], 2);
    assert!(analyzed["analysis"]["frames"].as_u64().unwrap() > 0);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&flac)]);
    assert_eq!(analyzed["format"], "flac");
    assert_eq!(analyzed["channels"], 2);
    let analyzed = ok(&session, &["audio", "analyze", &path_str(&wav24)]);
    assert_eq!(analyzed["format"], "wav");
    assert_eq!(analyzed["channels"], 2);

    // codec convert strict flags and new targets
    let converted_aac = root.join("converted.aac");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&wav), &path_str(&converted_aac),
            "--bitrate", "96",
        ],
    );
    assert_eq!(converted["kind"], "audio");
    assert_eq!(converted["input_format"], "wav");
    assert_eq!(converted["output_format"], "aac-he");
    assert_eq!(converted["bitrate_kbps"], 96);
    assert_eq!(converted["profile"], "heaac_v1");
    assert!(converted.get("quality").is_none());
    let converted_vorbis = root.join("converted-vorbis.ogg");
    let converted = ok(
        &session,
        &[
            "codec", "convert", &path_str(&aac), &path_str(&converted_vorbis),
            "--codec", "vorbis", "--quality", "55",
        ],
    );
    assert_eq!(converted["input_format"], "aac-he");
    assert_eq!(converted["output_format"], "ogg-vorbis");
    assert_eq!(converted["codec"], "vorbis");
    assert_eq!(converted["quality"], 55);
    let converted_flac = root.join("converted-24.flac");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&wav24), &path_str(&converted_flac)],
    );
    assert_eq!(converted["output_format"], "flac");
    assert_eq!(converted["bits_per_sample"], 24);
    let converted_wav = root.join("converted-24.wav");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&converted_flac), &path_str(&converted_wav)],
    );
    assert_eq!(converted["output_format"], "wav");
    assert_eq!(converted["bits_per_sample"], 16);
    for (args, needle, output_name) in [
        (
            vec!["--codec", "vorbis"],
            "codec",
            "bad-codec.mp3",
        ),
        (
            vec!["--quality", "80"],
            "quality",
            "bad-quality.aac",
        ),
        (
            vec!["--bitrate", "96"],
            "bitrate",
            "bad-bitrate.ogg",
        ),
        (
            vec!["--bitrate", "7"],
            "bitrate",
            "bad-aac-bitrate.aac",
        ),
    ] {
        let mut owned: Vec<String> = vec![
            "codec".to_string(),
            "convert".to_string(),
            path_str(&wav),
            path_str(&root.join(output_name)),
        ];
        owned.extend(args.into_iter().map(str::to_string));
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        assert!(
            failure["error"]["message"].as_str().unwrap().to_lowercase().contains(needle),
            "{failure}"
        );
        assert!(!root.join(output_name).exists());
    }
    err(
        &session,
        &[
            "codec", "convert", &path_str(&wav), &path_str(&root.join("audio-to-image.png")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("audio-to-image.png").exists());
}

#[test]
fn m26_audio_compose_and_mastering_report() {
    let session = TestSession::new("m26-music");
    let root = session.root.clone();
    let score_path = root.join("score.json");
    let score = json!({
        "schema": "ninocut.music/v1",
        "tempo_bpm": 120,
        "time_signature": {"numerator": 4, "denominator": 4},
        "duration_seconds": 0.25,
        "sample_rate": 8000,
        "master_gain": 1.0,
        "master_pan": 0.0,
        "tracks": [{
            "id": "lead",
            "name": "Lead",
            "instrument": {
                "kind": "saw",
                "adsr": {"attack_seconds": 0.01, "decay_seconds": 0.05, "sustain_level": 0.7, "release_seconds": 0.05, "level": 0.5},
                "filter": {"cutoff_hz": 4000.0, "resonance": 0.1}
            },
            "gain": 0.8,
            "pan": 0.0,
            "notes": [{"midi": 69, "start_beat": 0.0, "duration_beats": 0.5, "velocity": 0.8}],
            "delay": {"time_seconds": 0.05, "feedback": 0.2, "mix": 0.1},
            "reverb": {"room_size": 0.3, "damping": 0.4, "mix": 0.1}
        }]
    });
    std::fs::write(&score_path, serde_json::to_vec_pretty(&score).unwrap()).unwrap();
    let music = root.join("music.wav");
    let composed = ok(
        &session,
        &[
            "audio", "compose", "--score", &path_str(&score_path), "--output", &path_str(&music),
        ],
    );
    assert_eq!(composed["sample_rate"], 8_000);
    assert_eq!(composed["channels"], 2);
    assert_eq!(composed["frames"], 2_000);
    assert_eq!(composed["tracks_rendered"], 1);
    assert!(composed["peak"].as_f64().unwrap() > 0.0);
    assert_eq!(composed["clipped_samples"], 0);
    assert_eq!(composed["analysis"]["frames"], 2_000);
    assert!(music.is_file());
    assert!(std::fs::read(&music).unwrap().starts_with(b"RIFF"));
    let music2 = root.join("music2.wav");
    ok(
        &session,
        &[
            "audio", "compose", "--score", &path_str(&score_path), "--output", &path_str(&music2),
        ],
    );
    assert_eq!(std::fs::read(&music).unwrap(), std::fs::read(&music2).unwrap());

    let bad_score = root.join("bad-score.json");
    std::fs::write(&bad_score, b"{not json").unwrap();
    err(
        &session,
        &[
            "audio", "compose", "--score", &path_str(&bad_score),
            "--output", &path_str(&root.join("bad.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad.wav").exists());
    let invalid_score = root.join("invalid-score.json");
    std::fs::write(&invalid_score, br#"{"schema":"wrong","tempo_bpm":120,"bars":1,"tracks":[]}"#).unwrap();
    err(
        &session,
        &[
            "audio", "compose", "--score", &path_str(&invalid_score),
            "--output", &path_str(&root.join("invalid.wav")),
        ],
        "invalid_argument",
    );
    assert!(!root.join("invalid.wav").exists());
    let outside = root.parent().unwrap().join("outside-m26-score.json");
    std::fs::write(&outside, serde_json::to_vec(&score).unwrap()).unwrap();
    err(
        &session,
        &[
            "audio", "compose", "--score", &path_str(&outside),
            "--output", &path_str(&root.join("outside.wav")),
        ],
        "invalid_state",
    );
    assert!(!root.join("outside.wav").exists());
    let _ = std::fs::remove_file(&outside);

    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 4_800);
    let master_default = root.join("master-default.wav");
    let mastered = ok(
        &session,
        &["audio", "master", &path_str(&tone), &path_str(&master_default)],
    );
    for field in [
        "lufs_before", "lufs_after", "peak_dbfs_before", "peak_dbfs_after",
        "max_gain_reduction_db", "average_gain_reduction_db",
        "limiter_max_reduction_db", "target_reached", "clipped_samples", "config",
    ] {
        assert!(mastered.get(field).is_some(), "missing mastering field {field}: {mastered}");
    }
    assert_eq!(mastered["sample_rate"], 48_000);
    assert_eq!(mastered["channels"], 2);
    assert_eq!(mastered["frames"], 4_800);
    assert_eq!(mastered["config"]["multiband_compressor"]["enabled"], true);
    assert!(mastered["config"]["target_lufs"].is_null());
    assert_eq!(mastered["target_reached"], false);
    assert!(mastered["peak_dbfs_after"].as_f64().unwrap() <= -0.9);
    assert!(master_default.is_file());

    let master_override = root.join("master-override.wav");
    let mastered = ok(
        &session,
        &[
            "audio", "master", &path_str(&tone), &path_str(&master_override),
            "--target-lufs", "-20", "--ceiling-dbfs", "-3", "--no-multiband",
            "--output-gain-db", "2",
        ],
    );
    assert_eq!(mastered["config"]["target_lufs"], -20.0);
    assert_eq!(mastered["config"]["true_peak_limiter"]["ceiling_dbfs"], -3.0);
    assert_eq!(mastered["config"]["multiband_compressor"]["enabled"], false);
    assert_eq!(mastered["config"]["output_gain_db"], 2.0);
    assert!(mastered["peak_dbfs_after"].as_f64().unwrap() <= -2.5);

    let config_path = root.join("master-config.json");
    std::fs::write(
        &config_path,
        br#"{"true_peak_limiter":{"ceiling_dbfs":-6.0},"target_lufs":-18.0}"#,
    )
    .unwrap();
    let master_config = root.join("master-config.wav");
    let mastered = ok(
        &session,
        &[
            "audio", "master", &path_str(&tone), &path_str(&master_config),
            "--config", &path_str(&config_path), "--ceiling-dbfs", "-4",
        ],
    );
    assert_eq!(mastered["config"]["true_peak_limiter"]["ceiling_dbfs"], -4.0);
    assert_eq!(mastered["config"]["target_lufs"], -18.0);
    assert!(mastered["peak_dbfs_after"].as_f64().unwrap() <= -3.5);

    err(
        &session,
        &[
            "audio", "master", &path_str(&tone), &path_str(&root.join("bad-master.wav")),
            "--ceiling-dbfs", "5",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-master.wav").exists());
    let bad_config = root.join("bad-master-config.json");
    std::fs::write(&bad_config, b"{not json").unwrap();
    err(
        &session,
        &[
            "audio", "master", &path_str(&tone), &path_str(&root.join("bad-config.wav")),
            "--config", &path_str(&bad_config),
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-config.wav").exists());
    err(
        &session,
        &["audio", "master", &path_str(&tone), &path_str(&root.join("bad-master.mp3"))],
        "invalid_argument",
    );
    assert!(!root.join("bad-master.mp3").exists());

    let aac = root.join("master-input.aac");
    ok(&session, &["codec", "heaac", &path_str(&tone), &path_str(&aac), "--bitrate", "64"]);
    let master_aac = root.join("master-aac.wav");
    let mastered = ok(&session, &["audio", "master", &path_str(&aac), &path_str(&master_aac)]);
    assert!(mastered["frames"].as_u64().unwrap() > 0);
    assert!(master_aac.is_file());

    let flac24 = root.join("master-input24.flac");
    let flac24_audio = ninocut_codec::FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 24,
        samples_interleaved_i32: (0..2 * 4_800)
            .map(|index| ((index as f32 * 0.04).sin() * 2_000_000.0) as i32)
            .collect(),
    };
    std::fs::write(&flac24, ninocut_codec::encode_flac_extended(&flac24_audio).unwrap()).unwrap();
    let master_flac = root.join("master-flac.wav");
    let mastered = ok(&session, &["audio", "master", &path_str(&flac24), &path_str(&master_flac)]);
    assert_eq!(mastered["frames"], 4_800);
    assert!(master_flac.is_file());
}

#[test]
fn m26_render_mastering_dry_run_and_errors() {
    let session = TestSession::new("m26-render-mastering");
    create_project(&session, "Mastering");
    ok(
        &session,
        &["project", "update", "--width", "16", "--height", "16", "--fps", "30"],
    );
    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "8,8", "--fill", "#ffffff"],
    );
    let root = session.root.clone();
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 9_600);

    let mp4 = root.join("mastered.mp4");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&mp4), "--frames", "0:2",
            "--audio", &path_str(&tone), "--mastering", "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "mp4");
    assert_eq!(rendered["video_codec"], "h264");
    assert_eq!(rendered["audio_codec"], "aac");
    let mastering = &rendered["audio"]["mastering"];
    assert!(mastering.is_object(), "missing audio.mastering: {rendered}");
    assert_eq!(mastering["config"]["target_lufs"], -14.0);
    for field in [
        "lufs_before", "lufs_after", "peak_dbfs_before", "peak_dbfs_after",
        "max_gain_reduction_db", "average_gain_reduction_db",
        "limiter_max_reduction_db", "target_reached", "clipped_samples",
    ] {
        assert!(mastering.get(field).is_some(), "missing mastering field {field}");
    }
    assert!(rendered["audio"].get("normalization").is_none());
    assert!(mp4.is_file());
    assert_eq!(&std::fs::read(&mp4).unwrap()[4..8], b"ftyp");

    let webm = root.join("mastered.webm");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&webm), "--frames", "0:2",
            "--audio", &path_str(&tone), "--mastering", "--target-lufs", "-16",
            "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "webm");
    assert_eq!(rendered["audio_codec"], "opus");
    assert_eq!(rendered["audio"]["mastering"]["config"]["target_lufs"], -16.0);
    assert!(rendered["encoding"]["audio_quality"].is_number());
    assert!(webm.is_file());

    let plan_path = root.join("plan-mastered.mp4");
    let plan = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&plan_path), "--frames", "0:2",
            "--audio", &path_str(&tone), "--mastering", "--target-lufs", "-18",
            "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "mp4");
    assert_eq!(plan["mastering"], true);
    assert_eq!(plan["audio_plan"]["mastering"], true);
    assert_eq!(plan["audio_plan"]["target_lufs"], -18.0);
    assert_eq!(plan["audio_plan"]["source"], "file");
    assert_eq!(plan["audio_plan"]["codec"], "aac");
    assert!(plan["warnings"].as_array().unwrap().is_empty());
    assert!(!plan_path.exists());

    let missing_audio_mp4 = root.join("no-audio.mp4");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&missing_audio_mp4), "--frames", "0:2",
            "--mastering", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    assert!(!missing_audio_mp4.exists());
    for (extension, extra) in [
        ("png", vec!["--mastering"]),
        ("jpg", vec!["--mastering"]),
        ("webp", vec!["--mastering"]),
        ("gif", vec!["--mastering"]),
        ("png", vec!["--target-lufs", "-14"]),
        ("gif", vec!["--target-lufs", "-14"]),
        ("png", vec!["--normalize-audio"]),
    ] {
        let output_path = root.join(format!("bad-{}.{}", extra.join("-").replace('-', ""), extension));
        let mut owned: Vec<String> = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&output_path),
            "--frame".to_string(),
            "0".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
        ];
        owned.extend(extra.iter().map(|item| item.to_string()));
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        let failure = err(&session, &refs, "invalid_argument");
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        let needle = if extra[0].contains("mastering") {
            "mastering"
        } else if extra[0].contains("normalize") {
            "normalize-audio"
        } else {
            "target-lufs"
        };
        assert!(message.contains(needle), "expected {needle} in {message}");
        assert!(!output_path.exists());
    }
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&root.join("no-flag.mp4")), "--frames", "0:2",
            "--audio", &path_str(&tone), "--target-lufs", "-14", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&root.join("bad-lufs.mp4")), "--frames", "0:2",
            "--audio", &path_str(&tone), "--mastering", "--target-lufs", "-80", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    assert!(!root.join("bad-lufs.mp4").exists());
}

#[test]
fn m26_render_split_all_formats_and_strict_warnings() {
    let session = TestSession::new("m26-split");
    create_project(&session, "SplitAll");
    ok(
        &session,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "10"],
    );
    ok(
        &session,
        &["node", "create", "--kind", "rect", "--id", "box", "--size", "4,4", "--fill", "#ffffff"],
    );
    let root = session.root.clone();

    for (extension, extra) in [
        ("webm", Vec::<&str>::new()),
        ("gif", vec!["--fps", "10"]),
    ] {
        let normal_path = root.join(format!("normal.{extension}"));
        let split_path = root.join(format!("split.{extension}"));
        let normal_args = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&normal_path),
            "--frames".to_string(),
            "0:4".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
        ];
        let normal_refs: Vec<&str> = normal_args.iter().map(String::as_str).collect();
        let normal = ok(&session, &normal_refs);
        assert!(normal.get("split_jobs").is_none());
        let mut split_args = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&split_path),
            "--frames".to_string(),
            "0:4".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
        ];
        split_args.extend(extra.iter().map(|item| item.to_string()));
        split_args.extend(["--split".to_string(), "2".to_string()]);
        let split_refs: Vec<&str> = split_args.iter().map(String::as_str).collect();
        let split = ok(&session, &split_refs);
        assert_eq!(split["format"], extension);
        assert_eq!(split["frames"], 4);
        assert_eq!(split["split_jobs"], 2);
        assert_eq!(split["split_workers"], 2);
        let chunks = split["split_chunks"].as_array().unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0]["start"], 0);
        assert_eq!(chunks[0]["end"], 2);
        assert_eq!(chunks[1]["start"], 2);
        assert_eq!(chunks[1]["end"], 4);
        assert_eq!(
            std::fs::read(&normal_path).unwrap(),
            std::fs::read(&split_path).unwrap(),
            "split {extension} output must match single-process output"
        );
    }

    let webm_split = root.join("split.webm");
    let decoded_frames = root.join("split-webm-frames");
    let decoded = ok(
        &session,
        &[
            "codec", "frames", &path_str(&webm_split), &path_str(&decoded_frames),
        ],
    );
    assert_eq!(decoded["frames"], 4);
    assert_no_temp_split_dirs(&session);

    let plan_path = root.join("plan-split.gif");
    let plan = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&plan_path), "--frames", "0:4",
            "--fps", "10", "--split", "2", "--backend", "cpu", "--dry-run",
        ],
    );
    assert_eq!(plan["dry_run"], true);
    assert_eq!(plan["format"], "gif");
    assert_eq!(plan["split_jobs"], 2);
    assert_eq!(plan["split_chunks"].as_array().unwrap().len(), 2);
    assert!(!plan_path.exists());

    // Audio-bearing WebM split uses the parent audio plan and writes atomically.
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 4_800);
    let audio_split = root.join("split-audio.webm");
    let rendered = ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&audio_split), "--frames", "0:4",
            "--fps", "10", "--audio", &path_str(&tone), "--split", "2",
            "--backend", "cpu",
        ],
    );
    assert_eq!(rendered["format"], "webm");
    assert_eq!(rendered["audio_codec"], "opus");
    assert_eq!(rendered["split_jobs"], 2);
    assert!(audio_split.is_file());

    // Single-frame formats reject --split N with a typed frame-count error.
    for extension in ["png", "jpg", "jpeg", "webp"] {
        let output_path = root.join(format!("single.{extension}"));
        let failure = err(
            &session,
            &[
                "render", "start", "--output", &path_str(&output_path), "--frame", "0",
                "--split", "2", "--backend", "cpu",
            ],
            "invalid_argument",
        );
        assert!(
            failure["error"]["message"].as_str().unwrap().to_lowercase().contains("split"),
            "{failure}"
        );
        assert!(!output_path.exists());
    }

    // Strict warnings are aggregated across workers and leave no output.
    ok(
        &session,
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "Split",
            "--font-family", "DefinitelyMissingM26SplitFont", "--font-size", "8",
            "--position", "0,0",
        ],
    );
    let strict_path = root.join("strict-split.gif");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&strict_path), "--frames", "0:4",
            "--fps", "10", "--split", "2", "--strict-warnings", "--backend", "cpu",
        ],
        "invalid_state",
    );
    assert!(!strict_path.exists());
    assert_no_temp_split_dirs(&session);
}
