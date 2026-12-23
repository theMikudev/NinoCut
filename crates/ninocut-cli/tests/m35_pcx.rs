//! M35 CLI integration coverage: PCX codec convert/probe/frames, capabilities,
//! typed errors, indexed VGA palette decode, and engine still-image
//! assets/render.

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

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn create_project(session: &TestSession) -> PathBuf {
    let created = ok(session, &["project", "create", "M35"]);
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
            "30",
        ],
    );
    project
}

fn capability(session: &TestSession, name: &str) -> Value {
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = common::json(&caps);
    assert_eq!(caps["ok"], true);
    caps["data"]["formats"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("missing capability format {name}"))
        .clone()
}

fn varied_opaque_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 53 + y * 7 + 0xC0) as u8,
                (x * 17 + y * 61) as u8,
                (x * 29 + y * 13 + 5) as u8,
                255,
            ]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
}

fn uniform_frame(width: u32, height: u32, color: [u8; 4]) -> ninocut_codec::Frame {
    ninocut_codec::Frame::new(width, height, color.repeat((width * height) as usize)).unwrap()
}

fn assert_frame_equal(actual: &Path, expected: &ninocut_codec::Frame) {
    let decoded = ninocut_codec::decode_png(&std::fs::read(actual).unwrap()).unwrap();
    assert_eq!(
        (decoded.width(), decoded.height()),
        (expected.width(), expected.height())
    );
    assert_eq!(decoded.rgba(), expected.rgba());
}

