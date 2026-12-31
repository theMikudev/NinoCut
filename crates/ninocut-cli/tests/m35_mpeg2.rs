//! M35 CLI integration coverage for raw MPEG-2/MPEG-1 video elementary
//! streams: codec probe, codec frames, codec convert and audio analyze
//! rejection, capabilities metadata, typed errors, editor video_mpeg2 /
//! video_mpeg1 assets, timeline render, native scene video asset decode,
//! and reference video inspect without FFmpeg.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use ninocut_core::{AssetId, Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_scene::{Node, NodeKind, Scene};
use serde_json::{json, Value};

struct BitWriter {
    bytes: Vec<u8>,
    bit: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit: 0,
        }
    }

    fn put(&mut self, value: u32, bits: u32) {
        for shift in (0..bits).rev() {
            if self.bit == 0 {
                self.bytes.push(0);
            }
            if (value >> shift) & 1 != 0 {
                let last = self.bytes.len() - 1;
                self.bytes[last] |= 1 << (7 - self.bit);
            }
            self.bit = (self.bit + 1) % 8;
        }
    }

    fn code(&mut self, bits: &str) {
        for ch in bits.chars() {
            if ch != ' ' {
                self.put(u32::from(ch == '1'), 1);
            }
        }
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
        }
    }

    fn start(&mut self, code: u8) {
        self.align();
        self.bytes.extend_from_slice(&[0, 0, 1, code]);
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn dc_diff(out: &mut BitWriter, diff: i32) {
    const TABLE: [&str; 12] = [
        "100", "00", "01", "101", "110", "1110", "1111 0", "1111 10", "1111 110",
        "1111 1110", "1111 1111 0", "1111 1111 1",
    ];
    if diff == 0 {
        out.code(TABLE[0]);
        return;
    }
    let size = 32 - diff.unsigned_abs().leading_zeros();
    out.code(TABLE[size as usize]);
    let mapped = if diff > 0 { diff } else { diff + (1 << size) - 1 };
    out.put(mapped as u32, size);
}

fn write_sequence(w: &mut BitWriter, width: u32, height: u32, mpeg2: bool, chroma: u32) {
    w.start(0xB3);
    w.put(width & 0xFFF, 12);
    w.put(height & 0xFFF, 12);
    w.put(1, 4);
    w.put(3, 4); // 25 fps
    w.put(1000, 18);
    w.put(1, 1);
    w.put(10, 10);
    w.put(0, 1);
    w.put(0, 1);
    w.put(0, 1);
    if mpeg2 {
        w.start(0xB5);
        w.put(1, 4);
        w.put(0x48, 8);
        w.put(1, 1); // progressive
        w.put(chroma, 2);
        w.put((width >> 12) & 3, 2);
        w.put((height >> 12) & 3, 2);
        w.put(0, 12);
        w.put(1, 1);
        w.put(0, 8);
        w.put(0, 1);
        w.put(0, 2);
        w.put(0, 5);
    }
}

fn write_intra_picture(w: &mut BitWriter, width: u32, height: u32, mpeg2: bool, chroma: u32, temporal_reference: u16, dc_luma: u8) {
    w.start(0x00);
    w.put(u32::from(temporal_reference), 10);
    w.put(1, 3); // I picture
    w.put(0xFFFF, 16);
    w.put(0, 1);
    if mpeg2 {
        w.start(0xB5);
        w.put(8, 4);
        for _ in 0..4 {
            w.put(15, 4);
        }
        w.put(0, 2);
        w.put(3, 2); // frame picture
        w.put(0, 1);
        w.put(1, 1); // frame_pred_frame_dct
        w.put(0, 1);
        w.put(0, 1);
        w.put(0, 1);
        w.put(0, 1);
        w.put(0, 1); // repeat_first_field
        w.put(1, 1);
        w.put(1, 1);
        w.put(0, 1);
    }
    let mb_width = width.div_ceil(16) as usize;
    let rows = height.div_ceil(16) as usize;
    let chroma_blocks = if chroma == 2 { 4 } else { 2 };
    for row in 0..rows {
        w.start(u8::try_from(row + 1).expect("slice row fits u8"));
        w.put(8, 5);
        w.put(0, 1);
        for mb in 0..mb_width {
            w.code("1");
            w.code("1");
            for block in 0..(4 + chroma_blocks) {
                if block == 0 {
                    let diff = if mb == 0 {
                        i32::from(dc_luma) - 128
                    } else {
                        0
                    };
                    dc_diff(w, diff);
                } else if block < 4 {
                    dc_diff(w, 0);
                } else {
                    w.code("00");
                }
                w.code("10");
            }
        }
    }
}

/// Build a deterministic intra-only elementary stream from luma DC values
/// (one I picture per value, temporal_reference = index).
fn mpeg_stream(
    mpeg2: bool,
    width: u32,
    height: u32,
    chroma: u32,
    luma_dcs: &[u8],
) -> Vec<u8> {
    let mut w = BitWriter::new();
    write_sequence(&mut w, width, height, mpeg2, chroma);
    for (index, dc) in luma_dcs.iter().enumerate() {
        write_intra_picture(
            &mut w,
            width,
            height,
            mpeg2,
            chroma,
            u16::try_from(index).expect("frame index fits temporal_reference"),
            *dc,
        );
    }
    w.start(0xB7);
    w.finish()
}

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

fn png_pixel(path: &Path, x: usize, y: usize) -> [u8; 4] {
    let frame = ninocut_codec::decode_png(&std::fs::read(path).expect("read png")).expect("decode png");
    let index = (y * frame.width() as usize + x) * 4;
    [
        frame.rgba()[index],
        frame.rgba()[index + 1],
        frame.rgba()[index + 2],
        frame.rgba()[index + 3],
    ]
}

#[test]
fn codec_mpeg_probe_frames_convert_capabilities_and_errors() {
    let session = TestSession::new("m35-mpeg2-cli");
    let root = session.root.clone();
    let mpeg2_bytes = mpeg_stream(true, 16, 16, 1, &[160, 80, 200, 40]);
    let mpeg1_bytes = mpeg_stream(false, 16, 16, 1, &[160, 140]);
    let clip_m2v = root.join("clip.m2v");
    let clip_m1v = root.join("clip.m1v");
    let clip_mpv = root.join("clip.mpv");
    std::fs::write(&clip_m2v, &mpeg2_bytes).unwrap();
    std::fs::write(&clip_m1v, &mpeg1_bytes).unwrap();
    std::fs::write(&clip_mpv, &mpeg2_bytes).unwrap();

    // Probe MPEG-2: content-detected, metadata matches MediaInfo.
    let probed = ok(&session, &["codec", "probe", &path_str(&clip_m2v)]);
    assert_eq!(probed["format"], "mpeg2video");
    let info = &probed["info"];
    assert_eq!(info["container"], "mpeg2video");
    assert_eq!(info["video_codec"], "mpeg2video");
    assert_eq!(info["width"], 16);
    assert_eq!(info["height"], 16);
    assert_eq!(info["frame_rate"], json!([25, 1]));
    assert_eq!(info["frame_count"], 4);
    assert_eq!(info["duration_ms"], 160);
    assert_eq!(info["has_video"], true);
    assert_eq!(info["has_audio"], false);
    assert!(info["audio_codec"].is_null());

    // Probe MPEG-1 and .mpv extension sharing content-based detection.
    let probed_m1 = ok(&session, &["codec", "probe", &path_str(&clip_m1v)]);
    assert_eq!(probed_m1["format"], "mpeg1video");
    assert_eq!(probed_m1["info"]["container"], "mpeg1video");
    assert_eq!(probed_m1["info"]["video_codec"], "mpeg1video");
    assert_eq!(probed_m1["info"]["frame_rate"], json!([25, 1]));
    assert_eq!(probed_m1["info"]["frame_count"], 2);
    assert_eq!(probed_m1["info"]["duration_ms"], 80);
    assert_eq!(probed_m1["info"]["has_video"], true);
    assert_eq!(probed_m1["info"]["has_audio"], false);
    let probed_mpv = ok(&session, &["codec", "probe", &path_str(&clip_mpv)]);
    assert_eq!(probed_mpv["format"], "mpeg2video");
    assert_eq!(probed_mpv["info"]["video_codec"], "mpeg2video");

    // Detection is start-code based, not extension based.
    let mislabeled = root.join("mpeg1-wrong.bin");
    std::fs::write(&mislabeled, &mpeg1_bytes).unwrap();
    let probed_mislabeled = ok(&session, &["codec", "probe", &path_str(&mislabeled)]);
    assert_eq!(probed_mislabeled["format"], "mpeg1video");
    assert_eq!(probed_mislabeled["info"]["video_codec"], "mpeg1video");

    // codec frames extracts deterministic PNGs in display order without audio.
    let decoded_dir = root.join("decoded");
    let decoded = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip_m2v),
            &path_str(&decoded_dir),
        ],
    );
    assert_eq!(decoded["format"], "mpeg2video");
    assert_eq!(decoded["frames"], 4);
    assert!(decoded["audio"].is_null());
    let frame_names: Vec<String> = (0..4)
        .map(|index| format!("frame-{index:06}.png"))
        .collect();
    for name in &frame_names {
        assert!(decoded_dir.join(name).is_file(), "missing {name}");
    }
    let expected_grays = [168u8, 75, 214, 28];
    for (index, expected) in expected_grays.iter().enumerate() {
        let pixel = png_pixel(&decoded_dir.join(&frame_names[index]), 8, 8);
        assert_eq!(pixel, [*expected, *expected, *expected, 255], "frame {index}");
    }
    let decoded_again = root.join("decoded-again");
    ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip_m2v),
            &path_str(&decoded_again),
        ],
    );
    for name in &frame_names {
        assert_eq!(
            std::fs::read(decoded_dir.join(name)).unwrap(),
            std::fs::read(decoded_again.join(name)).unwrap(),
            "PNG output for {name} must be deterministic"
        );
    }

    let mpeg1_dir = root.join("decoded-mpeg1");
    let decoded_m1 = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip_m1v),
            &path_str(&mpeg1_dir),
        ],
    );
    assert_eq!(decoded_m1["format"], "mpeg1video");
    assert_eq!(decoded_m1["frames"], 2);

    // Video-only rejections for --audio, convert, and audio analyze.
    let audio_wav = root.join("tone.wav");
    let audio_frames = root.join("audio-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&clip_m2v),
            &path_str(&audio_frames),
            "--audio",
            &path_str(&audio_wav),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("MPEG video has no audio stream; omit --audio"),
        "{failure}"
    );
    assert!(!audio_frames.exists());

    let converted = root.join("converted.wav");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&clip_m2v),
            &path_str(&converted),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(
        message.contains("MPEG video file (video-only, no audio track)"),
        "{failure}"
    );
    assert!(!converted.exists());

    let failure = err(
        &session,
        &["audio", "analyze", &path_str(&clip_m2v)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("MPEG video input is video-only"), "{failure}");

    // Malformed/truncated input returns typed decode (invalid_argument) and
    // unsupported chroma returns typed not_implemented without creating output.
    let truncated = root.join("truncated.m2v");
    std::fs::write(&truncated, &mpeg2_bytes[..mpeg2_bytes.len() - 8]).unwrap();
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
    assert!(message.contains("MPEG video bitstream"), "{failure}");
    assert!(!truncated_frames.exists());

    let malformed = root.join("malformed.m2v");
    std::fs::write(&malformed, b"not an MPEG video stream").unwrap();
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
    assert!(message.contains("codec frames accepts"), "{failure}");
    assert!(!malformed_frames.exists());

    let yuv444_bytes = mpeg_stream(true, 16, 16, 3, &[160]);
    let yuv444 = root.join("444.m2v");
    std::fs::write(&yuv444, &yuv444_bytes).unwrap();
    let yuv444_frames = root.join("444-frames");
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&yuv444),
            &path_str(&yuv444_frames),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap_or("");
    assert!(message.contains("4:4:4"), "{failure}");
    assert!(!yuv444_frames.exists());

    // Capabilities advertise decode-only MPEG video metadata.
    let capabilities = global_ok(&session, &["codec", "capabilities"]);
    let formats = capabilities["formats"].as_array().expect("formats array");
    let find_format = |name: &str| {
        formats
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap_or_else(|| panic!("missing format capability {name}"))
    };
    let mpeg2_format = find_format("mpeg2-video");
    assert_eq!(mpeg2_format["container_format"], "mpeg2video");
    assert_eq!(mpeg2_format["kind"], "video");
    assert_eq!(mpeg2_format["extensions"], json!(["m2v", "mpv"]));
    assert_eq!(mpeg2_format["encode"], false);
    assert_eq!(mpeg2_format["decode"], true);
    assert_eq!(mpeg2_format["codecs"], json!(["mpeg2video"]));
    assert_eq!(mpeg2_format["limits"]["max_frames"], 100_000);
    assert_eq!(mpeg2_format["limits"]["max_side"], 16_384);
    assert_eq!(mpeg2_format["limits"]["max_pixels_per_frame"], 67_108_864u64);
    assert_eq!(mpeg2_format["limits"]["max_bytes"], 1_073_741_824u64);
    assert_eq!(mpeg2_format["limits"]["max_decoded_bytes"], 8_589_934_592u64);
    assert_eq!(mpeg2_format["limits"]["decode_only"], true);
    let notes = mpeg2_format["notes"].as_str().expect("mpeg2 notes");
    assert!(notes.contains("decode-only"), "{notes}");
    assert!(notes.contains("filmcraft-mpeg2v"), "{notes}");
    assert!(notes.contains("video_mpeg2"), "{notes}");
    assert!(notes.contains("not a render output extension"), "{notes}");

    let mpeg1_format = find_format("mpeg1-video");
    assert_eq!(mpeg1_format["container_format"], "mpeg1video");
    assert_eq!(mpeg1_format["kind"], "video");
    assert_eq!(mpeg1_format["extensions"], json!(["m1v", "mpv"]));
    assert_eq!(mpeg1_format["encode"], false);
    assert_eq!(mpeg1_format["decode"], true);
    assert_eq!(mpeg1_format["codecs"], json!(["mpeg1video"]));
    assert_eq!(mpeg1_format["limits"]["decode_only"], true);
    let notes = mpeg1_format["notes"].as_str().expect("mpeg1 notes");
    assert!(notes.contains("decode-only"), "{notes}");
    assert!(notes.contains("video_mpeg1"), "{notes}");
    assert!(notes.contains("not a render output extension"), "{notes}");

    let global_notes = capabilities["notes"].as_array().expect("notes");
    assert!(global_notes
        .iter()
        .filter_map(Value::as_str)
        .any(|note| note.contains(
            "Raw MPEG-2 video (.m2v/.mpv, container_format mpeg2video)"
        )));
    let commands = global_ok(&session, &["capabilities"]);
    let command_names: Vec<&str> = commands
        .as_array()
        .expect("capabilities array")
        .iter()
        .filter_map(|entry| entry["command"].as_str())
        .collect();
    assert!(!command_names.iter().any(|name| *name == "codec.mpeg2"));
    assert!(!command_names.iter().any(|name| *name == "codec.mpeg"));
}

