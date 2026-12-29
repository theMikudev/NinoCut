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

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn bc1_block(color0: u16, color1: u16, indices: &[u8; 16]) -> Vec<u8> {
    let mut bits = 0u32;
    for (index, selector) in indices.iter().enumerate() {
        bits |= u32::from(*selector & 0x3) << (2 * index as u32);
    }
    let mut out = Vec::with_capacity(8);
    out.extend_from_slice(&color0.to_le_bytes());
    out.extend_from_slice(&color1.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out
}

fn bc4_block(alpha0: u8, alpha1: u8, indices: &[u8; 16]) -> Vec<u8> {
    let mut bits = 0u64;
    for (index, selector) in indices.iter().enumerate() {
        bits |= u64::from(*selector & 0x7) << (3 * index as u32);
    }
    let mut out = Vec::with_capacity(8);
    out.push(alpha0);
    out.push(alpha1);
    out.extend_from_slice(&bits.to_le_bytes()[..6]);
    out
}

fn compressed_ktx2_dfd(vk_format: u32) -> Vec<u8> {
    let (block_bytes, model, samples): (u8, u8, &[(u32, u8, u8)]) = match vk_format {
        131 | 132 => (8, 128, &[(0, 64, 0)]),
        133 | 134 => (8, 128, &[(0, 64, 1)]),
        137 | 138 => (16, 130, &[(0, 64, 15), (64, 64, 0)]),
        139 => (8, 131, &[(0, 64, 0)]),
        141 => (16, 132, &[(0, 64, 0), (64, 64, 1)]),
        143 | 144 => (16, 133, &[(0, 128, 0)]),
        145 | 146 => (16, 134, &[(0, 128, 0)]),
        147 | 148 => (8, 161, &[(0, 64, 2)]),
        151 | 152 => (16, 161, &[(0, 64, 15), (64, 64, 2)]),
        _ => panic!("unsupported test vkFormat {vk_format}"),
    };
    let srgb = matches!(vk_format, 132 | 134 | 138 | 146 | 148 | 152);
    let transfer = if srgb { 2u32 } else { 1u32 };
    let block = 24 + 16 * samples.len();
    let mut dfd = Vec::new();
    push_u32(&mut dfd, (4 + block) as u32);
    push_u32(&mut dfd, 0);
    push_u32(&mut dfd, 2 | ((block as u32) << 16));
    push_u32(
        &mut dfd,
        u32::from(model) | (1 << 8) | (transfer << 16),
    );
    push_u32(&mut dfd, 0x0000_0303);
    push_u32(&mut dfd, u32::from(block_bytes));
    push_u32(&mut dfd, 0);
    for &(bit_offset, bit_length, channel) in samples {
        let (channel_byte, sample_lower, sample_upper) = match vk_format {
            143 => (channel | 0x80, 0, 0x3F80_0000u32),
            144 => (channel | 0xC0, 0xBF80_0000, 0x3F80_0000),
            _ => (
                if channel == 15 && srgb {
                    channel | 0x10
                } else {
                    channel
                },
                0,
                u32::MAX,
            ),
        };
        push_u32(
            &mut dfd,
            bit_offset
                | ((u32::from(bit_length) - 1) << 16)
                | (u32::from(channel_byte) << 24),
        );
        push_u32(&mut dfd, 0);
        push_u32(&mut dfd, sample_lower);
        push_u32(&mut dfd, sample_upper);
    }
    dfd
}

fn build_compressed_ktx2(vk_format: u32, width: u32, height: u32, level0: &[u8]) -> Vec<u8> {
    let block_bytes = if matches!(vk_format, 137 | 138 | 141 | 143 | 144 | 145 | 146 | 151 | 152) {
        16usize
    } else {
        8usize
    };
    let expected =
        (((width as usize + 3) / 4) * ((height as usize + 3) / 4)) * block_bytes;
    assert_eq!(level0.len(), expected);
    let dfd = compressed_ktx2_dfd(vk_format);
    let dfd_offset = 80 + 24;
    let dfd_end = dfd_offset + dfd.len();
    let align = block_bytes;
    let level0_offset = (dfd_end + align - 1) / align * align;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&KTX2_IDENTIFIER);
    push_u32(&mut bytes, vk_format);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, width);
    push_u32(&mut bytes, height);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, 1);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, dfd_offset as u32);
    push_u32(&mut bytes, dfd.len() as u32);
    push_u32(&mut bytes, 0);
    push_u32(&mut bytes, 0);
    push_u64(&mut bytes, 0);
    push_u64(&mut bytes, 0);
    push_u64(&mut bytes, level0_offset as u64);
    push_u64(&mut bytes, level0.len() as u64);
    push_u64(&mut bytes, level0.len() as u64);
    bytes.extend_from_slice(&dfd);
    while bytes.len() < level0_offset {
        bytes.push(0);
    }
    bytes.extend_from_slice(level0);
    bytes
}

