//! M35 CLI integration coverage: DPX (.dpx) codec convert/probe/frames,
//! capabilities, typed errors, handcrafted descriptors/packings, and engine
//! still-image assets/render/validation.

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
    let created = ok(session, &["project", "create", "M35 DPX"]);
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

fn put_u16(bytes: &mut [u8], offset: usize, value: u16, big: bool) {
    let raw = if big { value.to_be_bytes() } else { value.to_le_bytes() };
    bytes[offset..offset + 2].copy_from_slice(&raw);
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32, big: bool) {
    let raw = if big { value.to_be_bytes() } else { value.to_le_bytes() };
    bytes[offset..offset + 4].copy_from_slice(&raw);
}

fn handcrafted_dpx(
    big: bool,
    width: u32,
    height: u32,
    descriptor: u8,
    bit_size: u8,
    packing: u16,
    encoding: u16,
    number_elements: u16,
    data: &[u8],
) -> Vec<u8> {
    let mut bytes = vec![0u8; 2048];
    bytes[0..4].copy_from_slice(if big { b"SDPX" } else { b"XPDS" });
    bytes[8..16].copy_from_slice(b"V2.0\0\0\0\0");
    put_u32(&mut bytes, 4, 2048, big);
    put_u32(&mut bytes, 16, (2048 + data.len()) as u32, big);
    put_u32(&mut bytes, 20, 1, big);
    put_u32(&mut bytes, 24, 1664, big);
    put_u32(&mut bytes, 28, 384, big);
    put_u32(&mut bytes, 32, 0, big);
    put_u32(&mut bytes, 660, 0xFFFF_FFFF, big);
    put_u16(&mut bytes, 768, 0, big);
    put_u16(&mut bytes, 770, number_elements, big);
    put_u32(&mut bytes, 772, width, big);
    put_u32(&mut bytes, 776, height, big);
    let d = 780;
    put_u32(&mut bytes, d, 0, big);
    put_u32(&mut bytes, d + 4, 0, big);
    put_u32(&mut bytes, d + 8, 0, big);
    put_u32(&mut bytes, d + 12, 1023, big);
    put_u32(&mut bytes, d + 16, 1.0f32.to_bits(), big);
    bytes[d + 20] = descriptor;
    bytes[d + 23] = bit_size;
    put_u16(&mut bytes, d + 24, packing, big);
    put_u16(&mut bytes, d + 26, encoding, big);
    put_u32(&mut bytes, d + 28, 2048, big);
    bytes.extend_from_slice(data);
    bytes
}

