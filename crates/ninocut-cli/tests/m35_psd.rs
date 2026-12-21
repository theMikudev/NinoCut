//! M35 CLI integration coverage: PSD codec convert/probe/frames, capabilities,
//! typed errors, RLE/grayscale conversion, and engine still-image asset render.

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
    assert_eq!(entry["limits"]["max_side"], 16_384);
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(entry["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_output_bytes"], 268_435_456u64);
    assert!(entry["notes"].is_string());
}

fn gradient_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            rgba.extend_from_slice(&[
                (index * 5 % 256) as u8,
                (index * 9 % 256) as u8,
                (index * 13 % 256) as u8,
                if index % 3 == 0 { 128 } else { 255 },
            ]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
}

fn uniform_frame(width: u32, height: u32, color: [u8; 4]) -> ninocut_codec::Frame {
    ninocut_codec::Frame::new(width, height, color.repeat((width * height) as usize)).unwrap()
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

fn assert_frame_equal(actual: &Path, expected: &ninocut_codec::Frame) {
    let decoded = ninocut_codec::decode_png(&std::fs::read(actual).unwrap()).unwrap();
    assert_eq!(
        (decoded.width(), decoded.height()),
        (expected.width(), expected.height())
    );
    assert_eq!(decoded.rgba(), expected.rgba());
}

fn psd_header(width: u32, height: u32, channels: u16, depth: u16, mode: u16) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"8BPS");
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 6]);
    bytes.extend_from_slice(&channels.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&depth.to_be_bytes());
    bytes.extend_from_slice(&mode.to_be_bytes());
    bytes
}

