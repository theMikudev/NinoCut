//! M35 CLI integration coverage: TGA and ICO image codecs, codec
//! convert/probe/frames, capabilities, probe labels, and engine image assets.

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

fn varied_frame(width: u32, height: u32, alpha: bool) -> ninocut_codec::Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&[
                (x * 40 + 5) as u8,
                (y * 70 + 9) as u8,
                ((x + y) * 25) as u8,
                if alpha {
                    match (x + y) % 3 {
                        0 => 255,
                        1 => 128,
                        _ => 0,
                    }
                } else {
                    255
                },
            ]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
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

fn assert_capability(session: &TestSession, name: &str, extensions: Value) {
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
        .find(|entry| entry["name"] == name)
        .unwrap_or_else(|| panic!("missing capability format {name}"));
    assert_eq!(entry["container_format"], name);
    assert_eq!(entry["kind"], "image");
    assert_eq!(entry["extensions"], extensions);
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert!(entry["limits"].is_object());
    assert!(entry["notes"].is_string());
}

#[test]
fn codec_tga_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-tga");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 5u32;
    let height = 3u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> TGA and TGA -> PNG preserve RGBA exactly.
    let tga = root.join("frame.tga");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&tga)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "tga");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let tga_bytes = std::fs::read(&tga).unwrap();
    assert_eq!(tga_bytes[2], 2, "uncompressed true-color");
    assert_eq!(tga_bytes[16], 32, "alpha frame encodes 32-bit");
    assert_eq!(ninocut_codec::decode_tga(&tga_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&tga)]);
    assert_eq!(probed["format"], "tga");
    assert_eq!(probed["info"]["container"], "tga");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "tga");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&tga), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "tga");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // Opaque frame converts to a 24-bit TGA and survives the round trip.
    let opaque = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let opaque_tga = root.join("opaque.tga");
    std::fs::write(&opaque_tga, ninocut_codec::encode_tga(&opaque).unwrap()).unwrap();
    assert_eq!(std::fs::read(&opaque_tga).unwrap()[16], 24);
    let opaque_png = root.join("opaque.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&opaque_tga),
            &path_str(&opaque_png),
        ],
    );
    assert_eq!(converted["input_format"], "tga");
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&opaque_png).unwrap()).unwrap(),
        opaque
    );

    // RLE grayscale TGA converts through the same CLI path.
    let gray_tga = root.join("gray.tga");
    let mut gray = vec![0u8, 0, 11];
    gray.extend_from_slice(&0u16.to_le_bytes());
    gray.extend_from_slice(&0u16.to_le_bytes());
    gray.push(0);
    gray.extend_from_slice(&0u16.to_le_bytes());
    gray.extend_from_slice(&0u16.to_le_bytes());
    gray.extend_from_slice(&2u16.to_le_bytes());
    gray.extend_from_slice(&2u16.to_le_bytes());
    gray.push(8);
    gray.push(0x20);
    gray.push(0x83);
    gray.push(77);
    std::fs::write(&gray_tga, &gray).unwrap();
    let gray_png = root.join("gray.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&gray_tga),
            &path_str(&gray_png),
        ],
    );
    assert_eq!(converted["input_format"], "tga");
    assert_eq!(converted["output_format"], "png");
    let gray_frame =
        ninocut_codec::decode_png(&std::fs::read(&gray_png).unwrap()).unwrap();
    assert!(gray_frame
        .rgba()
        .chunks_exact(4)
        .all(|pixel| pixel == &[77u8, 77, 77, 255][..]));

    // codec frames TGA one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&tga),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "tga");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_png = frames_out.join("frame-000000.png");
    assert!(frame_png.is_file());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(&frame_png).unwrap()).unwrap();
    assert_eq!(extracted_frame, frame);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&tga),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no audio stream"),
        "{value}"
    );

    // Malformed/truncated TGA fails typed CLI JSON without output.
    let truncated = root.join("truncated.tga");
    let mut truncated_bytes = tga_bytes.clone();
    truncated_bytes.pop();
    std::fs::write(&truncated, truncated_bytes).unwrap();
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
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("truncated"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Asset import + engine image rendering from TGA.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&opaque_tga),
            "--id",
            "pic_tga",
            "--filename",
            "pic.tga",
        ],
    );
    assert_eq!(imported["kind"], "image_tga");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_tga",
            "--asset",
            "pic_tga",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-tga.png");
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
        "TGA image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert!(pixel[1].abs_diff(100) <= 1, "{pixel:?}");
    assert!(pixel[2].abs_diff(50) <= 1, "{pixel:?}");
    assert_eq!(pixel[3], 255);

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "TGA asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "TGA asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "tga", json!(["tga"]));
}

#[test]
fn codec_ico_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-ico");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 7u32;
    let height = 5u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> ICO and ICO -> PNG preserve RGBA exactly.
    let ico = root.join("frame.ico");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&ico)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "ico");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let ico_bytes = std::fs::read(&ico).unwrap();
    assert_eq!(&ico_bytes[0..6], &[0, 0, 1, 0, 1, 0]);
    assert_eq!(ico_bytes[6], 7);
    assert_eq!(ico_bytes[7], 5);
    assert_eq!(ninocut_codec::decode_ico(&ico_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&ico)]);
    assert_eq!(probed["format"], "ico");
    assert_eq!(probed["info"]["container"], "ico");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "ico");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&ico), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "ico");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // codec frames ICO one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&ico),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "ico");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_png = frames_out.join("frame-000000.png");
    assert!(frame_png.is_file());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(&frame_png).unwrap()).unwrap();
    assert_eq!(extracted_frame, frame);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&ico),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(
        value["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no audio stream"),
        "{value}"
    );

    // Malformed/truncated ICO fails typed CLI JSON without output.
    let truncated = root.join("truncated.ico");
    let mut truncated_bytes = ico_bytes.clone();
    truncated_bytes.pop();
    std::fs::write(&truncated, truncated_bytes).unwrap();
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
        message.contains("decode") || message.contains("truncated"),
        "{failure}"
    );
    assert!(!bad_out.exists());
    let malformed = root.join("malformed.ico");
    std::fs::write(&malformed, &[0u8, 0, 1, 0]).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&malformed),
            &path_str(&root.join("malformed.png")),
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("truncated"),
        "{failure}"
    );

    // Asset import + engine image rendering from ICO.
    let opaque = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let opaque_ico = root.join("opaque.ico");
    std::fs::write(&opaque_ico, ninocut_codec::encode_ico(&opaque).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&opaque_ico),
            "--id",
            "pic_ico",
            "--filename",
            "pic.ico",
        ],
    );
    assert_eq!(imported["kind"], "image_ico");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_ico",
            "--asset",
            "pic_ico",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-ico.png");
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
        "ICO image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert!(pixel[1].abs_diff(100) <= 1, "{pixel:?}");
    assert!(pixel[2].abs_diff(50) <= 1, "{pixel:?}");
    assert_eq!(pixel[3], 255);

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "ICO asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "ICO asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "ico", json!(["ico"]));
}