#[test]
fn codec_dpx_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-dpx");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let dpx = root.join("frame.dpx");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&dpx)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "dpx");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let dpx_bytes = std::fs::read(&dpx).unwrap();
    assert_eq!(dpx_bytes.len(), 2048 + (width * height * 4) as usize);
    assert_eq!(converted["bytes"].as_u64().unwrap() as usize, dpx_bytes.len());
    let field16 = |offset: usize| -> u16 {
        u16::from_be_bytes(dpx_bytes[offset..offset + 2].try_into().unwrap())
    };
    let field32 = |offset: usize| -> u32 {
        u32::from_be_bytes(dpx_bytes[offset..offset + 4].try_into().unwrap())
    };
    assert_eq!(&dpx_bytes[0..4], b"SDPX");
    assert_eq!(field32(4), 2048);
    assert_eq!(&dpx_bytes[8..16], b"V2.0\0\0\0\0");
    assert_eq!(field32(16) as usize, dpx_bytes.len());
    assert_eq!(field32(20), 1);
    assert_eq!(field32(24), 1664);
    assert_eq!(field32(28), 384);
    assert_eq!(field32(32), 0);
    assert_eq!(field32(660), 0xFFFF_FFFF);
    assert_eq!(field16(768), 0);
    assert_eq!(field16(770), 1);
    assert_eq!(field32(772), width);
    assert_eq!(field32(776), height);
    let d = 780;
    assert_eq!(field32(d + 12), 1023);
    assert_eq!(dpx_bytes[d + 20], 50);
    assert_eq!(dpx_bytes[d + 23], 10);
    assert_eq!(field16(d + 24), 1);
    assert_eq!(field16(d + 26), 0);
    assert_eq!(field32(d + 28), 2048);
    assert_eq!(field32(d + 32), 0);
    assert_eq!(field32(d + 36), 0);
    assert!(dpx_bytes[1408..2048].iter().all(|byte| *byte == 0));
    assert_eq!(ninocut_codec::decode_dpx(&dpx_bytes).unwrap(), frame);

    // Deterministic encode.
    let second = root.join("frame-again.dpx");
    let converted_second = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&second)],
    );
    assert_eq!(converted_second["output_format"], "dpx");
    assert_eq!(dpx_bytes, std::fs::read(&second).unwrap());

    // Non-opaque PNG source alpha is dropped to opaque 255.
    let alpha_frame =
        ninocut_codec::Frame::new(2, 1, vec![10, 20, 30, 40, 200, 210, 220, 128]).unwrap();
    let alpha_png = root.join("alpha.png");
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_dpx = root.join("alpha.dpx");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_dpx),
        ],
    );
    let alpha_decoded = ninocut_codec::decode_dpx(&std::fs::read(&alpha_dpx).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&dpx)]);
    assert_eq!(probed["format"], "dpx");
    assert_eq!(probed["info"]["container"], "dpx");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "dpx");
    assert_eq!(probed["info"]["image_bits_per_channel"], 10);
    assert_eq!(probed["info"]["image_channels"], 3);
    assert_eq!(probed["info"]["image_color_type"], "rgb");
    assert_eq!(probed["info"]["image_compression"], "raw");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 30);

    // -> PNG roundtrip preserves opaque RGB exactly.
    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&dpx),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "dpx");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Handcrafted little-endian 8-bit RGBA DPX preserves straight alpha.
    let rgba_dpx = root.join("rgba.dpx");
    std::fs::write(
        &rgba_dpx,
        handcrafted_dpx(
            false,
            2,
            1,
            51,
            8,
            0,
            0,
            1,
            &[10, 20, 30, 0, 40, 50, 60, 128],
        ),
    )
    .unwrap();
    let rgba_probe = ok(&session, &["codec", "probe", &path_str(&rgba_dpx)]);
    assert_eq!(rgba_probe["format"], "dpx");
    assert_eq!(rgba_probe["info"]["image_bits_per_channel"], 8);
    assert_eq!(rgba_probe["info"]["image_channels"], 4);
    assert_eq!(rgba_probe["info"]["image_color_type"], "rgba");
    assert_eq!(rgba_probe["info"]["video_bits_per_pixel"], 32);
    let rgba_png = root.join("rgba.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rgba_dpx),
            &path_str(&rgba_png),
        ],
    );
    let rgba_frame = ninocut_codec::decode_png(&std::fs::read(&rgba_png).unwrap()).unwrap();
    assert_eq!(
        rgba_frame.rgba(),
        &[10, 20, 30, 0, 40, 50, 60, 128]
    );

    // Handcrafted big-endian 10-bit Luma filled Method B.
    let luma_dpx = root.join("luma10.dpx");
    let word: u32 = (512 << 20) | (1023 << 10);
    std::fs::write(
        &luma_dpx,
        handcrafted_dpx(true, 2, 1, 6, 10, 2, 0, 1, &word.to_be_bytes()),
    )
    .unwrap();
    let luma_probe = ok(&session, &["codec", "probe", &path_str(&luma_dpx)]);
    assert_eq!(luma_probe["format"], "dpx");
    assert_eq!(luma_probe["info"]["image_bits_per_channel"], 10);
    assert_eq!(luma_probe["info"]["image_channels"], 1);
    assert_eq!(luma_probe["info"]["image_color_type"], "grayscale");
    assert_eq!(luma_probe["info"]["video_bits_per_pixel"], 10);
    let luma_png = root.join("luma10.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&luma_dpx),
            &path_str(&luma_png),
        ],
    );
    let luma_frame = ninocut_codec::decode_png(&std::fs::read(&luma_png).unwrap()).unwrap();
    assert_eq!(
        luma_frame.rgba(),
        &[128, 128, 128, 255, 255, 255, 255, 255]
    );

    // Handcrafted big-endian 16-bit RGB with round-to-nearest scaling.
    let rgb16_dpx = root.join("rgb16.dpx");
    let mut rgb16_data = Vec::new();
    for sample in [0x8000u16, 0xFFFF, 0x0000] {
        rgb16_data.extend_from_slice(&sample.to_be_bytes());
    }
    std::fs::write(
        &rgb16_dpx,
        handcrafted_dpx(true, 1, 1, 50, 16, 0, 0, 1, &rgb16_data),
    )
    .unwrap();
    let rgb16_probe = ok(&session, &["codec", "probe", &path_str(&rgb16_dpx)]);
    assert_eq!(rgb16_probe["info"]["image_bits_per_channel"], 16);
    assert_eq!(rgb16_probe["info"]["image_channels"], 3);
    assert_eq!(rgb16_probe["info"]["image_color_type"], "rgb");
    assert_eq!(rgb16_probe["info"]["video_bits_per_pixel"], 48);
    let rgb16_png = root.join("rgb16.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rgb16_dpx),
            &path_str(&rgb16_png),
        ],
    );
    let rgb16_frame = ninocut_codec::decode_png(&std::fs::read(&rgb16_png).unwrap()).unwrap();
    assert_eq!(rgb16_frame.rgba(), &[128, 255, 0, 255]);

    // codec frames DPX one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&dpx),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "dpx");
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
            &path_str(&dpx),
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

    // Kind mismatches, malformed/truncated/trailing DPX, and unsupported RLE.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.dpx")),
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
            &path_str(&dpx),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.dpx");
    std::fs::write(&truncated, &dpx_bytes[..dpx_bytes.len() - 1]).unwrap();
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
    assert!(message.contains("truncated"), "{failure}");
    assert!(!bad_out.exists());
    let trailing = root.join("trailing.dpx");
    let mut trailing_bytes = dpx_bytes.clone();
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
    let rle_dpx = root.join("rle.dpx");
    std::fs::write(
        &rle_dpx,
        handcrafted_dpx(true, 1, 1, 50, 8, 0, 1, 1, &[1, 2, 3]),
    )
    .unwrap();
    let rle_out = root.join("rle.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rle_dpx),
            &path_str(&rle_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("rle") || message.contains("unsupported"), "{failure}");
    assert!(!rle_out.exists());
    let multi_dpx = root.join("multi.dpx");
    std::fs::write(
        &multi_dpx,
        handcrafted_dpx(true, 1, 1, 50, 8, 0, 0, 2, &[1, 2, 3, 4, 5, 6]),
    )
    .unwrap();
    let multi_out = root.join("multi.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&multi_dpx),
            &path_str(&multi_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("multi-element"));
    assert!(!multi_out.exists());

    // Engine asset import/render/validate for .dpx.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.dpx");
    std::fs::write(&asset_path, ninocut_codec::encode_dpx(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_dpx",
            "--filename",
            "pic.dpx",
        ],
    );
    assert_eq!(imported["kind"], "image_dpx");
    assert_eq!(imported["path"], "assets/pic.dpx");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_dpx",
            "--asset",
            "pic_dpx",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-dpx.png");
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
        "DPX image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "DPX asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "DPX asset must validate cleanly: {diagnostics:?}"
    );

    let cap = capability(&session, "dpx");
    assert_eq!(cap["container_format"], "dpx");
    assert_eq!(cap["kind"], "image");
    assert_eq!(cap["extensions"], json!(["dpx"]));
    assert_eq!(cap["encode"], true);
    assert_eq!(cap["decode"], true);
    assert_eq!(cap["limits"]["max_side"], 16_384);
    assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
    assert!(cap["notes"].is_string());
}