#[test]
fn timeline_mpeg_assets_import_and_render() {
    let session = TestSession::new("m35-mpeg2-timeline");
    let root = session.root.clone();
    let mpeg2_bytes = mpeg_stream(true, 16, 16, 1, &[160, 80, 200, 40]);
    let mpeg1_bytes = mpeg_stream(false, 16, 16, 1, &[160, 140]);
    let clip_m2v = root.join("clip.m2v");
    let clip_mpv = root.join("clip.mpv");
    let clip_m1v = root.join("clip.m1v");
    std::fs::write(&clip_m2v, &mpeg2_bytes).unwrap();
    std::fs::write(&clip_mpv, &mpeg2_bytes).unwrap();
    std::fs::write(&clip_m1v, &mpeg1_bytes).unwrap();

    create_project(&session, "MpegTimeline");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&clip_m2v),
            "--id",
            "clip_mpeg2",
            "--filename",
            "clip.m2v",
        ],
    );
    assert_eq!(imported["kind"], "video_mpeg2");
    let imported_mpv = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&clip_mpv),
            "--id",
            "clip_mpv",
            "--filename",
            "clip.mpv",
        ],
    );
    assert_eq!(imported_mpv["kind"], "video_mpeg2");
    let imported_m1 = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&clip_m1v),
            "--id",
            "clip_mpeg1",
            "--filename",
            "clip.m1v",
        ],
    );
    assert_eq!(imported_m1["kind"], "video_mpeg1");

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
            "clip_mpeg2",
            "--start",
            "0",
            "--duration",
            "0.2",
        ],
    );

    // Rendering from the timeline decodes the MPEG-2 video asset natively.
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
        "MPEG timeline render warnings: {render_warnings:?}"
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
    let first = png_pixel(&out_frames.join("frame-000000.png"), 8, 8);
    let second = png_pixel(&out_frames.join("frame-000001.png"), 8, 8);
    assert!(
        first[0] > 120 && first[0] < 210,
        "timeline MPEG frame 0 should be the mid-gray source frame, got {first:?}"
    );
    assert!(
        second[0] > 185 && second[0] > first[0] + 20,
        "timeline MPEG frame 1 should be the brighter source frame at 25 fps, got {second:?} (first {first:?})"
    );
}

