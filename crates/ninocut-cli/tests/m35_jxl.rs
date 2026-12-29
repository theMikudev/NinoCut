//! M35 CLI integration coverage: JPEG XL decode-only v1 codec
//! probe/convert/frames, capabilities, typed errors, and engine still-image
//! assets/render.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

const RGB8_RAW: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jxl_rgb8_raw.jxl");
const RGB8_BOX: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jxl_rgb8_box.jxl");
const ALPHA_STRAIGHT: &[u8] =
    include_bytes!("../../ninocut-codec/tests/fixtures/jxl_alpha_straight.jxl");
const ALPHA_ASSOCIATED: &[u8] =
    include_bytes!("../../ninocut-codec/tests/fixtures/jxl_alpha_associated.jxl");
const GRAYSCALE8: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jxl_grayscale8.jxl");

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

fn assert_jxl_capability(session: &TestSession) {
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let formats = caps["data"]["formats"].as_array().unwrap();
    let entry = formats
        .iter()
        .find(|entry| entry["name"] == "jxl")
        .expect("missing jxl capability format");
    assert_eq!(entry["container_format"], "jxl");
    assert_eq!(entry["kind"], "image");
    assert_eq!(entry["extensions"], json!(["jxl"]));
    assert_eq!(entry["encode"], false);
    assert_eq!(entry["decode"], true);
    assert_eq!(entry["limits"]["max_side"], 16_384);
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(entry["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_working_bytes"], 536_870_912u64);
    let notes = entry["notes"].as_str().expect("jxl capability notes");
    assert!(notes.contains("JPEG XL"), "{notes}");
    assert!(notes.contains("decode-only"), "{notes}");
}

fn assert_capability_has_no_render_output(session: &TestSession) {
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let render_outputs = caps["data"]["render_outputs"]
        .as_array()
        .expect("render_outputs array");
    assert!(
        !render_outputs
            .iter()
            .any(|output| output.as_str() == Some("jxl") || output["extension"] == "jxl"),
        "jxl must not be a render output: {render_outputs:?}"
    );
}

fn probe(session: &TestSession, path: &Path) -> Value {
    ok(session, &["codec", "probe", &path_str(path)])
}

fn assert_probe_common(probed: &Value, width: u64, height: u64) {
    assert_eq!(probed["format"], "jxl");
    assert_eq!(probed["info"]["container"], "jxl");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "jxl");
}

fn decode_png(path: &Path) -> ninocut_codec::Frame {
    ninocut_codec::decode_png(&std::fs::read(path).unwrap()).unwrap()
}

fn pixel(frame: &ninocut_codec::Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let raw = &frame.rgba()[offset..offset + 4];
    [raw[0], raw[1], raw[2], raw[3]]
}

fn assert_pixel_near(
    frame: &ninocut_codec::Frame,
    x: u32,
    y: u32,
    expected: [u8; 4],
    tolerance: u8,
) {
    let actual = pixel(frame, x, y);
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "pixel ({x},{y}) = {actual:?}, expected {expected:?} +/- {tolerance}"
        );
    }
}

