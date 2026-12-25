//! M35 CLI integration coverage: DDS image codec, codec
//! convert/probe/frames, capabilities, probe metadata, and engine assets.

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
    assert_eq!(entry["limits"]["max_side"], 16384);
    assert_eq!(entry["limits"]["max_pixels"], 67108864);
    assert_eq!(entry["limits"]["max_input_bytes"], 268435456);
    assert_eq!(entry["limits"]["max_output_bytes"], 268435456);
    let notes = entry["notes"].as_str().unwrap();
    assert!(notes.contains("A8R8G8B8"), "{notes}");
    assert!(notes.contains("DXT1"), "{notes}");
    assert!(notes.contains("ATI1"), "{notes}");
    assert!(notes.contains("BC4U"), "{notes}");
    assert!(notes.contains("BC4_UNORM"), "{notes}");
    assert!(notes.contains("BC4_SNORM"), "{notes}");
    assert!(notes.contains("DX10"), "{notes}");
    assert!(notes.contains("BC6H"), "{notes}");
    assert!(notes.contains("BC7"), "{notes}");
    assert!(notes.to_lowercase().contains("cubemaps"), "{notes}");
}

fn dxt1_dds_4x4() -> Vec<u8> {
    let mut out = Vec::with_capacity(136);
    out.extend_from_slice(b"DDS ");
    let fields: [u32; 31] = [
        124,
        0x0000_1007,
        4,
        4,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        32,
        0x4,
        u32::from_le_bytes(*b"DXT1"),
        0,
        0,
        0,
        0,
        0,
        0x1000,
        0,
        0,
        0,
        0,
    ];
    for value in fields {
        out.extend_from_slice(&value.to_le_bytes());
    }
    assert_eq!(out.len(), 128);
    // c0 = red (0xF800), c1 = blue (0x001F); indices cycle 0,1,2,3.
    out.extend_from_slice(&0xF800u16.to_le_bytes());
    out.extend_from_slice(&0x001Fu16.to_le_bytes());
    let mut bits = 0u32;
    for index in 0..16u32 {
        bits |= (index % 4) << (2 * index);
    }
    out.extend_from_slice(&bits.to_le_bytes());
    out
}

fn from_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "hex string must have even length");
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex"))
        .collect()
}

fn dx10_dds_4x4(dxgi_format: u32, misc_flags2: u32, block: &[u8]) -> Vec<u8> {
    assert_eq!(block.len(), 16);
    let mut out = dxt1_dds_4x4();
    out.truncate(128);
    out[84..88].copy_from_slice(b"DX10");
    out.extend_from_slice(&dxgi_format.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&misc_flags2.to_le_bytes());
    out.extend_from_slice(block);
    out
}

fn bc4_dds_4x4(fourcc: [u8; 4], alpha: u8) -> Vec<u8> {
    let mut out = dxt1_dds_4x4();
    out.truncate(128);
    out[84..88].copy_from_slice(&fourcc);
    // alpha0 = alpha, alpha1 = 0, all selectors = 0 -> [alpha, 0, 0, 255].
    out.extend_from_slice(&[alpha, 0, 0, 0, 0, 0, 0, 0]);
    out
}

