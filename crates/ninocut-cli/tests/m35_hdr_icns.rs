//! M35 CLI integration coverage: Radiance HDR and ICNS codecs, codec
//! convert/probe/frames, capabilities, typed errors, and engine image assets.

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

fn varied_rgba_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let base = 120u8 + ((x + y) % 4) as u8 * 30;
            rgba.extend_from_slice(&[
                base,
                base - 5,
                base - 10,
                if (x * 3 + y * 5) % 4 == 0 {
                    255
                } else {
                    96u8.wrapping_add((x * 7) as u8)
                },
            ]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
}

fn assert_render_center(
    rendered_png: &Path,
    expected: [u8; 3],
    tolerance: u8,
) {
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

#[test]
fn codec_hdr_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-hdr");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 4u32;
    let height = 3u32;
    let frame = varied_rgba_frame(width, height);
    let opaque_rgba: Vec<u8> = frame
        .rgba()
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
        .collect();
    let source_frame = ninocut_codec::Frame::new(width, height, opaque_rgba).unwrap();
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&source_frame).unwrap()).unwrap();

    let hdr = root.join("frame.hdr");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&hdr)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "hdr");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let hdr_bytes = std::fs::read(&hdr).unwrap();
    assert!(hdr_bytes.starts_with(b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n"));
    let decoded_hdr = ninocut_codec::decode_hdr_rgba8(&hdr_bytes).unwrap();
    assert_eq!((decoded_hdr.width(), decoded_hdr.height()), (width, height));
    for (source, target) in source_frame
        .rgba()
        .chunks_exact(4)
        .zip(decoded_hdr.rgba().chunks_exact(4))
    {
        for channel in 0..3 {
            assert!(
                source[channel].abs_diff(target[channel]) <= 2,
                "source {source:?}, HDR roundtrip {target:?}"
            );
        }
        assert_eq!(target[3], 255);
    }
    let probed = ok(&session, &["codec", "probe", &path_str(&hdr)]);
    assert_eq!(probed["format"], "hdr");
    assert_eq!(probed["info"]["container"], "hdr");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "hdr");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&hdr), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "hdr");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap(),
        decoded_hdr
    );

    // .pic is an accepted Radiance HDR target/source alias.
    let pic = root.join("alias.pic");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&pic)],
    );
    assert_eq!(converted["output_format"], "hdr");
    assert_eq!(std::fs::read(&pic).unwrap(), hdr_bytes);
    let probed = ok(&session, &["codec", "probe", &path_str(&pic)]);
    assert_eq!(probed["format"], "hdr");
    assert_eq!(probed["info"]["video_codec"], "hdr");

    // codec frames HDR one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&hdr), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "hdr");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_png = frames_out.join("frame-000000.png");
    assert!(frame_png.is_file());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(&frame_png).unwrap()).unwrap();
    assert_eq!(extracted_frame, decoded_hdr);
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&hdr),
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

    // Malformed/truncated HDR fails typed without output.
    let truncated = root.join("truncated.hdr");
    let mut truncated_bytes = hdr_bytes.clone();
    truncated_bytes.pop();
    std::fs::write(&truncated, truncated_bytes).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&bad_out)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    let unsupported = root.join("unsupported.hdr");
    std::fs::write(
        &unsupported,
        b"#?RADIANCE\nFORMAT=32-bit_rle_xyz\n\n-Y 1 +X 1\n\0\0\0\0",
    )
    .unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unsupported),
            &path_str(&root.join("unsupported.png")),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("not supported"),
        "{failure}"
    );

    let oversized = root.join("oversized.hdr");
    std::fs::write(
        &oversized,
        b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 8192 +X 4096\n",
    )
    .unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&oversized),
            &path_str(&root.join("oversized.png")),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("working buffer"),
        "{failure}"
    );

    // Asset import + engine image rendering from HDR.
    let asset_frame = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let asset_hdr = root.join("asset.hdr");
    std::fs::write(&asset_hdr, ninocut_codec::encode_hdr_rgba8(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_hdr),
            "--id",
            "pic_hdr",
            "--filename",
            "pic.hdr",
        ],
    );
    assert_eq!(imported["kind"], "image_hdr");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_hdr",
            "--asset",
            "pic_hdr",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-hdr.png");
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
        "HDR image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 3);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "HDR asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "HDR asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "hdr", json!(["hdr", "pic"]));
}

#[test]
fn codec_icns_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-icns");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 32u32;
    let height = 32u32;
    let frame = varied_rgba_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let icns = root.join("frame.icns");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&icns)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "icns");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let icns_bytes = std::fs::read(&icns).unwrap();
    assert_eq!(&icns_bytes[0..4], b"icns");
    assert_eq!(&icns_bytes[8..12], b"icp5");
    assert_eq!(ninocut_codec::decode_icns(&icns_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&icns)]);
    assert_eq!(probed["format"], "icns");
    assert_eq!(probed["info"]["container"], "icns");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "icns");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&icns), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "icns");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // codec frames ICNS one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&icns), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "icns");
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
            &path_str(&icns),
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

    // Malformed/truncated/unsupported ICNS fails typed without output.
    let truncated = root.join("truncated.icns");
    let mut truncated_bytes = icns_bytes.clone();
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

    let unsupported = root.join("unsupported.icns");
    let mut unsupported_bytes = Vec::new();
    unsupported_bytes.extend_from_slice(b"icns");
    unsupported_bytes.extend_from_slice(&24u32.to_be_bytes());
    unsupported_bytes.extend_from_slice(b"TOC ");
    unsupported_bytes.extend_from_slice(&16u32.to_be_bytes());
    unsupported_bytes.extend_from_slice(&[0u8; 8]);
    std::fs::write(&unsupported, unsupported_bytes).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unsupported),
            &path_str(&root.join("unsupported.png")),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("unsupported") || message.contains("not supported"),
        "{failure}"
    );
    assert!(!root.join("unsupported.png").exists());

    // Asset import + engine image rendering from ICNS.
    let asset_frame = ninocut_codec::Frame::new(32, 32, vec![200, 100, 50, 255].repeat(1024)).unwrap();
    let asset_icns = root.join("asset.icns");
    std::fs::write(&asset_icns, ninocut_codec::encode_icns(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_icns),
            "--id",
            "pic_icns",
            "--filename",
            "pic.icns",
        ],
    );
    assert_eq!(imported["kind"], "image_icns");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_icns",
            "--asset",
            "pic_icns",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-icns.png");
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
        "ICNS image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "ICNS asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "ICNS asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "icns", json!(["icns"]));
}
