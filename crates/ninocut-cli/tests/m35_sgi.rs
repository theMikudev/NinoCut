//! M35 CLI integration coverage: SGI RGB (.sgi/.rgb/.bw/.rgba) codec
//! convert/probe/frames, capabilities, typed errors, grayscale/RGBA/RLE
//! decode, and engine still-image assets/render/validation.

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

fn sgi_header(
    storage: u8,
    bpc: u8,
    dimension: u16,
    width: u16,
    height: u16,
    zsize: u16,
) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(512);
    bytes.extend_from_slice(&474u16.to_be_bytes());
    bytes.push(storage);
    bytes.push(bpc);
    bytes.extend_from_slice(&dimension.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&zsize.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&255u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.extend_from_slice(&[0u8; 80]);
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&[0u8; 404]);
    assert_eq!(bytes.len(), 512);
    bytes
}

fn raw_sgi(dimension: u16, width: u16, height: u16, zsize: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = sgi_header(0, 1, dimension, width, height, zsize);
    bytes.extend_from_slice(data);
    bytes
}

fn rle_grayscale_sgi() -> Vec<u8> {
    // 2x1 grayscale RLE: one row starting at 512 + 8 = 520, length 3,
    // run packet [0x02, 0x55, 0x00] -> two gray pixels 0x55.
    let mut bytes = sgi_header(1, 1, 2, 2, 1, 1);
    bytes.extend_from_slice(&520u32.to_be_bytes());
    bytes.extend_from_slice(&3u32.to_be_bytes());
    bytes.extend_from_slice(&[0x02, 0x55, 0x00]);
    bytes
}

