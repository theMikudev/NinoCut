//! M28 CLI integration coverage: new silent render formats, video-codec
//! validation, Ogg multi-stream selection, FLAC 32-bit end-to-end, new video
//! assets in scene/timeline renders, and the hardware probe payload.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use ninocut_anim::{
    ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind,
};
use ninocut_core::{AssetId, FrameRate, NodeId, Time, Vec2};
use ninocut_engine::Project;
use ninocut_render::Frame;
use ninocut_scene::{Node, NodeKind};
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

fn create_project(session: &TestSession, name: &str) {
    ok(session, &["project", "create", name]);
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

fn assert_hardware_payload(payload: &Value) {
    assert_eq!(payload["available"], false);
    assert_eq!(payload["supported"], false);
    let reason = payload["reason"].as_str().expect("hardware reason");
    assert!(reason.to_ascii_lowercase().contains("hardware"), "{reason}");
    let software: Vec<&str> = payload["software_codecs"]
        .as_array()
        .expect("software codecs")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for codec in ["h264", "hevc", "vp8", "av1", "prores", "theora", "flac", "opus", "vorbis"] {
        assert!(software.contains(&codec), "missing software codec {codec}");
    }
    let backends = payload["backends"].as_array().expect("backends array");
    assert!(!backends.is_empty());
    for backend in backends {
        assert!(backend["id"].as_str().is_some_and(|value| !value.is_empty()));
        assert!(backend["name"].as_str().is_some_and(|value| !value.is_empty()));
        assert!(backend["platform"].as_str().is_some_and(|value| !value.is_empty()));
        assert!(backend["codecs"].is_array());
        assert_eq!(backend["available"], false);
        assert!(
            backend["probe_detail"]
                .as_str()
                .is_some_and(|value| !value.is_empty())
        );
    }
    assert!(
        payload["extension_point"]
            .as_str()
            .is_some_and(|value| value.contains("HardwareBackend"))
    );
}

#[test]
fn m28_render_formats_split_validation_dry_run_and_capabilities() {
    let session = TestSession::new("m28-render");
    create_project(&session, "M28Render");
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
    let root = session.root.clone();

    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    assert_eq!(
        capabilities["render_outputs"],
        json!(["png", "mp4", "webm", "mkv", "gif", "webp", "jpg", "jpeg", "mov", "ogv", "ivf", "hevc"])
    );
    let formats = capabilities["formats"].as_array().expect("formats");
    for name in ["prores-mov", "ogg-theora", "vp8-ivf", "av1-ivf", "hevc-annexb"] {
        let entry = formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing format {name}"));
        let notes = entry["notes"].as_str().expect("notes");
        assert!(
            !notes.contains("Not a render output"),
            "{name} notes must document render support: {notes}"
        );
    }
    let flac = formats.iter().find(|entry| entry["name"] == "flac").unwrap();
    assert_eq!(flac["limits"]["bit_depth"], "8/16/24/32");
    assert!(flac["notes"].as_str().unwrap().contains("32-bit"));

    let hardware = global_ok(&session, &["codec", "hardware"]);
    assert_hardware_payload(&hardware);
    assert_hardware_payload(&capabilities["hardware_acceleration"]);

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
    let render = find_command("render.start");
    let video_codec_flag = flag(render, "video-codec");
    assert_eq!(video_codec_flag["default"], "auto");
    assert_eq!(
        video_codec_flag["possible_values"],
        json!(["auto", "vp8", "av1", "hevc", "h264", "vp9"])
    );
    assert_eq!(video_codec_flag["takes_value"], true);
    assert!(video_codec_flag["help"].as_str().unwrap().contains(".ivf"));
    let ogg = find_command("codec.ogg");
    assert_eq!(flag(ogg, "stream")["takes_value"], true);
    assert_eq!(flag(ogg, "serial")["takes_value"], true);

    let cases: [( &str, Vec<&str>, &str, &str); 6] = [
        ("mov", vec![], "mov", "prores"),
        ("ogv", vec![], "ogv", "theora"),
        ("ivf", vec![], "ivf", "vp8"),
        ("ivf", vec!["--video-codec", "av1"], "ivf", "av1"),
        ("hevc", vec![], "hevc", "hevc"),
        ("mp4", vec!["--video-codec", "hevc"], "mp4", "hevc"),
    ];
    for (index, (extension, extra, expected_format, expected_codec)) in cases.iter().enumerate() {
        let normal_path = root.join(format!("normal-{index}.{extension}"));
        let mut normal_args = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&normal_path),
            "--frames".to_string(),
            "0:4".to_string(),
            "--fps".to_string(),
            "10".to_string(),
            "--video-quality".to_string(),
            "60".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
        ];
        normal_args.extend(extra.iter().map(|value| (*value).to_string()));
        let normal_refs: Vec<&str> = normal_args.iter().map(String::as_str).collect();
        let rendered = ok(&session, &normal_refs);
        assert_eq!(rendered["format"], *expected_format);
        assert_eq!(rendered["video_codec"], *expected_codec);
        assert_eq!(rendered["frames"], 4);
        assert_eq!(rendered["encoding"]["video_quality"], 60);
        assert!(normal_path.is_file());

        let split_path = root.join(format!("split-{index}.{extension}"));
        let mut split_args = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&split_path),
            "--frames".to_string(),
            "0:4".to_string(),
            "--fps".to_string(),
            "10".to_string(),
            "--video-quality".to_string(),
            "60".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
            "--split".to_string(),
            "2".to_string(),
        ];
        split_args.extend(extra.iter().map(|value| (*value).to_string()));
        let split_refs: Vec<&str> = split_args.iter().map(String::as_str).collect();
        let split = ok(&session, &split_refs);
        assert_eq!(split["format"], *expected_format);
        assert_eq!(split["video_codec"], *expected_codec);
        assert_eq!(split["split_jobs"], 2);
        assert_eq!(
            std::fs::read(&normal_path).unwrap(),
            std::fs::read(&split_path).unwrap(),
            "split {extension} output must match single-process output"
        );

        let decode_dir = root.join(format!("decoded-{index}"));
        let decoded = ok(
            &session,
            &[
                "codec",
                "frames",
                &path_str(&normal_path),
                &path_str(&decode_dir),
            ],
        );
        assert_eq!(decoded["frames"], 4);
        assert!(decode_dir.join("frame-000000.png").is_file());

        let plan_path = root.join(format!("plan-{index}.{extension}"));
        let mut plan_args = vec![
            "render".to_string(),
            "start".to_string(),
            "--output".to_string(),
            path_str(&plan_path),
            "--frames".to_string(),
            "0:2".to_string(),
            "--fps".to_string(),
            "10".to_string(),
            "--backend".to_string(),
            "cpu".to_string(),
            "--dry-run".to_string(),
        ];
        plan_args.extend(extra.iter().map(|value| (*value).to_string()));
        let plan_refs: Vec<&str> = plan_args.iter().map(String::as_str).collect();
        let plan = ok(&session, &plan_refs);
        assert_eq!(plan["dry_run"], true);
        assert_eq!(plan["format"], *expected_format);
        assert_eq!(plan["video_codec"], *expected_codec);
        assert!(!plan_path.exists());
    }

    // Quality mapping affects the encoded stream where supported.
    let low = root.join("quality-low.hevc");
    let high = root.join("quality-high.hevc");
    ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&low), "--frames", "0:2", "--fps", "10",
            "--video-quality", "10", "--backend", "cpu",
        ],
    );
    ok(
        &session,
        &[
            "render", "start", "--output", &path_str(&high), "--frames", "0:2", "--fps", "10",
            "--video-quality", "95", "--backend", "cpu",
        ],
    );
    assert_ne!(
        std::fs::read(&low).unwrap(),
        std::fs::read(&high).unwrap(),
        "HEVC --video-quality should change encoded output"
    );

    // Silent formats reject audio and audio-processing flags with typed errors.
    // MOV is audio-capable since M35 (optional PCM16 audio), so it is checked
    // separately in the M35 ProRes audio coverage.
    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 4_800);
    for (index, extension) in ["ogv", "ivf", "hevc"].into_iter().enumerate() {
        let output_path = root.join(format!("audio-reject-{index}.{extension}"));
        let failure = err(
            &session,
            &[
                "render", "start", "--output", &path_str(&output_path), "--frames", "0:2",
                "--fps", "10", "--audio", &path_str(&tone), "--backend", "cpu",
            ],
            "invalid_argument",
        );
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(message.contains("audio"), "{failure}");
        assert!(message.contains("silent"), "{failure}");
        assert!(!output_path.exists());
    }
    let normalize_path = root.join("audio-reject-normalize.ogv");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&normalize_path), "--frames", "0:2",
            "--fps", "10", "--normalize-audio", "--backend", "cpu",
        ],
        "invalid_argument",
    );
    assert!(!normalize_path.exists());

    // Incompatible or unknown --video-codec values are typed invalid_argument.
    for (extension, value) in [("mov", "av1"), ("ogv", "vp8"), ("hevc", "av1"), ("mp4", "vp8"), ("ivf", "bogus")] {
        let output_path = root.join(format!("bad-codec-{extension}-{value}.{extension}"));
        let failure = err(
            &session,
            &[
                "render", "start", "--output", &path_str(&output_path), "--frames", "0:2",
                "--fps", "10", "--video-codec", value, "--backend", "cpu",
            ],
            "invalid_argument",
        );
        assert!(failure["error"]["message"].as_str().is_some());
        assert!(!output_path.exists());
    }

    // Strict warnings fail the new silent formats cleanly.
    ok(
        &session,
        &[
            "node", "create", "--kind", "text", "--id", "title", "--content", "M28",
            "--font-family", "DefinitelyMissingM28Font", "--font-size", "8", "--position", "0,0",
        ],
    );
    let strict_path = root.join("strict.mov");
    err(
        &session,
        &[
            "render", "start", "--output", &path_str(&strict_path), "--frames", "0:2",
            "--fps", "10", "--strict-warnings", "--backend", "cpu",
        ],
        "invalid_state",
    );
    assert!(!strict_path.exists());
}

