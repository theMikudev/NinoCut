//! M35 CLI integration coverage: KTX2 image codec, codec
//! convert/probe/frames, capabilities, probe metadata, and engine assets.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

const KTX2_IDENTIFIER: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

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
    assert_eq!(entry["limits"]["max_side"], 16384);
    assert_eq!(entry["limits"]["max_pixels"], 67108864);
    assert_eq!(entry["limits"]["max_input_bytes"], 268435456);
    assert_eq!(entry["limits"]["max_output_bytes"], 268435456);
    let notes = entry["notes"].as_str().unwrap();
    assert!(notes.contains("KTX2"), "{notes}");
    assert!(notes.contains("vkFormat"), "{notes}");
    assert!(notes.contains("R8G8B8A8_UNORM"), "{notes}");
    assert!(notes.contains("BasisLZ"), "{notes}");
    assert!(notes.contains("Zstandard"), "{notes}");
    assert!(notes.contains("supercompression"), "{notes}");
    assert!(notes.to_lowercase().contains("cubemap"), "{notes}");
    assert!(notes.to_lowercase().contains("premultiplied"), "{notes}");
}

#[test]
fn codec_ktx2_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-ktx2");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 5u32;
    let height = 3u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> KTX2 and KTX2 -> PNG preserve RGBA exactly.
    let ktx2 = root.join("frame.ktx2");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&ktx2)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "ktx2");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let ktx2_bytes = std::fs::read(&ktx2).unwrap();
    assert_eq!(&ktx2_bytes[0..12], &KTX2_IDENTIFIER);
    assert_eq!(
        u32::from_le_bytes(ktx2_bytes[12..16].try_into().unwrap()),
        37
    );
    assert_eq!(
        u32::from_le_bytes(ktx2_bytes[16..20].try_into().unwrap()),
        1
    );
    assert_eq!(
        u32::from_le_bytes(ktx2_bytes[20..24].try_into().unwrap()),
        width
    );
    assert_eq!(
        u32::from_le_bytes(ktx2_bytes[24..28].try_into().unwrap()),
        height
    );
    assert_eq!(
        ktx2_bytes.len(),
        196 + (width * height * 4) as usize
    );
    assert_eq!(ninocut_codec::decode_ktx2(&ktx2_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&ktx2)]);
    assert_eq!(probed["format"], "ktx2");
    assert_eq!(probed["info"]["container"], "ktx2");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "ktx2");
    assert_eq!(probed["info"]["image_vk_format"], 37);
    assert_eq!(probed["info"]["image_type_size"], 1);
    assert_eq!(probed["info"]["image_mip_levels"], 1);
    assert_eq!(probed["info"]["video_bits_per_pixel"], 32);
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&ktx2),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "ktx2");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // Opaque frame converts through KTX2 and survives the round trip.
    let opaque = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let opaque_ktx2 = root.join("opaque.ktx2");
    std::fs::write(&opaque_ktx2, ninocut_codec::encode_ktx2(&opaque).unwrap()).unwrap();
    let opaque_png = root.join("opaque.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&opaque_ktx2),
            &path_str(&opaque_png),
        ],
    );
    assert_eq!(converted["input_format"], "ktx2");
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&opaque_png).unwrap()).unwrap(),
        opaque
    );

    // codec frames KTX2 one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&ktx2),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "ktx2");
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
            &path_str(&ktx2),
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

    // Truncated and malformed KTX2 fail typed CLI JSON without output.
    let truncated = root.join("truncated.ktx2");
    let mut truncated_bytes = ktx2_bytes.clone();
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
    let malformed = root.join("malformed.ktx2");
    let mut malformed_bytes = ktx2_bytes.clone();
    malformed_bytes[104..108].copy_from_slice(&91u32.to_le_bytes());
    std::fs::write(&malformed, malformed_bytes).unwrap();
    let bad_out = root.join("malformed.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&malformed),
            &path_str(&bad_out),
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("dfd"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Unsupported supercompression fails typed not_implemented.
    let compressed = root.join("zstd.ktx2");
    let mut compressed_bytes = ktx2_bytes.clone();
    compressed_bytes[44..48].copy_from_slice(&2u32.to_le_bytes());
    std::fs::write(&compressed, compressed_bytes).unwrap();
    let bad_out = root.join("zstd.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&compressed),
            &path_str(&bad_out),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Zstandard"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Asset import + engine image rendering from KTX2.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&opaque_ktx2),
            "--id",
            "pic_ktx2",
            "--filename",
            "pic.ktx2",
        ],
    );
    assert_eq!(imported["kind"], "image_ktx2");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_ktx2",
            "--asset",
            "pic_ktx2",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-ktx2.png");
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
        "KTX2 image asset render must load cleanly: {warnings:?}"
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
        "KTX2 asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "KTX2 asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "ktx2", json!(["ktx2"]));
}