#[test]
fn codec_psd_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-psd");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 16u32;
    let height = 12u32;
    let frame = gradient_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let psd = root.join("frame.psd");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&psd)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "psd");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let psd_bytes = std::fs::read(&psd).unwrap();
    assert_eq!(&psd_bytes[0..4], b"8BPS");
    assert_eq!(&psd_bytes[4..6], &[0u8, 1]);
    assert_eq!(&psd_bytes[6..12], &[0u8; 6]);
    assert_eq!(u16::from_be_bytes(psd_bytes[12..14].try_into().unwrap()), 4);
    assert_eq!(
        u32::from_be_bytes(psd_bytes[14..18].try_into().unwrap()),
        height
    );
    assert_eq!(
        u32::from_be_bytes(psd_bytes[18..22].try_into().unwrap()),
        width
    );
    assert_eq!(psd_bytes[22], 0);
    assert_eq!(psd_bytes[23], 8);
    assert_eq!(psd_bytes[24], 0);
    assert_eq!(psd_bytes[25], 3);
    assert_eq!(&psd_bytes[26..38], &[0u8; 12]);
    assert_eq!(&psd_bytes[38..40], &[0u8, 0], "Raw compression");
    let pixels = (width * height) as usize;
    assert_eq!(psd_bytes.len(), 40 + pixels * 4);
    let source_rgba = frame.rgba();
    assert_eq!(psd_bytes[40], source_rgba[0], "R plane first pixel");
    assert_eq!(psd_bytes[40 + pixels], source_rgba[1], "G plane first pixel");
    assert_eq!(
        psd_bytes[40 + pixels * 2],
        source_rgba[2],
        "B plane first pixel"
    );
    assert_eq!(
        psd_bytes[40 + pixels * 3],
        source_rgba[3],
        "A plane first pixel"
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&psd)]);
    assert_eq!(probed["format"], "psd");
    assert_eq!(probed["info"]["container"], "psd");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "psd");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_color_mode"], "rgb");
    assert_eq!(probed["info"]["image_compression"], "raw");
    assert!(probed["info"]["image_colorspace"].is_null());

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&psd), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "psd");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert_frame_equal(&roundtrip_png, &frame);

    // Deterministic opaque PSD encodes 3 channels.
    let opaque = uniform_frame(24, 16, [30, 140, 210, 255]);
    let opaque_png = root.join("opaque.png");
    std::fs::write(&opaque_png, ninocut_codec::encode_png(&opaque).unwrap()).unwrap();
    let first = root.join("opaque-a.psd");
    let second = root.join("opaque-b.psd");
    for destination in [&first, &second] {
        let converted = ok(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&opaque_png),
                &path_str(destination),
            ],
        );
        assert_eq!(converted["output_format"], "psd");
    }
    let first_bytes = std::fs::read(&first).unwrap();
    assert_eq!(first_bytes, std::fs::read(&second).unwrap());
    assert_eq!(u16::from_be_bytes(first_bytes[12..14].try_into().unwrap()), 3);
    let probed_opaque = ok(&session, &["codec", "probe", &path_str(&first)]);
    assert_eq!(probed_opaque["format"], "psd");
    assert_eq!(probed_opaque["info"]["image_channels"], 3);
    assert_eq!(probed_opaque["info"]["image_color_type"], "rgb");
    assert_eq!(probed_opaque["info"]["image_color_mode"], "rgb");
    assert_eq!(probed_opaque["info"]["image_compression"], "raw");
    let opaque_roundtrip = root.join("opaque-roundtrip.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&first),
            &path_str(&opaque_roundtrip),
        ],
    );
    assert_frame_equal(&opaque_roundtrip, &opaque);

    // codec frames PSD one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&psd), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "psd");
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
            &path_str(&psd),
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

    // Audio/image kind mismatches and malformed/unsupported PSD conversions.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.psd")),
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
            &path_str(&psd),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));

    let truncated = root.join("truncated.psd");
    std::fs::write(&truncated, &psd_bytes[..psd_bytes.len() - 1]).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&bad_out)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated") || message.contains("trailing"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    let mut zip_psd = psd_bytes.clone();
    zip_psd[38..40].copy_from_slice(&2u16.to_be_bytes());
    let zip_path = root.join("zip.psd");
    std::fs::write(&zip_path, &zip_psd).unwrap();
    let zip_out = root.join("zip.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&zip_path), &path_str(&zip_out)],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("zip") || message.contains("compression"), "{failure}");
    assert!(!zip_out.exists());

    let mut psb_bytes = psd_bytes.clone();
    psb_bytes[4..6].copy_from_slice(&2u16.to_be_bytes());
    let psb_path = root.join("psb.psd");
    std::fs::write(&psb_path, &psb_bytes).unwrap();
    let psb_out = root.join("psb.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&psb_path), &path_str(&psb_out)],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("psb") || message.contains("version"), "{failure}");
    assert!(!psb_out.exists());

    // RLE grayscale PSD fixture converts through CLI and probes metadata.
    let mut rle_psd = psd_header(2, 2, 1, 8, 1);
    rle_psd.extend_from_slice(&[0u8; 12]);
    rle_psd.extend_from_slice(&1u16.to_be_bytes());
    rle_psd.extend_from_slice(&[0, 3, 0, 3]);
    rle_psd.extend_from_slice(&[0x01, 10, 20, 0x01, 30, 40]);
    let rle_path = root.join("gray-rle.psd");
    std::fs::write(&rle_path, &rle_psd).unwrap();
    let probed_rle = ok(&session, &["codec", "probe", &path_str(&rle_path)]);
    assert_eq!(probed_rle["format"], "psd");
    assert_eq!(probed_rle["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed_rle["info"]["image_channels"], 1);
    assert_eq!(probed_rle["info"]["image_color_type"], "grayscale");
    assert_eq!(probed_rle["info"]["image_color_mode"], "grayscale");
    assert_eq!(probed_rle["info"]["image_compression"], "rle");
    let gray_png = root.join("gray-rle.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rle_path),
            &path_str(&gray_png),
        ],
    );
    let gray_decoded = ninocut_codec::decode_png(&std::fs::read(&gray_png).unwrap()).unwrap();
    assert_eq!((gray_decoded.width(), gray_decoded.height()), (2, 2));
    assert_eq!(
        gray_decoded.rgba(),
        &[10, 10, 10, 255, 20, 20, 20, 255, 30, 30, 30, 255, 40, 40, 40, 255]
    );

    // Asset import + engine render from PSD.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.psd");
    std::fs::write(&asset_path, ninocut_codec::encode_psd(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_psd",
            "--filename",
            "pic.psd",
        ],
    );
    assert_eq!(imported["kind"], "image_psd");
    assert_eq!(imported["path"], "assets/pic.psd");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_psd",
            "--asset",
            "pic_psd",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-psd.png");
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
        "PSD image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "PSD asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "PSD assets must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "psd", json!(["psd"]));
}