#[test]
fn codec_sgi_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-sgi");
    let root = session.root.clone();
    let _project = create_project(&session);

    // Odd width (7) exercises exact no-padding planar rows, and varying alpha
    // sources verify that SGI encode drops alpha to opaque 255.
    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let sgi = root.join("frame.sgi");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&sgi)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "sgi");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 512);
    let sgi_bytes = std::fs::read(&sgi).unwrap();
    assert_eq!(&sgi_bytes[0..2], &[0x01, 0xDA]);
    assert_eq!(sgi_bytes[2], 0);
    assert_eq!(sgi_bytes[3], 1);
    assert_eq!(u16::from_be_bytes(sgi_bytes[4..6].try_into().unwrap()), 3);
    assert_eq!(u16::from_be_bytes(sgi_bytes[6..8].try_into().unwrap()), 7);
    assert_eq!(u16::from_be_bytes(sgi_bytes[8..10].try_into().unwrap()), 5);
    assert_eq!(u16::from_be_bytes(sgi_bytes[10..12].try_into().unwrap()), 3);
    assert_eq!(sgi_bytes.len(), 512 + (width * height * 3) as usize);
    assert_eq!(ninocut_codec::decode_sgi_rgb(&sgi_bytes).unwrap(), frame);

    // Deterministic encode from CLI and .rgb extension target.
    let second = root.join("frame-again.rgb");
    let rgb_converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&second)],
    );
    assert_eq!(rgb_converted["output_format"], "sgi");
    assert_eq!(sgi_bytes, std::fs::read(&second).unwrap());

    // Non-opaque PNG source alpha is dropped to opaque 255.
    let alpha_frame =
        ninocut_codec::Frame::new(2, 1, vec![10, 20, 30, 40, 200, 210, 220, 128]).unwrap();
    let alpha_png = root.join("alpha.png");
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_sgi = root.join("alpha.sgi");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_sgi),
        ],
    );
    let alpha_decoded = ninocut_codec::decode_sgi_rgb(&std::fs::read(&alpha_sgi).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&sgi)]);
    assert_eq!(probed["format"], "sgi");
    assert_eq!(probed["info"]["container"], "sgi");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "sgi");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 3);
    assert_eq!(probed["info"]["image_color_type"], "rgb");
    assert_eq!(probed["info"]["image_compression"], "raw");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 24);

    // -> PNG roundtrip preserves opaque RGB exactly.
    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&sgi),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "sgi");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Handcrafted RLE grayscale .sgi: probe compression rle and decode to PNG.
    let rle_path = root.join("rle.sgi");
    std::fs::write(&rle_path, rle_grayscale_sgi()).unwrap();
    let rle_probe = ok(&session, &["codec", "probe", &path_str(&rle_path)]);
    assert_eq!(rle_probe["format"], "sgi");
    assert_eq!(rle_probe["info"]["width"], 2);
    assert_eq!(rle_probe["info"]["height"], 1);
    assert_eq!(rle_probe["info"]["image_channels"], 1);
    assert_eq!(rle_probe["info"]["image_color_type"], "grayscale");
    assert_eq!(rle_probe["info"]["image_compression"], "rle");
    assert_eq!(rle_probe["info"]["video_bits_per_pixel"], 8);
    let rle_png = root.join("rle.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rle_path),
            &path_str(&rle_png),
        ],
    );
    let rle_frame = ninocut_codec::decode_png(&std::fs::read(&rle_png).unwrap()).unwrap();
    assert_eq!(rle_frame.rgba(), &[0x55, 0x55, 0x55, 255, 0x55, 0x55, 0x55, 255]);

    // Decode .bw grayscale and .rgba straight RGBA extension inputs.
    let bw_path = root.join("gray.bw");
    // Stored bottom row [10, 20], top row [30, 40].
    std::fs::write(&bw_path, raw_sgi(2, 2, 2, 1, &[10, 20, 30, 40])).unwrap();
    let bw_probe = ok(&session, &["codec", "probe", &path_str(&bw_path)]);
    assert_eq!(bw_probe["format"], "sgi");
    assert_eq!(bw_probe["info"]["image_channels"], 1);
    assert_eq!(bw_probe["info"]["image_color_type"], "grayscale");
    let bw_png = root.join("gray.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&bw_path),
            &path_str(&bw_png),
        ],
    );
    let bw_frame = ninocut_codec::decode_png(&std::fs::read(&bw_png).unwrap()).unwrap();
    assert_eq!(
        bw_frame.rgba(),
        &[30, 30, 30, 255, 40, 40, 40, 255, 10, 10, 10, 255, 20, 20, 20, 255]
    );

    let rgba_path = root.join("alpha.rgba");
    let rgba_bytes = raw_sgi(3, 2, 1, 4, &[1, 2, 3, 4, 5, 6, 7, 8]);
    std::fs::write(&rgba_path, &rgba_bytes).unwrap();
    let rgba_probe = ok(&session, &["codec", "probe", &path_str(&rgba_path)]);
    assert_eq!(rgba_probe["format"], "sgi");
    assert_eq!(rgba_probe["info"]["image_channels"], 4);
    assert_eq!(rgba_probe["info"]["image_color_type"], "rgba");
    assert_eq!(rgba_probe["info"]["video_bits_per_pixel"], 32);
    let rgba_png = root.join("alpha-rgba.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&rgba_path),
            &path_str(&rgba_png),
        ],
    );
    let rgba_frame = ninocut_codec::decode_png(&std::fs::read(&rgba_png).unwrap()).unwrap();
    assert_eq!(
        rgba_frame.rgba(),
        &[1, 3, 5, 7, 2, 4, 6, 8]
    );

    // codec frames SGI one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&sgi),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "sgi");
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
            &path_str(&sgi),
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

    // Kind mismatches, decode-only .bw target, malformed/truncated SGI, and
    // unsupported bpc=2 map to typed CLI errors without writing partial outputs.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.sgi")),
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
            &path_str(&sgi),
            &path_str(&root.join("image.wav")),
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
            &path_str(&png),
            &path_str(&root.join("unsupported.bw")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("bw"));
    let truncated = root.join("truncated.sgi");
    std::fs::write(&truncated, &sgi_bytes[..sgi_bytes.len() - 1]).unwrap();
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
            || message.contains("length")
            || message.contains("truncated")
            || message.contains("trailing"),
        "{failure}"
    );
    assert!(!bad_out.exists());
    let unsupported = root.join("bpc2.sgi");
    let mut unsupported_header = sgi_header(0, 2, 3, 1, 1, 3);
    unsupported_header.extend_from_slice(&[0u8; 6]);
    std::fs::write(&unsupported, &unsupported_header).unwrap();
    let unsupported_out = root.join("bpc2.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&unsupported),
            &path_str(&unsupported_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("bpc") || message.contains("16-bit") || message.contains("unsupported"),
        "{failure}"
    );
    assert!(!unsupported_out.exists());
    let malformed_rle = root.join("bad-rle.sgi");
    let mut malformed_rle_bytes = rle_grayscale_sgi();
    // Change the row packet to an early terminator: declared width 2 but zero
    // pixels decoded.
    let data_start = 512 + 8;
    malformed_rle_bytes[data_start..data_start + 3].copy_from_slice(&[0x00, 0x00, 0x00]);
    std::fs::write(&malformed_rle, &malformed_rle_bytes).unwrap();
    let malformed_out = root.join("bad-rle.png");
    err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&malformed_rle),
            &path_str(&malformed_out),
        ],
        "invalid_argument",
    );
    assert!(!malformed_out.exists());

    // Engine asset import/render/validate for .sgi, .rgb, .bw, .rgba.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.sgi");
    std::fs::write(&asset_path, ninocut_codec::encode_sgi_rgb(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_sgi",
            "--filename",
            "pic.sgi",
        ],
    );
    assert_eq!(imported["kind"], "image_sgi");
    assert_eq!(imported["path"], "assets/pic.sgi");
    let asset_rgb_path = root.join("asset.rgb");
    std::fs::write(
        &asset_rgb_path,
        ninocut_codec::encode_sgi_rgb(&uniform_frame(32, 32, [30, 180, 70, 255])).unwrap(),
    )
    .unwrap();
    let imported_rgb = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_rgb_path),
            "--id",
            "pic_sgi_rgb",
            "--filename",
            "pic.rgb",
        ],
    );
    assert_eq!(imported_rgb["kind"], "image_sgi");
    assert_eq!(imported_rgb["path"], "assets/pic.rgb");
    let asset_bw_path = root.join("asset.bw");
    let bw_data = vec![90u8; 32 * 32];
    std::fs::write(&asset_bw_path, raw_sgi(2, 32, 32, 1, &bw_data)).unwrap();
    let imported_bw = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_bw_path),
            "--id",
            "pic_sgi_bw",
            "--filename",
            "pic.bw",
        ],
    );
    assert_eq!(imported_bw["kind"], "image_sgi");
    assert_eq!(imported_bw["path"], "assets/pic.bw");
    let asset_rgba_path = root.join("asset.rgba");
    let rgba_data = vec![80u8; 32 * 32]
        .into_iter()
        .chain(vec![120u8; 32 * 32])
        .chain(vec![160u8; 32 * 32])
        .chain(vec![200u8; 32 * 32])
        .collect::<Vec<_>>();
    std::fs::write(&asset_rgba_path, raw_sgi(3, 32, 32, 4, &rgba_data)).unwrap();
    let imported_rgba = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_rgba_path),
            "--id",
            "pic_sgi_rgba",
            "--filename",
            "pic.rgba",
        ],
    );
    assert_eq!(imported_rgba["kind"], "image_sgi");
    assert_eq!(imported_rgba["path"], "assets/pic.rgba");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_sgi",
            "--asset",
            "pic_sgi",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-sgi.png");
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
        "SGI RGB image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "SGI RGB asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "SGI RGB assets must validate cleanly: {diagnostics:?}"
    );

    let cap = capability(&session, "sgi");
    assert_eq!(cap["container_format"], "sgi");
    assert_eq!(cap["kind"], "image");
    assert_eq!(cap["extensions"], json!(["sgi", "rgb", "bw", "rgba"]));
    assert_eq!(cap["encode"], true);
    assert_eq!(cap["decode"], true);
    assert_eq!(cap["limits"]["max_side"], 16_384);
    assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
    assert!(cap["notes"].is_string());
}
