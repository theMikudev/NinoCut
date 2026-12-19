//! M35 CLI integration coverage: TIFF and OpenEXR images through codec
//! convert/probe/frames, capabilities, asset import/validation, and render.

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

fn sample_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 40 + 5) as u8,
                (y * 70 + 9) as u8,
                ((x + y) * 25) as u8,
                match (x + y) % 3 {
                    0 => 255,
                    1 => 128,
                    _ => 0,
                },
            ]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

fn patch_exr_compression(bytes: &mut [u8], compression: u8) {
    let needle = b"compression\0compression\0";
    let position = find_subslice(bytes, needle).expect("compression attribute");
    bytes[position + needle.len() + 4] = compression;
}

fn patch_tiff_compression(bytes: &mut [u8], compression: u16) {
    assert!(bytes.len() >= 10 && &bytes[0..2] == b"II");
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    for index in 0..count {
        let entry = ifd + 2 + index * 12;
        let tag = u16::from_le_bytes(bytes[entry..entry + 2].try_into().unwrap());
        if tag == 259 {
            bytes[entry + 8..entry + 10].copy_from_slice(&compression.to_le_bytes());
            return;
        }
    }
    panic!("compression tag not found");
}

fn render_imported_image_asset(
    session: &TestSession,
    root: &Path,
    frame: &ninocut_codec::Frame,
    bytes: Vec<u8>,
    extension: &str,
    asset_id: &str,
    expected_kind: &str,
) {
    let source = root.join(format!("opaque.{extension}"));
    std::fs::write(&source, bytes).unwrap();
    let imported = ok(
        session,
        &[
            "asset",
            "import",
            &path_str(&source),
            "--id",
            asset_id,
            "--filename",
            &format!("pic.{extension}"),
        ],
    );
    assert_eq!(imported["kind"], expected_kind);
    let node_id = format!("photo_{asset_id}");
    ok(
        session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            &node_id,
            "--asset",
            asset_id,
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join(format!("asset-render-{extension}.png"));
    let rendered = ok(
        session,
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
        "{extension} image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    let expected = &frame.rgba()[0..4];
    for channel in 0..3 {
        assert!(
            pixel[channel].abs_diff(expected[channel]) <= 1,
            "{extension} pixel mismatch: {pixel:?} vs {expected:?}"
        );
    }
    assert_eq!(pixel[3], 255);
}

#[test]
fn codec_tiff_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-tiff");
    let root = session.root.clone();
    ok(&session, &["project", "create", "M35 TIFF"]);
    ok(
        &session,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "30"],
    );

    let width = 5u32;
    let height = 3u32;
    let frame = sample_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> .tif and .tiff targets preserve RGBA exactly.
    for extension in ["tif", "tiff"] {
        let tiff = root.join(format!("frame.{extension}"));
        let converted = ok(
            &session,
            &["codec", "convert", &path_str(&png), &path_str(&tiff)],
        );
        assert_eq!(converted["kind"], "image");
        assert_eq!(converted["input_format"], "png");
        assert_eq!(converted["output_format"], "tiff");
        assert_eq!(converted["width"], width);
        assert_eq!(converted["height"], height);
        assert!(converted["bytes"].as_u64().unwrap() > 0);
        let bytes = std::fs::read(&tiff).unwrap();
        assert_eq!(&bytes[0..4], &[0x49, 0x49, 0x2A, 0x00]);
        assert_eq!(ninocut_codec::decode_tiff(&bytes).unwrap(), frame);

        let probed = ok(&session, &["codec", "probe", &path_str(&tiff)]);
        assert_eq!(probed["format"], "tiff");
        assert_eq!(probed["info"]["container"], "tiff");
        assert_eq!(probed["info"]["width"], width);
        assert_eq!(probed["info"]["height"], height);
        assert_eq!(probed["info"]["has_video"], true);
        assert_eq!(probed["info"]["video_codec"], "tiff");
        assert_eq!(probed["info"]["has_audio"], false);
    }

    let tiff = root.join("frame.tif");
    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&tiff), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "tiff");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // codec frames accepts TIFF as one-frame input and rejects --audio.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&tiff), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "tiff");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(frames_out.join("frame-000000.png")).unwrap())
            .unwrap();
    assert_eq!(extracted_frame, frame);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&tiff),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"].as_str().unwrap().contains("no audio stream"));

    // Malformed, truncated, and unsupported-compression TIFFs fail typed.
    let bad_tiff = root.join("bad.tif");
    std::fs::write(&bad_tiff, b"II*\0 not enough").unwrap();
    let bad_out = root.join("bad.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad_tiff), &path_str(&bad_out)],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"));
    assert!(!bad_out.exists());
    let truncated = root.join("truncated.tif");
    let mut truncated_bytes = std::fs::read(&tiff).unwrap();
    truncated_bytes.pop();
    std::fs::write(&truncated, truncated_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&root.join("truncated.png"))],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"));
    let unsupported = root.join("packbits.tif");
    let mut unsupported_bytes = std::fs::read(&tiff).unwrap();
    patch_tiff_compression(&mut unsupported_bytes, 32773);
    std::fs::write(&unsupported, unsupported_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&unsupported), &path_str(&root.join("unsupported.png"))],
        "not_implemented",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("unsupported"));

    // Asset import + engine image rendering from TIFF.
    let opaque_frame =
        ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    render_imported_image_asset(
        &session,
        &root,
        &opaque_frame,
        ninocut_codec::encode_tiff(&opaque_frame).unwrap(),
        "tiff",
        "pic_tiff",
        "image_tiff",
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "unsupported_asset_extension"),
        "TIFF asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "invalid_asset_content"),
        "TIFF assets must validate cleanly: {diagnostics:?}"
    );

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
        .find(|entry| entry["name"] == "tiff")
        .expect("missing tiff capability");
    assert_eq!(entry["extensions"], json!(["tif", "tiff"]));
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert!(entry["limits"].is_object());
}