fn convert_to_png(session: &TestSession, input: &Path, destination: &Path) -> Value {
    let converted = ok(
        session,
        &["codec", "convert", &path_str(input), &path_str(destination)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "jxl");
    assert_eq!(converted["output_format"], "png");
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    converted
}

fn assert_render_center(rendered_png: &Path, expected: [u8; 3], tolerance: u8) {
    let image = decode_png(rendered_png);
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let sample = &image.rgba()[center..center + 4];
    for channel in 0..3 {
        assert!(
            sample[channel].abs_diff(expected[channel]) <= tolerance,
            "center pixel {sample:?}, expected {expected:?}"
        );
    }
    assert_eq!(sample[3], 255);
}

#[test]
fn codec_jxl_probe_convert_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-jxl");
    let root = session.root.clone();
    let _project = create_project(&session);

    let rgb_raw = root.join("rgb_raw.jxl");
    let rgb_box = root.join("rgb_box.jxl");
    let alpha_straight = root.join("alpha_straight.jxl");
    let alpha_associated = root.join("alpha_associated.jxl");
    let grayscale = root.join("grayscale8.jxl");
    std::fs::write(&rgb_raw, RGB8_RAW).unwrap();
    std::fs::write(&rgb_box, RGB8_BOX).unwrap();
    std::fs::write(&alpha_straight, ALPHA_STRAIGHT).unwrap();
    std::fs::write(&alpha_associated, ALPHA_ASSOCIATED).unwrap();
    std::fs::write(&grayscale, GRAYSCALE8).unwrap();

    // Probe raw codestream and box container RGB fixtures.
    for path in [&rgb_raw, &rgb_box] {
        let probed = probe(&session, path);
        assert_probe_common(&probed, 8, 8);
        assert_eq!(probed["info"]["image_bits_per_channel"], 8);
        assert_eq!(probed["info"]["image_color_type"], "rgb");
        assert_eq!(probed["info"]["image_channels"], 3);
        assert_eq!(probed["info"]["image_colorspace"], "rgb");
    }

    // Raw and box fixtures decode identically to straight-alpha RGBA8 PNG.
    let raw_png = root.join("raw.png");
    let box_png = root.join("box.png");
    convert_to_png(&session, &rgb_raw, &raw_png);
    let converted = convert_to_png(&session, &rgb_box, &box_png);
    assert_eq!(converted["width"], 8);
    assert_eq!(converted["height"], 8);
    let raw_frame = decode_png(&raw_png);
    let box_frame = decode_png(&box_png);
    assert_eq!(raw_frame.rgba(), box_frame.rgba());
    assert_eq!((raw_frame.width(), raw_frame.height()), (8, 8));
    for y in 0..8u32 {
        for x in 0..8u32 {
            let expected = [
                (x * 32) as u8,
                (y * 32) as u8,
                (128 + x + y) as u8,
                255,
            ];
            assert_eq!(
                pixel(&raw_frame, x, y),
                expected,
                "RGB fixture pixel ({x},{y})"
            );
        }
    }

    // Grayscale fixture expands opaque with embedded gray colour metadata.
    let probed = probe(&session, &grayscale);
    assert_probe_common(&probed, 200, 200);
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_color_type"], "grayscale");
    assert_eq!(probed["info"]["image_channels"], 1);
    assert_eq!(probed["info"]["image_colorspace"], "gray");
    let gray_png = root.join("grayscale.png");
    convert_to_png(&session, &grayscale, &gray_png);
    let gray_frame = decode_png(&gray_png);
    assert_eq!((gray_frame.width(), gray_frame.height()), (200, 200));
    assert!(gray_frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
    assert_eq!(pixel(&gray_frame, 0, 0), [0, 0, 0, 255]);
    assert_eq!(pixel(&gray_frame, 199, 199), [255, 255, 255, 255]);

    // Straight-alpha 12-bit image decodes to RGBA8 without premultiplication.
    let probed = probe(&session, &alpha_straight);
    assert_probe_common(&probed, 1024, 1024);
    assert_eq!(probed["info"]["image_bits_per_channel"], 12);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_colorspace"], "rgb");
    let straight_png = root.join("alpha-straight.png");
    convert_to_png(&session, &alpha_straight, &straight_png);
    let straight_frame = decode_png(&straight_png);
    assert_eq!((straight_frame.width(), straight_frame.height()), (1024, 1024));
    assert_pixel_near(&straight_frame, 0, 0, [0, 0, 0, 0], 1);
    assert_pixel_near(&straight_frame, 512, 512, [255, 128, 128, 128], 1);
    assert_pixel_near(&straight_frame, 256, 256, [128, 64, 64, 64], 1);
    assert_pixel_near(&straight_frame, 768, 256, [255, 191, 191, 64], 1);
    assert_pixel_near(&straight_frame, 256, 768, [128, 64, 64, 191], 1);
    assert_pixel_near(&straight_frame, 768, 768, [255, 191, 191, 191], 1);
    assert_pixel_near(&straight_frame, 1023, 1023, [255, 255, 255, 255], 1);

    // Associated-alpha image is un-premultiplied to straight alpha.
    let probed = probe(&session, &alpha_associated);
    assert_probe_common(&probed, 1024, 1024);
    assert_eq!(probed["info"]["image_bits_per_channel"], 12);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_colorspace"], "rgb");
    let associated_png = root.join("alpha-associated.png");
    convert_to_png(&session, &alpha_associated, &associated_png);
    let associated_frame = decode_png(&associated_png);
    assert_eq!(
        (associated_frame.width(), associated_frame.height()),
        (1024, 1024)
    );
    assert_pixel_near(&associated_frame, 512, 512, [255, 128, 127, 128], 3);
    assert_pixel_near(&associated_frame, 256, 256, [127, 65, 64, 64], 3);
    assert_pixel_near(&associated_frame, 768, 256, [255, 193, 188, 64], 3);
    assert_pixel_near(&associated_frame, 256, 768, [128, 64, 64, 191], 3);
    assert_pixel_near(&associated_frame, 768, 768, [255, 192, 192, 191], 3);
    assert_pixel_near(&associated_frame, 1023, 1023, [255, 255, 255, 255], 1);

    // JPEG XL is decode-only: no .jxl convert target exists.
    let png_source = root.join("source.png");
    std::fs::write(&png_source, ninocut_codec::encode_png(&raw_frame).unwrap()).unwrap();
    let rejected_jxl = root.join("encoded.jxl");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png_source),
            &path_str(&rejected_jxl),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap();
    assert!(message.contains("decode-only"), "{failure}");
    assert!(message.contains("JPEG XL"), "{failure}");
    assert!(!rejected_jxl.exists());

    // codec frames extracts one PNG frame from JPEG XL; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&rgb_raw), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "jxl");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], 8);
    assert_eq!(extracted["height"], 8);
    assert!(extracted["audio"].is_null());
    let extracted_frame = decode_png(&frames_out.join("frame-000000.png"));
    assert_eq!(extracted_frame.rgba(), raw_frame.rgba());
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&rgb_raw),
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

    // Audio/image kind mismatches and malformed/truncated JXL conversion errors.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.jxl")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("decode-only"));
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rgb_raw),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));

    let truncated = root.join("truncated.jxl");
    std::fs::write(&truncated, &RGB8_RAW[..RGB8_RAW.len() - 1]).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&bad_out)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated") || message.contains("frame"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    let box_truncated = root.join("box-truncated.jxl");
    std::fs::write(&box_truncated, &RGB8_BOX[..20]).unwrap();
    let bad_box_out = root.join("box-truncated.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&box_truncated),
            &path_str(&bad_box_out),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated") || message.contains("jxl"),
        "{failure}"
    );
    assert!(!bad_box_out.exists());

    // Asset import + engine render from JPEG XL.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&rgb_raw),
            "--id",
            "pic_jxl",
            "--filename",
            "pic.jxl",
        ],
    );
    assert_eq!(imported["kind"], "image_jxl");
    assert_eq!(imported["path"], "assets/pic.jxl");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_jxl",
            "--asset",
            "pic_jxl",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-jxl.png");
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
            warning["code"].as_str().is_some_and(|code| {
                code.contains("missing") || code.contains("invalid") || code.contains("decode")
            })
        }),
        "JPEG XL image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [128, 128, 136], 2);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "JPEG XL asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "JPEG XL assets must validate cleanly: {diagnostics:?}"
    );

    assert_jxl_capability(&session);
    assert_capability_has_no_render_output(&session);
}