#[test]
fn scene_video_and_reference_mpeg2_decode_without_ffmpeg() {
    let session = TestSession::new("m35-mpeg2-native");
    let root = session.root.clone();
    let empty_path = root.join("empty-path");
    std::fs::create_dir_all(&empty_path).expect("create empty PATH directory");

    // Scene video asset via Project + engine native decode path.
    let clip_path = root.join("clip.m2v");
    let clip_bytes = mpeg_stream(true, 16, 16, 1, &[160, 200, 40, 100]);
    std::fs::write(&clip_path, clip_bytes).expect("write MPEG-2 fixture");

    let asset = AssetId::new("clip").expect("valid asset id");
    let mut project = Project::new("MpegScene", 16.0, 16.0).expect("new project");
    project
        .assets
        .insert(asset.clone(), "clip.m2v".to_string());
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
        "native MPEG-2 scene render failed: stdout `{}` stderr `{}`",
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
        pixel[0] > 120 && pixel[0].abs_diff(pixel[2]) <= 2,
        "frame 0 should show the decoded gray-ish MPEG source frame, got {pixel:?}"
    );

    // At project 30 fps, render frame 3 (0.1 s) maps to 25 fps source frame 2
    // (dark gray 28), clearly different from source frame 0 (gray 168).
    let third = root.join("frame-3.png");
    let render = run_without_ffmpeg(
        &session,
        &empty_path,
        &[
            "render",
            "start",
            project_path.to_str().expect("project path must be UTF-8"),
            "--output",
            third.to_str().expect("output path must be UTF-8"),
            "--frame",
            "3",
            "--backend",
            "cpu",
            "--json",
        ],
    );
    assert!(
        render.status.success(),
        "native MPEG-2 scene render failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&render.stdout),
        String::from_utf8_lossy(&render.stderr)
    );
    let frame = ninocut_render::Frame::load_png(&third).expect("load frame 3");
    let pixel = frame.pixel(8, 8).expect("center pixel");
    assert!(
        pixel[0] < 80 && pixel[2] < 80,
        "frame 3 should show the dark MPEG source frame, got {pixel:?}"
    );
    assert_ne!(
        std::fs::read(&first).expect("read frame 0"),
        std::fs::read(&third).expect("read frame 3"),
        "video frames at different source times must differ"
    );

    // Native inspect --reference video decode for a .m2v reference.
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let mut node = Node::rect(NodeId::new("fill").expect("node id"), Vec2::new(32.0, 32.0));
    node.material.fill = Some(Color::from_srgba8(168, 168, 168, 255));
    scene.add_node(node).expect("add node");
    let scene_path = root.join("scene.json");
    std::fs::write(
        &scene_path,
        scene.to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    let reference = root.join("reference.m2v");
    let reference_bytes = mpeg_stream(true, 32, 32, 1, &[160, 160]);
    std::fs::write(&reference, reference_bytes).expect("write MPEG-2 reference");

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
        "native MPEG-2 reference inspect failed: stdout `{}` stderr `{}`",
        String::from_utf8_lossy(&inspect.stdout),
        String::from_utf8_lossy(&inspect.stderr)
    );
    let report = parse(&inspect);
    assert_eq!(report["ok"], true);
    let ssim = report["data"]["reference"]["comparison"]["ssim"]
        .as_f64()
        .expect("reference SSIM");
    assert!(ssim > 0.9, "MPEG-2 video reference SSIM was {ssim}");
}