#[test]
fn codec_exr_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-exr");
    let root = session.root.clone();
    ok(&session, &["project", "create", "M35 EXR"]);
    ok(
        &session,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "30"],
    );

    let width = 5u32;
    let height = 3u32;
    let frame = sample_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> EXR linearizes sRGB and decode_exr_rgba8 returns exact RGBA8.
    let exr = root.join("frame.exr");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&exr)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "exr");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let exr_bytes = std::fs::read(&exr).unwrap();
    assert_eq!(&exr_bytes[0..4], &[0x76, 0x2F, 0x31, 0x01]);
    assert_eq!(ninocut_codec::decode_exr_rgba8(&exr_bytes).unwrap(), frame);
    let hdr = ninocut_codec::decode_exr(&exr_bytes).unwrap();
    assert_eq!((hdr.width(), hdr.height()), (width, height));
    assert!(hdr.pixels().iter().any(|value| *value > 0.0 && *value < 1.0));

    let probed = ok(&session, &["codec", "probe", &path_str(&exr)]);
    assert_eq!(probed["format"], "exr");
    assert_eq!(probed["info"]["container"], "exr");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "exr");
    assert_eq!(probed["info"]["has_audio"], false);

    // EXR -> PNG/JPEG/WebP/TIFF/BMP.
    let targets = [
        ("png", "png"),
        ("jpg", "jpeg"),
        ("webp", "webp"),
        ("tiff", "tiff"),
        ("bmp", "bmp"),
    ];
    for (extension, format) in targets {
        let output = root.join(format!("from-exr.{extension}"));
        let converted = ok(
            &session,
            &["codec", "convert", &path_str(&exr), &path_str(&output)],
        );
        assert_eq!(converted["input_format"], "exr");
        assert_eq!(converted["output_format"], format);
        assert_eq!(converted["width"], width);
        assert_eq!(converted["height"], height);
        let bytes = std::fs::read(&output).unwrap();
        match extension {
            "png" => assert_eq!(ninocut_codec::decode_png(&bytes).unwrap(), frame),
            "jpg" => {
                let decoded = ninocut_codec::decode_jpeg(&bytes).unwrap();
                assert_eq!((decoded.width(), decoded.height()), (width, height));
            }
            "webp" => assert_eq!(ninocut_codec::decode_webp(&bytes).unwrap(), frame),
            "tiff" => assert_eq!(ninocut_codec::decode_tiff(&bytes).unwrap(), frame),
            "bmp" => assert_eq!(ninocut_codec::decode_bmp(&bytes).unwrap(), frame),
            other => panic!("unexpected target {other}"),
        }
    }

    // codec frames accepts EXR as one-frame input and rejects --audio.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&exr), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "exr");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(frames_out.join("frame-000000.png")).unwrap())
            .unwrap();
    assert_eq!(extracted_frame, frame);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&exr),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"].as_str().unwrap().contains("no audio stream"));

    // Malformed, truncated, unsupported-compression, and deep EXRs fail typed.
    let bad_exr = root.join("bad.exr");
    std::fs::write(&bad_exr, b"not an exr").unwrap();
    let bad_out = root.join("bad.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&bad_exr), &path_str(&bad_out)],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"));
    assert!(!bad_out.exists());
    let truncated = root.join("truncated.exr");
    let mut truncated_bytes = exr_bytes.clone();
    truncated_bytes.truncate(truncated_bytes.len() - 5);
    std::fs::write(&truncated, truncated_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&root.join("truncated.png"))],
        "invalid_argument",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"));
    let unsupported = root.join("b44.exr");
    let mut unsupported_bytes = exr_bytes.clone();
    patch_exr_compression(&mut unsupported_bytes, 6);
    std::fs::write(&unsupported, unsupported_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&unsupported), &path_str(&root.join("unsupported.png"))],
        "not_implemented",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("unsupported"));
    let deep = root.join("deep.exr");
    let mut deep_bytes = exr_bytes.clone();
    let flags = u32::from_le_bytes(deep_bytes[4..8].try_into().unwrap()) | (1 << 11);
    deep_bytes[4..8].copy_from_slice(&flags.to_le_bytes());
    std::fs::write(&deep, deep_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&deep), &path_str(&root.join("deep.png"))],
        "not_implemented",
    );
    assert!(failure["error"]["message"].as_str().unwrap().to_lowercase().contains("deep"));

    // Asset import + engine image rendering from OpenEXR.
    let opaque_frame =
        ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    render_imported_image_asset(
        &session,
        &root,
        &opaque_frame,
        ninocut_codec::encode_exr_rgba8(&opaque_frame).unwrap(),
        "exr",
        "pic_exr",
        "image_exr",
    );

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "unsupported_asset_extension"),
        "EXR asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics.iter().any(|entry| entry["code"] == "invalid_asset_content"),
        "EXR assets must validate cleanly: {diagnostics:?}"
    );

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
        .find(|entry| entry["name"] == "exr")
        .expect("missing exr capability");
    assert_eq!(entry["extensions"], json!(["exr"]));
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert!(entry["limits"].is_object());
}