fn assert_render_center(rendered_png: &Path, expected: [u8; 3], tolerance: u8) {
    let image = ninocut_codec::decode_png(&std::fs::read(rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    for channel in 0..3 {
        assert!(
            pixel[channel].abs_diff(expected[channel]) <= tolerance,
            "center pixel {pixel:?}, expected {expected:?}"
        );
    }
    assert_eq!(pixel[3], 255);
}

fn handcrafted_indexed_pcx() -> Vec<u8> {
    let mut bytes = vec![0u8; 128];
    bytes[0] = 0x0A;
    bytes[1] = 5;
    bytes[2] = 1;
    bytes[3] = 8;
    bytes[8..10].copy_from_slice(&2u16.to_le_bytes()); // xmax = 2 -> width 3
    bytes[10..12].copy_from_slice(&0u16.to_le_bytes()); // ymax = 0 -> height 1
    bytes[65] = 1;
    bytes[66..68].copy_from_slice(&3u16.to_le_bytes());
    // Pixel indices 0, 1, 2 with RLE run for index 2? Keep literals.
    bytes.extend_from_slice(&[0, 1, 2]);
    bytes.push(0x0C);
    let mut palette = vec![0u8; 768];
    palette[0..3].copy_from_slice(&[10, 20, 30]);
    palette[3..6].copy_from_slice(&[40, 50, 60]);
    palette[6..9].copy_from_slice(&[200, 100, 50]);
    bytes.extend_from_slice(&palette);
    bytes
}

#[test]
fn codec_pcx_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-pcx");
    let root = session.root.clone();
    let _project = create_project(&session);

    // Odd width (7) exercises even bytes_per_line padding; bytes >= 0xC0
    // exercise RLE escaping.
    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let pcx = root.join("frame.pcx");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&pcx)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "pcx");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 128);
    let pcx_bytes = std::fs::read(&pcx).unwrap();
    assert_eq!(pcx_bytes[0], 0x0A);
    assert_eq!(pcx_bytes[1], 5);
    assert_eq!(pcx_bytes[2], 1);
    assert_eq!(pcx_bytes[3], 8);
    assert_eq!(u16::from_le_bytes([pcx_bytes[8], pcx_bytes[9]]), 6);
    assert_eq!(u16::from_le_bytes([pcx_bytes[10], pcx_bytes[11]]), 4);
    assert_eq!(pcx_bytes[65], 3);
    assert_eq!(u16::from_le_bytes([pcx_bytes[66], pcx_bytes[67]]), 8);
    assert_eq!(ninocut_codec::decode_pcx(&pcx_bytes).unwrap(), frame);

    // Deterministic encode from CLI.
    let second_pcx = root.join("frame-again.pcx");
    ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&second_pcx)],
    );
    assert_eq!(pcx_bytes, std::fs::read(&second_pcx).unwrap());

    let probed = ok(&session, &["codec", "probe", &path_str(&pcx)]);
    assert_eq!(probed["format"], "pcx");
    assert_eq!(probed["info"]["container"], "pcx");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "pcx");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 3);
    assert_eq!(probed["info"]["image_color_type"], "rgb");
    assert_eq!(probed["info"]["image_compression"], "rle");

    // PCX -> PNG roundtrip preserves opaque RGB exactly; alpha in a source
    // PNG is dropped to opaque by PCX encode.
    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&pcx),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "pcx");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Handcrafted 8-bit indexed 1-plane PCX with 256-color VGA palette.
    let indexed_path = root.join("indexed.pcx");
    let indexed_bytes = handcrafted_indexed_pcx();
    std::fs::write(&indexed_path, &indexed_bytes).unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&indexed_path)]);
    assert_eq!(probed["format"], "pcx");
    assert_eq!(probed["info"]["width"], 3);
    assert_eq!(probed["info"]["height"], 1);
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 1);
    assert_eq!(probed["info"]["image_color_type"], "indexed");
    assert_eq!(probed["info"]["image_compression"], "rle");
    let indexed_png = root.join("indexed.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&indexed_path),
            &path_str(&indexed_png),
        ],
    );
    let indexed_frame = ninocut_codec::decode_png(&std::fs::read(&indexed_png).unwrap()).unwrap();
    assert_eq!(
        indexed_frame.rgba(),
        &[10, 20, 30, 255, 40, 50, 60, 255, 200, 100, 50, 255]
    );

    // codec frames PCX one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&pcx), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "pcx");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    assert_frame_equal(&frames_out.join("frame-000000.png"), &frame);
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&pcx),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no audio stream"));

    // Kind mismatches, malformed/truncated PCX, and unsupported bpp>8 map to
    // typed CLI errors without writing partial outputs.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.pcx")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&pcx),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.pcx");
    std::fs::write(&truncated, &pcx_bytes[..pcx_bytes.len() - 1]).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated),
            &path_str(&bad_out),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated") || message.contains("trailing"),
        "{failure}"
    );
    assert!(!bad_out.exists());
    let unsupported = root.join("bpp16.pcx");
    let mut unsupported_header = pcx_bytes[..128].to_vec();
    unsupported_header[3] = 16;
    unsupported_header[65] = 3;
    std::fs::write(&unsupported, &unsupported_header).unwrap();
    let unsupported_out = root.join("bpp16.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unsupported),
            &path_str(&unsupported_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("bits_per_pixel") || message.contains("unsupported"),
        "{failure}"
    );
    assert!(!unsupported_out.exists());

    // Asset import (.pcx -> kind image_pcx) + engine render + validation.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.pcx");
    std::fs::write(&asset_path, ninocut_codec::encode_pcx(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_pcx",
            "--filename",
            "pic.pcx",
        ],
    );
    assert_eq!(imported["kind"], "image_pcx");
    assert_eq!(imported["path"], "assets/pic.pcx");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_pcx",
            "--asset",
            "pic_pcx",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-pcx.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&rendered_png),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    let warnings = rendered["warnings"].as_array().unwrap();
    assert!(
        !warnings.iter().any(|warning| {
            warning["code"]
                .as_str()
                .is_some_and(|code| code.contains("missing") || code.contains("invalid") || code.contains("decode"))
        }),
        "PCX image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "PCX asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "PCX assets must validate cleanly: {diagnostics:?}"
    );
    let cap = capability(&session, "pcx");
    assert_eq!(cap["container_format"], "pcx");
    assert_eq!(cap["kind"], "image");
    assert_eq!(cap["extensions"], json!(["pcx"]));
    assert_eq!(cap["encode"], true);
    assert_eq!(cap["decode"], true);
    assert_eq!(cap["limits"]["max_side"], 16_384);
    assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
    assert!(cap["notes"].is_string());
}