fn solid_frame(width: u32, height: u32, pixel: [u8; 4]) -> ninocut_codec::Frame {
    ninocut_codec::Frame::new(width, height, pixel.repeat((width * height) as usize))
        .expect("source frame")
}

fn run_project_render(
    session: &TestSession,
    project: &Path,
    frame_index: u64,
    output: &Path,
) -> Value {
    let output_result = session
        .command()
        .args([
            "render",
            "start",
            project.to_str().expect("project path UTF-8"),
            "--output",
            output.to_str().expect("output path UTF-8"),
            "--frame",
            &frame_index.to_string(),
            "--backend",
            "cpu",
            "--json",
        ])
        .arg("--session-id")
        .arg(&session.id)
        .output()
        .expect("run render");
    let value = common::json(&output_result);
    assert!(
        output_result.status.success(),
        "render failed: {value}\nstderr: {}",
        String::from_utf8_lossy(&output_result.stderr)
    );
    assert_eq!(value["ok"], true, "render envelope: {value}");
    value["data"].clone()
}

fn assert_no_video_warnings(rendered: &Value) {
    let warnings = rendered["warnings"].as_array().expect("warnings array");
    for warning in warnings {
        let code = warning["code"].as_str().unwrap_or_default();
        assert!(
            !code.contains("video") && !code.contains("missing"),
            "unexpected video warning: {warning}"
        );
    }
}

