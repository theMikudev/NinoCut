//! M35 CLI integration coverage: XWD (.xwd) codec convert/probe/frames,
//! capabilities, typed errors, indexed decode, and engine still-image
//! assets/render/validation.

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
    let created = ok(session, &["project", "create", "M35 XWD"]);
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

fn xwd_header_be(fields: [u32; 25]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(100);
    for value in fields {
        // XWDFileHeader fields are always big-endian; byte_order only selects
        // pixel data word/bit order.
        bytes.extend_from_slice(&value.to_be_bytes());
    }
    bytes
}

fn indexed_xwd() -> Vec<u8> {
    let fields = [
        100, // header_size (no window name)
        7,   // file_version
        2,   // ZPixmap
        8,   // depth
        4,   // width
        1,   // height
        0,   // xoffset
        0,   // LSBFirst byte order
        8,   // bitmap_unit
        0,   // LSBFirst bit order
        8,   // bitmap_pad
        8,   // bits_per_pixel
        4,   // bytes_per_line
        3,   // PseudoColor
        0, 0, 0, // masks unused
        8,   // bits_per_rgb
        256, // colormap_entries
        2,   // ncolors
        4,   // window_width
        1,   // window_height
        0, 0, 0,
    ];
    let mut bytes = xwd_header_be(fields);
    let mut push_entry = |pixel: u32, red: u16, green: u16, blue: u16| {
        // XWDColor entries are always big-endian.
        bytes.extend_from_slice(&pixel.to_be_bytes());
        bytes.extend_from_slice(&red.to_be_bytes());
        bytes.extend_from_slice(&green.to_be_bytes());
        bytes.extend_from_slice(&blue.to_be_bytes());
        bytes.push(0x07);
        bytes.push(0);
    };
    push_entry(0, 0xFF00, 0x0000, 0x0000);
    push_entry(1, 0x0000, 0xFF00, 0x0000);
    bytes.extend_from_slice(&[0, 1, 0, 1]);
    bytes
}

fn directcolor_xwd() -> Vec<u8> {
    let fields = [
        100, 7, 2, 24, 2, 1, 0, 0, 32, 0, 32, 32, 8, 5, // DirectColor
        0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 8, 0, 0, 2, 1, 0, 0, 0,
    ];
    let mut bytes = xwd_header_be(fields);
    bytes.extend_from_slice(&[0u8; 8]);
    bytes
}