fn from_hex(hex: &str) -> Vec<u8> {
    assert!(hex.len() % 2 == 0, "hex string must have even length");
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).expect("valid hex"))
        .collect()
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
    assert!(notes.contains("BC1_RGB_UNORM"), "{notes}");
    assert!(notes.contains("BC1_RGBA_UNORM"), "{notes}");
    assert!(notes.contains("BC3_UNORM"), "{notes}");
    assert!(notes.contains("BC4_UNORM"), "{notes}");
    assert!(notes.contains("BC4_SNORM"), "{notes}");
    assert!(notes.contains("BC6H"), "{notes}");
    assert!(notes.contains("BC7"), "{notes}");
    assert!(notes.contains("ETC2_R8G8B8_UNORM"), "{notes}");
    assert!(notes.contains("ETC2_R8G8B8A8_UNORM"), "{notes}");
    assert!(notes.contains("EAC"), "{notes}");
    assert!(notes.contains("punchthrough"), "{notes}");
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

    // Handcrafted BC4 and BC1_RGBA block-compressed KTX2 probe/convert/frames.
    let bc4_path = root.join("bc4.ktx2");
    let bc4_bytes = build_compressed_ktx2(139, 4, 4, &bc4_block(200, 0, &[0; 16]));
    std::fs::write(&bc4_path, &bc4_bytes).unwrap();
    let bc4_probe = ok(&session, &["codec", "probe", &path_str(&bc4_path)]);
    assert_eq!(bc4_probe["format"], "ktx2");
    assert_eq!(bc4_probe["info"]["image_vk_format"], 139);
    assert_eq!(bc4_probe["info"]["image_type_size"], 1);
    assert_eq!(bc4_probe["info"]["image_mip_levels"], 1);
    assert_eq!(bc4_probe["info"]["video_bits_per_pixel"], 4);
    assert_eq!(bc4_probe["info"]["video_pixel_format"], "BC4_UNORM");
    assert_eq!(bc4_probe["info"]["image_compression"], "bc4");
    let bc4_png = root.join("bc4.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&bc4_path),
            &path_str(&bc4_png),
        ],
    );
    assert_eq!(converted["input_format"], "ktx2");
    let bc4_frame = ninocut_codec::decode_png(&std::fs::read(&bc4_png).unwrap()).unwrap();
    assert_eq!((bc4_frame.width(), bc4_frame.height()), (4, 4));
    assert_eq!(&bc4_frame.rgba()[0..4], &[200, 0, 0, 255]);
    let compressed_frames_out = root.join("compressed-frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&bc4_path),
            &path_str(&compressed_frames_out),
        ],
    );
    assert_eq!(extracted["format"], "ktx2");
    assert_eq!(extracted["frames"], 1);
    let extracted_frame = ninocut_codec::decode_png(
        &std::fs::read(compressed_frames_out.join("frame-000000.png")).unwrap(),
    )
    .unwrap();
    assert_eq!(&extracted_frame.rgba()[0..4], &[200, 0, 0, 255]);
    let bc1_path = root.join("bc1.ktx2");
    std::fs::write(
        &bc1_path,
        build_compressed_ktx2(133, 4, 4, &bc1_block(0x001F, 0xF800, &[0; 16])),
    )
    .unwrap();
    let bc1_probe = ok(&session, &["codec", "probe", &path_str(&bc1_path)]);
    assert_eq!(bc1_probe["info"]["image_vk_format"], 133);
    assert_eq!(bc1_probe["info"]["video_bits_per_pixel"], 4);
    assert_eq!(bc1_probe["info"]["video_pixel_format"], "BC1_RGBA_UNORM");
    assert_eq!(bc1_probe["info"]["image_compression"], "bc1");
    let mut snorm_bytes = bc4_bytes.clone();
    snorm_bytes[12..16].copy_from_slice(&140u32.to_le_bytes());
    let snorm = root.join("bc4_snorm.ktx2");
    std::fs::write(&snorm, snorm_bytes).unwrap();
    let snorm_out = root.join("bc4_snorm.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&snorm),
            &path_str(&snorm_out),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("BC4_SNORM"),
        "{failure}"
    );
    assert!(!snorm_out.exists());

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

    // Compressed BC4 KTX2 asset import + engine rendering/validation.
    let imported_bc4 = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&bc4_path),
            "--id",
            "pic_ktx2_bc4",
            "--filename",
            "pic_bc4.ktx2",
        ],
    );
    assert_eq!(imported_bc4["kind"], "image_ktx2");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_ktx2_bc4",
            "--asset",
            "pic_ktx2_bc4",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_bc4 = root.join("asset-render-ktx2-bc4.png");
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
        "BC4 KTX2 image asset render must load cleanly: {warnings:?}"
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