fn assert_pixel_is(frame_path: &Path, dominant: usize, label: &str) {
    let frame = Frame::load_png(frame_path).expect("load rendered frame");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    let other_high = (0..3)
        .filter(|channel| *channel != dominant)
        .any(|channel| pixel[channel] > 110);
    assert!(
        pixel[dominant] > 150 && !other_high && pixel[3] == 255,
        "{label} frame center pixel should be channel {dominant}, got {pixel:?}"
    );
}

#[test]
fn m28_new_video_assets_scene_timeline_and_import() {
    let session = TestSession::new("m28-assets");
    let root = session.root.clone();
    let frames = vec![
        solid_frame(16, 16, [255, 0, 0, 255]),
        solid_frame(16, 16, [0, 255, 0, 255]),
        solid_frame(16, 16, [0, 0, 255, 255]),
        solid_frame(16, 16, [255, 255, 0, 255]),
    ];
    let fixtures: Vec<(&str, &str, Vec<u8>)> = vec![
        (
            "mov",
            "clip.mov",
            ninocut_codec::encode_prores_mov(&frames, 30, 1, ninocut_codec::ProResProfile::Hq)
                .expect("encode prores"),
        ),
        (
            "ogv",
            "clip.ogv",
            ninocut_codec::encode_theora_ogv(&frames, 30, 1, 70).expect("encode theora"),
        ),
        (
            "vp8",
            "clip-vp8.ivf",
            ninocut_codec::encode_vp8_ivf(&frames, 30, 1, 60).expect("encode vp8"),
        ),
        (
            "av1",
            "clip-av1.ivf",
            ninocut_codec::encode_av1_ivf(&frames, 30, 1, 50).expect("encode av1"),
        ),
        (
            "hevc",
            "clip.hevc",
            ninocut_codec::encode_hevc_annexb(&frames, 30, 1, 70).expect("encode hevc"),
        ),
    ];
    for (_, filename, bytes) in &fixtures {
        std::fs::write(root.join(filename), bytes).expect("write video fixture");
    }

    for (name, filename, _) in &fixtures {
        let asset = AssetId::new("clip").expect("asset id");
        let mut project = Project::new(format!("SceneVideo{name}"), 16.0, 16.0).expect("project");
        project.fps = FrameRate::new(30, 1).expect("rate");
        project.assets.insert(asset.clone(), (*filename).to_string());
        project
            .scene
            .add_node(Node::new(
                NodeId::new("video").expect("node id"),
                NodeKind::video(asset.clone(), Vec2::new(16.0, 16.0)),
            ))
            .expect("add video node");
        let scene_project = root.join(format!("scene-{name}.json"));
        project.save(&scene_project).expect("save scene project");

        let first = root.join(format!("scene-{name}-0.png"));
        let rendered = run_project_render(&session, &scene_project, 0, &first);
        assert_no_video_warnings(&rendered);
        assert_pixel_is(&first, 0, &format!("scene {name} frame 0"));

        let third = root.join(format!("scene-{name}-2.png"));
        let rendered = run_project_render(&session, &scene_project, 2, &third);
        assert_no_video_warnings(&rendered);
        assert_pixel_is(&third, 2, &format!("scene {name} frame 2"));

        let mut timeline_project =
            Project::new(format!("TimelineVideo{name}"), 16.0, 16.0).expect("project");
        timeline_project.fps = FrameRate::new(30, 1).expect("rate");
        timeline_project
            .assets
            .insert(asset.clone(), (*filename).to_string());
        let rate = FrameRate::new(30, 1).expect("rate");
        let mut timeline =
            Timeline::new(rate, Time::new(1, 1).expect("timeline duration")).expect("timeline");
        let mut track = Track::new(TrackId::new("video").expect("track id"), "Video", TrackKind::Video);
        track.clips.push(
            TimelineClip::new(
                ClipId::new("clip").expect("clip id"),
                "Clip",
                ClipKind::Video,
                Time::ZERO,
                Time::new(4, 30).expect("clip duration"),
            )
            .with_asset(asset.clone()),
        );
        timeline.add_track(track).expect("add track");
        timeline_project.timeline = Some(timeline);
        let timeline_file = root.join(format!("timeline-{name}.json"));
        timeline_project.save(&timeline_file).expect("save timeline project");

        let timeline_frame = root.join(format!("timeline-{name}-2.png"));
        let rendered = run_project_render(&session, &timeline_file, 2, &timeline_frame);
        assert_no_video_warnings(&rendered);
        assert_pixel_is(&timeline_frame, 2, &format!("timeline {name} frame 2"));
    }

    // CLI asset import accepts the new video extensions and project validation
    // reports no unsupported-asset diagnostics.
    create_project(&session, "M28AssetImport");
    for (name, filename, _) in &fixtures {
        let imported = ok(
            &session,
            &[
                "asset",
                "import",
                &path_str(&root.join(filename)),
                "--id",
                &format!("clip-{name}"),
                "--filename",
                filename,
            ],
        );
        let expected_kind = match *name {
            "mov" => "video_mov",
            "ogv" => "video_ogv",
            "vp8" | "av1" => "video_ivf",
            "hevc" => "video_hevc",
            other => panic!("unexpected fixture {other}"),
        };
        assert_eq!(imported["kind"], expected_kind);
    }
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().expect("diagnostics");
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"
                || entry["code"] == "invalid_asset_content"),
        "unexpected asset diagnostics: {diagnostics:?}"
    );
}