#[test]
fn codec_xwd_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-xwd");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let xwd = root.join("frame.xwd");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&xwd)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "xwd");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 108);
    let xwd_bytes = std::fs::read(&xwd).unwrap();
    let field = |index: usize| -> u32 {
        u32::from_be_bytes(xwd_bytes[index * 4..index * 4 + 4].try_into().unwrap())
    };
    assert_eq!(field(0), 108);
    assert_eq!(field(1), 7);
    assert_eq!(field(2), 2);
    assert_eq!(field(3), 24);
    assert_eq!(field(4), width);
    assert_eq!(field(5), height);
    assert_eq!(field(7), 0);
    assert_eq!(field(11), 32);
    assert_eq!(field(12), width * 4);
    assert_eq!(field(13), 4);
    assert_eq!(field(14), 0x00FF_0000);
    assert_eq!(field(15), 0x0000_FF00);
    assert_eq!(field(16), 0x0000_00FF);
    assert_eq!(&xwd_bytes[100..108], b"NinoCut\0");
    assert_eq!(xwd_bytes.len(), 108 + (width * height * 4) as usize);
    assert_eq!(ninocut_codec::decode_xwd(&xwd_bytes).unwrap(), frame);

    // Deterministic encode.
    let second = root.join("frame-again.xwd");
    let converted_second = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&second)],
    );
    assert_eq!(converted_second["output_format"], "xwd");
    assert_eq!(xwd_bytes, std::fs::read(&second).unwrap());

    // Non-opaque PNG source alpha is dropped to opaque 255.
    let alpha_frame =
        ninocut_codec::Frame::new(2, 1, vec![10, 20, 30, 40, 200, 210, 220, 128]).unwrap();
    let alpha_png = root.join("alpha.png");
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_xwd = root.join("alpha.xwd");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_xwd),
        ],
    );
    let alpha_decoded = ninocut_codec::decode_xwd(&std::fs::read(&alpha_xwd).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&xwd)]);
    assert_eq!(probed["format"], "xwd");
    assert_eq!(probed["info"]["container"], "xwd");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "xwd");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 3);
    assert_eq!(probed["info"]["image_color_type"], "rgb");
    assert_eq!(probed["info"]["image_compression"], "raw");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 32);

    // -> PNG roundtrip preserves opaque RGB exactly.
    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&xwd),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "xwd");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Handcrafted 8-bit PseudoColor indexed XWD: probe and decode to PNG.
    let indexed = root.join("indexed.xwd");
    std::fs::write(&indexed, indexed_xwd()).unwrap();
    let indexed_probe = ok(&session, &["codec", "probe", &path_str(&indexed)]);
    assert_eq!(indexed_probe["format"], "xwd");
    assert_eq!(indexed_probe["info"]["width"], 4);
    assert_eq!(indexed_probe["info"]["height"], 1);
    assert_eq!(indexed_probe["info"]["image_bits_per_channel"], 8);
    assert_eq!(indexed_probe["info"]["image_channels"], 1);
    assert_eq!(indexed_probe["info"]["image_color_type"], "indexed");
    assert_eq!(indexed_probe["info"]["image_compression"], "raw");
    assert_eq!(indexed_probe["info"]["video_bits_per_pixel"], 8);
    let indexed_png = root.join("indexed.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&indexed),
            &path_str(&indexed_png),
        ],
    );
    let indexed_frame = ninocut_codec::decode_png(&std::fs::read(&indexed_png).unwrap()).unwrap();
    assert_eq!(
        indexed_frame.rgba(),
        &[255, 0, 0, 255, 0, 255, 0, 255, 255, 0, 0, 255, 0, 255, 0, 255]
    );

    // codec frames XWD one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&xwd),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "xwd");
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
            &path_str(&xwd),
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

    // Kind mismatches, malformed/truncated XWD, and DirectColor typed errors.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.xwd")),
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
            &path_str(&xwd),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.xwd");
    std::fs::write(&truncated, &xwd_bytes[..xwd_bytes.len() - 1]).unwrap();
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
        message.contains("decode")
            || message.contains("truncated")
            || message.contains("expected")
            || message.contains("missing"),
        "{failure}"
    );
    assert!(!bad_out.exists());
    let trailing = root.join("trailing.xwd");
    let mut trailing_bytes = xwd_bytes.clone();
    trailing_bytes.push(0);
    std::fs::write(&trailing, &trailing_bytes).unwrap();
    let trailing_out = root.join("trailing.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&trailing),
            &path_str(&trailing_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("trailing"));
    assert!(!trailing_out.exists());
    let directcolor = root.join("directcolor.xwd");
    std::fs::write(&directcolor, directcolor_xwd()).unwrap();
    let direct_out = root.join("directcolor.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&directcolor),
            &path_str(&direct_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("directcolor") || message.contains("unsupported"),
        "{failure}"
    );
    assert!(!direct_out.exists());

    // Engine asset import/render/validate for .xwd.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.xwd");
    std::fs::write(&asset_path, ninocut_codec::encode_xwd(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_xwd",
            "--filename",
            "pic.xwd",
        ],
    );
    assert_eq!(imported["kind"], "image_xwd");
    assert_eq!(imported["path"], "assets/pic.xwd");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_xwd",
            "--asset",
            "pic_xwd",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-xwd.png");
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
        "XWD image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "XWD asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "XWD asset must validate cleanly: {diagnostics:?}"
    );

    let cap = capability(&session, "xwd");
    assert_eq!(cap["container_format"], "xwd");
    assert_eq!(cap["kind"], "image");
    assert_eq!(cap["extensions"], json!(["xwd"]));
    assert_eq!(cap["encode"], true);
    assert_eq!(cap["decode"], true);
    assert_eq!(cap["limits"]["max_side"], 16_384);
    assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(cap["limits"]["max_colors"], 256);
    assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
    assert!(cap["notes"].is_string());
}