#[test]
fn codec_ktx2_probe_convert_frames_bc6h_bc7() {
    let session = TestSession::new("m35-ktx2-bc67");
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
        ("bc6h_uf16.ktx2", 143u32, "BC6H_UFLOAT", "bc6h", &gradient_block, &gradient_expected),
        ("bc6h_sf16.ktx2", 144, "BC6H_SFLOAT", "bc6h", &sf16_block, &sf16_expected),
        ("bc7.ktx2", 145, "BC7_UNORM", "bc7", &bc7_block, &bc7_expected),
        ("bc7_srgb.ktx2", 146, "BC7_SRGB", "bc7", &bc7_block, &bc7_expected),
    ];
    for (file_name, vk_format, label, compression, block, expected) in cases {
        let path = root.join(file_name);
        std::fs::write(&path, build_compressed_ktx2(vk_format, 4, 4, block)).unwrap();
        let probed = ok(&session, &["codec", "probe", &path_str(&path)]);
        assert_eq!(probed["format"], "ktx2");
        assert_eq!(probed["info"]["width"], 4);
        assert_eq!(probed["info"]["height"], 4);
        assert_eq!(probed["info"]["video_codec"], "ktx2");
        assert_eq!(probed["info"]["image_vk_format"], vk_format);
        assert_eq!(probed["info"]["image_type_size"], 1);
        assert_eq!(probed["info"]["image_mip_levels"], 1);
        assert_eq!(probed["info"]["video_bits_per_pixel"], 8);
        assert_eq!(probed["info"]["video_pixel_format"], label);
        assert_eq!(probed["info"]["image_compression"], compression);

        let png_path = root.join(format!("{file_name}.png"));
        let converted = ok(
            &session,
            &["codec", "convert", &path_str(&path), &path_str(&png_path)],
        );
        assert_eq!(converted["input_format"], "ktx2");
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
        assert_eq!(extracted["format"], "ktx2");
        assert_eq!(extracted["frames"], 1);
        let frame = ninocut_codec::decode_png(
            &std::fs::read(frames_out.join("frame-000000.png")).unwrap(),
        )
        .unwrap();
        assert_eq!(frame.rgba(), expected.as_slice(), "{file_name} frame");
    }

    // BC7_SRGB returns the same stored bytes as BC7_UNORM.
    let unorm_png = root.join("bc7.ktx2.png");
    let srgb_png = root.join("bc7_srgb.ktx2.png");
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&unorm_png).unwrap()).unwrap(),
        ninocut_codec::decode_png(&std::fs::read(&srgb_png).unwrap()).unwrap()
    );
}