fn ogg_crc(mut crc: u32, bytes: &[u8]) -> u32 {
    for &byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn page_crc(page: &[u8]) -> u32 {
    let crc = ogg_crc(0, &page[..22]);
    let crc = ogg_crc(crc, &[0, 0, 0, 0]);
    ogg_crc(crc, &page[26..])
}

fn split_page_slices(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut pages = Vec::new();
    let mut offset = 0usize;
    while offset < bytes.len() {
        assert_eq!(&bytes[offset..offset + 4], b"OggS");
        let segment_count = usize::from(bytes[offset + 26]);
        let mut body_len = 0usize;
        for &segment in &bytes[offset + 27..offset + 27 + segment_count] {
            body_len += usize::from(segment);
        }
        let total = 27 + segment_count + body_len;
        pages.push((offset, total));
        offset += total;
    }
    pages
}

fn rewrite_page_serial(bytes: &[u8], serial: u32) -> Vec<u8> {
    let mut output = bytes.to_vec();
    for (offset, total) in split_page_slices(&output) {
        output[offset + 14..offset + 18].copy_from_slice(&serial.to_le_bytes());
        let crc = page_crc(&output[offset..offset + total]);
        output[offset + 22..offset + 26].copy_from_slice(&crc.to_le_bytes());
    }
    output
}

fn interleave_ogg_pages(streams: &[Vec<u8>]) -> Vec<u8> {
    let page_lists: Vec<Vec<Vec<u8>>> = streams
        .iter()
        .map(|bytes| {
            split_page_slices(bytes)
                .into_iter()
                .map(|(offset, total)| bytes[offset..offset + total].to_vec())
                .collect()
        })
        .collect();
    let max_pages = page_lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut output = Vec::new();
    for index in 0..max_pages {
        for pages in &page_lists {
            if let Some(page) = pages.get(index) {
                output.extend_from_slice(page);
            }
        }
    }
    output
}

#[test]
fn m28_ogg_multistream_selection_and_flac_cli() {
    let session = TestSession::new("m28-ogg");
    let root = session.root.clone();

    let mono_samples: Vec<i16> = (0..4_800)
        .map(|index| ((index as f32 * 0.07).sin() * 10_000.0) as i16)
        .collect();
    let mono = ninocut_codec::AudioBuffer::new(48_000, 1, mono_samples).expect("mono audio");
    let stereo_samples: Vec<i16> = (0..(4_410 * 2))
        .map(|index| ((index as f32 * 0.05).cos() * 8_000.0) as i16)
        .collect();
    let stereo =
        ninocut_codec::AudioBuffer::new(44_100, 2, stereo_samples).expect("stereo audio");
    let first = ninocut_codec::encode_ogg_opus(&mono, 60).expect("encode opus");
    let second = rewrite_page_serial(
        &ninocut_codec::encode_ogg_vorbis(&stereo, 50).expect("encode vorbis"),
        0x1122_3344,
    );
    let multiplexed = interleave_ogg_pages(&[first, second]);
    let serials = ninocut_codec::ogg_stream_serials(&multiplexed).expect("serials");
    assert_eq!(serials.len(), 2);
    let input = root.join("multiplexed.ogg");
    std::fs::write(&input, &multiplexed).expect("write multiplexed ogg");

    let probed = ok(&session, &["codec", "probe", &path_str(&input)]);
    assert_eq!(probed["format"], "ogg");
    assert_eq!(probed["info"]["stream_count"], 2);

    let default_wav = root.join("default.wav");
    let decoded = ok(&session, &["codec", "ogg", &path_str(&input), &path_str(&default_wav)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["codec"], "opus");
    assert_eq!(decoded["serial"], serials[0]);
    assert_eq!(decoded["stream_index"], 0);
    assert_eq!(decoded["stream_count"], 2);
    assert_eq!(decoded["channels"], 1);
    assert_eq!(decoded["sample_rate"], 48_000);
    assert_eq!(decoded["frames"], 4_800);

    let stream_one_wav = root.join("stream-one.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "ogg", &path_str(&input), &path_str(&stream_one_wav), "--stream", "1",
        ],
    );
    assert_eq!(decoded["codec"], "vorbis");
    assert_eq!(decoded["serial"], serials[1]);
    assert_eq!(decoded["stream_index"], 1);
    assert_eq!(decoded["channels"], 2);
    assert_eq!(decoded["sample_rate"], 44_100);

    let serial_wav = root.join("serial.wav");
    let decoded = ok(
        &session,
        &[
            "codec", "ogg", &path_str(&input), &path_str(&serial_wav), "--serial",
            &serials[1].to_string(),
        ],
    );
    assert_eq!(decoded["codec"], "vorbis");
    assert_eq!(decoded["stream_index"], 1);
    assert_eq!(
        std::fs::read(&stream_one_wav).unwrap(),
        std::fs::read(&serial_wav).unwrap(),
        "--serial must select the same stream as --stream 1"
    );
    assert_ne!(
        std::fs::read(&default_wav).unwrap(),
        std::fs::read(&stream_one_wav).unwrap(),
        "different logical streams must decode to different audio"
    );

    let missing_stream = root.join("missing-stream.wav");
    let failure = err(
        &session,
        &[
            "codec", "ogg", &path_str(&input), &path_str(&missing_stream), "--stream", "2",
        ],
        "not_found",
    );
    assert!(failure["error"]["message"].as_str().unwrap().contains("out of range"));
    assert!(!missing_stream.exists());

    let missing_serial = root.join("missing-serial.wav");
    err(
        &session,
        &[
            "codec", "ogg", &path_str(&input), &path_str(&missing_serial), "--serial", "12345",
        ],
        "not_found",
    );
    assert!(!missing_serial.exists());

    let conflict_wav = root.join("conflict.wav");
    let failure = err(
        &session,
        &[
            "codec", "ogg", &path_str(&input), &path_str(&conflict_wav), "--stream", "0",
            "--serial", &serials[0].to_string(),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().contains("mutually exclusive"));
    assert!(!conflict_wav.exists());

    let tone = root.join("tone.wav");
    write_tone_wav(&tone, 48_000, 2, 4_800);
    let encoded = root.join("encode-reject.ogg");
    let failure = err(
        &session,
        &[
            "codec", "ogg", &path_str(&tone), &path_str(&encoded), "--stream", "0",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().is_some());
    assert!(!encoded.exists());
    err(
        &session,
        &[
            "codec", "ogg", &path_str(&tone), &path_str(&encoded), "--serial", "1",
        ],
        "invalid_argument",
    );
    assert!(!encoded.exists());

    // 32-bit FLAC/WAV via the CLI round-trips exactly.
    let samples32: Vec<i32> = (0..640)
        .map(|index| {
            let value = (index as i64 * 9_731_911 - 3_000_000_000) as i32;
            if index == 0 {
                i32::MIN
            } else if index == 1 {
                i32::MAX
            } else {
                value
            }
        })
        .collect();
    let audio32 = ninocut_codec::FlacAudio {
        sample_rate: 48_000,
        channels: 2,
        bits_per_sample: 32,
        samples_interleaved_i32: samples32.clone(),
    };
    let wav32 = root.join("tone32.wav");
    std::fs::write(&wav32, ninocut_codec::encode_wav_pcm_extended(&audio32).unwrap()).unwrap();
    let flac32 = root.join("tone32.flac");
    let encoded = ok(&session, &["codec", "flac", &path_str(&wav32), &path_str(&flac32)]);
    assert_eq!(encoded["direction"], "encode");
    assert_eq!(encoded["bits_per_sample"], 32);
    assert_eq!(encoded["frames"], 320);
    let probed = ok(&session, &["codec", "probe", &path_str(&flac32)]);
    assert_eq!(probed["info"]["audio_sample_frames"], 320);
    let wav32_out = root.join("tone32-out.wav");
    let decoded = ok(&session, &["codec", "flac", &path_str(&flac32), &path_str(&wav32_out)]);
    assert_eq!(decoded["direction"], "decode");
    assert_eq!(decoded["bits_per_sample"], 32);
    let roundtrip =
        ninocut_codec::decode_wav_pcm_extended(&std::fs::read(&wav32_out).unwrap()).unwrap();
    assert_eq!(roundtrip.samples_interleaved_i32, samples32);
    assert_eq!(roundtrip.bits_per_sample, 32);
    let probed_wav = ok(&session, &["codec", "probe", &path_str(&wav32_out)]);
    assert_eq!(probed_wav["info"]["audio_sample_frames"], 320);
}