#[test]
fn codec_dds_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-dds");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 5u32;
    let height = 3u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> DDS and DDS -> PNG preserve RGBA exactly.
    let dds = root.join("frame.dds");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&dds)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "dds");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let dds_bytes = std::fs::read(&dds).unwrap();
    assert_eq!(&dds_bytes[0..4], b"DDS ");
    assert_eq!(
        u32::from_le_bytes(dds_bytes[4..8].try_into().unwrap()),
        124
    );
    assert_eq!(
        u32::from_le_bytes(dds_bytes[88..92].try_into().unwrap()),
        32
    );
    assert_eq!(dds_bytes.len(), 128 + (width * height * 4) as usize);
    assert_eq!(ninocut_codec::decode_dds(&dds_bytes).unwrap(), frame);
    let probed = ok(&session, &["codec", "probe", &path_str(&dds)]);
    assert_eq!(probed["format"], "dds");
    assert_eq!(probed["info"]["container"], "dds");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["video_codec"], "dds");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 32);
    assert_eq!(probed["info"]["video_pixel_format"], "A8R8G8B8");
    assert_eq!(probed["info"]["has_audio"], false);

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&dds), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "dds");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(decoded_png, frame);

    // Opaque frame converts through DDS and survives the round trip.
    let opaque = ninocut_codec::Frame::new(4, 4, vec![200, 100, 50, 255].repeat(16)).unwrap();
    let opaque_dds = root.join("opaque.dds");
    std::fs::write(&opaque_dds, ninocut_codec::encode_dds(&opaque).unwrap()).unwrap();
    let opaque_png = root.join("opaque.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&opaque_dds),
            &path_str(&opaque_png),
        ],
    );
    assert_eq!(converted["input_format"], "dds");
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&opaque_png).unwrap()).unwrap(),
        opaque
    );

    // Handcrafted DXT1 compressed DDS converts through the CLI and probe
    // reports the block format metadata.
    let compressed_path = root.join("compressed.dds");
    std::fs::write(&compressed_path, dxt1_dds_4x4()).unwrap();
    let compressed_probe = ok(&session, &["codec", "probe", &path_str(&compressed_path)]);
    assert_eq!(compressed_probe["format"], "dds");
    assert_eq!(compressed_probe["info"]["video_bits_per_pixel"], 4);
    assert_eq!(compressed_probe["info"]["video_pixel_format"], "DXT1");
    let compressed_png = root.join("compressed.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&compressed_path),
            &path_str(&compressed_png),
        ],
    );
    assert_eq!(converted["input_format"], "dds");
    let compressed_frame =
        ninocut_codec::decode_png(&std::fs::read(&compressed_png).unwrap()).unwrap();
    assert_eq!((compressed_frame.width(), compressed_frame.height()), (4, 4));
    assert_eq!(&compressed_frame.rgba()[0..4], &[255, 0, 0, 255]);
    assert_eq!(&compressed_frame.rgba()[4..8], &[0, 0, 255, 255]);
    assert_eq!(&compressed_frame.rgba()[8..12], &[170, 0, 85, 255]);

    // Handcrafted BC4 (ATI1/BC4U) compressed DDS probe/convert and signed rejection.
    let bc4 = root.join("bc4.dds");
    let bc4_bytes = bc4_dds_4x4(*b"ATI1", 200);
    std::fs::write(&bc4, &bc4_bytes).unwrap();
    let bc4_probe = ok(&session, &["codec", "probe", &path_str(&bc4)]);
    assert_eq!(bc4_probe["format"], "dds");
    assert_eq!(bc4_probe["info"]["video_bits_per_pixel"], 4);
    assert_eq!(bc4_probe["info"]["video_pixel_format"], "ATI1");
    assert_eq!(bc4_probe["info"]["image_compression"], "bc4");
    let bc4u = root.join("bc4u.dds");
    std::fs::write(&bc4u, bc4_dds_4x4(*b"BC4U", 200)).unwrap();
    let bc4u_probe = ok(&session, &["codec", "probe", &path_str(&bc4u)]);
    assert_eq!(bc4u_probe["info"]["video_pixel_format"], "BC4U");
    assert_eq!(bc4u_probe["info"]["video_bits_per_pixel"], 4);
    let bc4_png = root.join("bc4.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&bc4),
            &path_str(&bc4_png),
        ],
    );
    assert_eq!(converted["input_format"], "dds");
    let bc4_frame = ninocut_codec::decode_png(&std::fs::read(&bc4_png).unwrap()).unwrap();
    assert_eq!((bc4_frame.width(), bc4_frame.height()), (4, 4));
    assert_eq!(&bc4_frame.rgba()[0..4], &[200, 0, 0, 255]);
    let signed = root.join("signed.dds");
    let mut signed_bytes = bc4_bytes.clone();
    signed_bytes[84..88].copy_from_slice(b"BC4S");
    std::fs::write(&signed, signed_bytes).unwrap();
    let signed_out = root.join("signed.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&signed),
            &path_str(&signed_out),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("BC4S"),
        "{failure}"
    );
    assert!(!signed_out.exists());

    // codec frames DDS one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&dds),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "dds");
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
            &path_str(&dds),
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

    // Truncated and malformed DDS fail typed CLI JSON without output.
    let truncated = root.join("truncated.dds");
    let mut truncated_bytes = dds_bytes.clone();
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
    let malformed = root.join("malformed.dds");
    let mut malformed_bytes = dds_bytes.clone();
    malformed_bytes[4..8].copy_from_slice(&123u32.to_le_bytes());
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
            .contains("decode"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Asset import + engine image rendering from DDS.
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&opaque_dds),
            "--id",
            "pic_dds",
            "--filename",
            "pic.dds",
        ],
    );
    assert_eq!(imported["kind"], "image_dds");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_dds",
            "--asset",
            "pic_dds",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-dds.png");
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
        "DDS image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert!(pixel[1].abs_diff(100) <= 1, "{pixel:?}");
    assert!(pixel[2].abs_diff(50) <= 1, "{pixel:?}");
    assert_eq!(pixel[3], 255);

    // Compressed BC4 DDS asset import + engine rendering/validation.
    let imported_bc4 = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&bc4),
            "--id",
            "pic_bc4",
            "--filename",
            "pic_bc4.dds",
        ],
    );
    assert_eq!(imported_bc4["kind"], "image_dds");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_bc4",
            "--asset",
            "pic_bc4",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_bc4 = root.join("asset-render-dds-bc4.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            "--output",
            &path_str(&rendered_bc4),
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
        "BC4 DDS image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_bc4).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert_eq!(pixel[1], 0, "{pixel:?}");
    assert_eq!(pixel[2], 0, "{pixel:?}");
    assert_eq!(pixel[3], 255);

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "DDS asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "DDS asset must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "dds", json!(["dds"]));
}
#[test]
fn codec_dds_probe_convert_frames_bc6h_bc7() {
    let session = TestSession::new("m35-dds-bc67");
    let root = session.root.clone();

    let bc7_block = from_hex("4020f95f60e0075a1132547698badcfe");
    let bc7_expected = from_hex(
        "80fe180685ef26118adc371f8fcd442a93bd523498ae5f3f9e9b704da28c7e58\
         a77d8b63ab6e996eb15baa7cb64cb787ba3cc591bf2dd29cc41ae3aac90bf1b5",
    );
    let gradient_block = from_hex("032dbe20c38d34e67e77777777777777");
    let gradient_expected = from_hex(
        "656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff\
         656788ff656788ff656788ff656788ff656788ff656788ff656788ff656788ff",
    );
    let sf16_block = from_hex("83256420630919c89299999999999999");
    let sf16_expected = from_hex(
        "ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff\
         ff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffffff69ffff",
    );

    let cases = [
        ("bc7.dds", 98u32, "BC7_UNORM", "bc7", &bc7_block, &bc7_expected),
        ("bc7_srgb.dds", 99, "BC7_UNORM_SRGB", "bc7", &bc7_block, &bc7_expected),
        ("bc6h_uf16.dds", 95, "BC6H_UF16", "bc6h", &gradient_block, &gradient_expected),
        ("bc6h_sf16.dds", 96, "BC6H_SF16", "bc6h", &sf16_block, &sf16_expected),
    ];
    for (file_name, dxgi, label, compression, block, expected) in cases {
        let path = root.join(file_name);
        std::fs::write(&path, dx10_dds_4x4(dxgi, 0, block)).unwrap();
        let probed = ok(&session, &["codec", "probe", &path_str(&path)]);
        assert_eq!(probed["format"], "dds");
        assert_eq!(probed["info"]["width"], 4);
        assert_eq!(probed["info"]["height"], 4);
        assert_eq!(probed["info"]["video_codec"], "dds");
        assert_eq!(probed["info"]["video_bits_per_pixel"], 8);
        assert_eq!(probed["info"]["video_pixel_format"], label);
        assert_eq!(probed["info"]["image_compression"], compression);

        let png_path = root.join(format!("{file_name}.png"));
        let converted = ok(
            &session,
            &["codec", "convert", &path_str(&path), &path_str(&png_path)],
        );
        assert_eq!(converted["input_format"], "dds");
        assert_eq!(converted["output_format"], "png");
        assert_eq!(converted["width"], 4);
        assert_eq!(converted["height"], 4);
        let decoded = ninocut_codec::decode_png(&std::fs::read(&png_path).unwrap()).unwrap();
        assert_eq!(decoded.rgba(), expected.as_slice(), "{file_name}");

        let frames_out = root.join(format!("{file_name}-frames"));
        let extracted = ok(
            &session,
            &["codec", "frames", &path_str(&path), &path_str(&frames_out)],
        );
        assert_eq!(extracted["format"], "dds");
        assert_eq!(extracted["frames"], 1);
        let frame = ninocut_codec::decode_png(
            &std::fs::read(frames_out.join("frame-000000.png")).unwrap(),
        )
        .unwrap();
        assert_eq!(frame.rgba(), expected.as_slice(), "{file_name} frame");
    }

    // BC7 OPAQUE alpha mode forces alpha 255 through CLI convert as well.
    let transparent_block = from_hex("108c62253dc0cb1be53638e574c72a87");
    let opaque_path = root.join("bc7_opaque.dds");
    std::fs::write(&opaque_path, dx10_dds_4x4(98, 3, &transparent_block)).unwrap();
    let opaque_png = root.join("bc7_opaque.png");
    ok(
        &session,
        &["codec", "convert", &path_str(&opaque_path), &path_str(&opaque_png)],
    );
    let frame = ninocut_codec::decode_png(&std::fs::read(&opaque_png).unwrap()).unwrap();
    assert!(frame.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
}