#[test]
fn codec_ktx2_probe_convert_frames_etc2() {
    let session = TestSession::new("m35-ktx2-etc2");
    let root = session.root.clone();

    let rgb_block = from_hex("4eb39881ccccaaaa");
    let rgb_expected = from_hex(
        "56cdabff56cdabff56cdabff56cdabff80f7d5ff80f7d5ff80f7d5ff80f7d5ff\
         ec3186ffec3186ffec3186ffec3186ffe62b80ffe62b80ffe62b80ffe62b80ff",
    );
    let mut rgba_block = from_hex("672d053977053977");
    rgba_block.extend_from_slice(&from_hex("fbf000fb00000000"));
    let rgba_expected = from_hex(
        "ffff0065ffff0067ffff0065ffff0067ffff0063ffff0069ffff0063ffff0069\
         ffff0061ffff006bffff0061ffff006bffff0053ffff0079ffff0053ffff0079",
    );

    let cases = [
        (
            "etc2_rgb.ktx2",
            147u32,
            "ETC2_R8G8B8_UNORM",
            "etc2",
            &rgb_block,
            &rgb_expected,
        ),
        (
            "etc2_rgb_srgb.ktx2",
            148,
            "ETC2_R8G8B8_SRGB",
            "etc2",
            &rgb_block,
            &rgb_expected,
        ),
        (
            "etc2_rgba.ktx2",
            151,
            "ETC2_R8G8B8A8_UNORM",
            "etc2a",
            &rgba_block,
            &rgba_expected,
        ),
        (
            "etc2_rgba_srgb.ktx2",
            152,
            "ETC2_R8G8B8A8_SRGB",
            "etc2a",
            &rgba_block,
            &rgba_expected,
        ),
    ];
    for (file_name, vk_format, label, compression, block, expected) in cases {
        let path = root.join(file_name);
        std::fs::write(&path, build_compressed_ktx2(vk_format, 4, 4, block)).unwrap();
        let probed = ok(&session, &["codec", "probe", &path_str(&path)]);
        assert_eq!(probed["format"], "ktx2");
        assert_eq!(probed["info"]["width"], 4);
        assert_eq!(probed["info"]["height"], 4);
        assert_eq!(probed["info"]["video_codec"], "ktx2");
        assert_eq!(probed["info"]["image_vk_format"], vk_format);
        assert_eq!(probed["info"]["image_type_size"], 1);
        assert_eq!(probed["info"]["image_mip_levels"], 1);
        let expected_bits = if matches!(vk_format, 147 | 148) {
            4u64
        } else {
            8u64
        };
        assert_eq!(
            probed["info"]["video_bits_per_pixel"].as_u64(),
            Some(expected_bits)
        );
        assert_eq!(probed["info"]["video_pixel_format"], label);
        assert_eq!(probed["info"]["image_compression"], compression);

        let png_path = root.join(format!("{file_name}.png"));
        let converted = ok(
            &session,
            &["codec", "convert", &path_str(&path), &path_str(&png_path)],
        );
        assert_eq!(converted["input_format"], "ktx2");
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
        assert_eq!(extracted["format"], "ktx2");
        assert_eq!(extracted["frames"], 1);
        let frame = ninocut_codec::decode_png(
            &std::fs::read(frames_out.join("frame-000000.png")).unwrap(),
        )
        .unwrap();
        assert_eq!(frame.rgba(), expected.as_slice(), "{file_name} frame");
    }

    // SRGB variants return the same stored bytes as their UNORM counterparts.
    let unorm_png = root.join("etc2_rgb.ktx2.png");
    let srgb_png = root.join("etc2_rgb_srgb.ktx2.png");
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&unorm_png).unwrap()).unwrap(),
        ninocut_codec::decode_png(&std::fs::read(&srgb_png).unwrap()).unwrap()
    );

    // ETC2 punchthrough alpha vkFormat 149 returns a typed unsupported error.
    let mut punchthrough = build_compressed_ktx2(147, 4, 4, &rgb_block);
    punchthrough[12..16].copy_from_slice(&149u32.to_le_bytes());
    let unsupported_path = root.join("etc2_punchthrough.ktx2");
    std::fs::write(&unsupported_path, punchthrough).unwrap();
    let unsupported_out = root.join("etc2_punchthrough.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unsupported_path),
            &path_str(&unsupported_out),
        ],
        "not_implemented",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("punchthrough"),
        "{failure}"
    );
    assert!(!unsupported_out.exists());
}
