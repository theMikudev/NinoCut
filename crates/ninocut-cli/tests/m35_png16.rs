//! M35 CLI integration coverage: 16-bit PNG probe, convert --bit-depth 8|16,
//! codec frames, capabilities metadata, and 16-bit PNG engine assets.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use ninocut_codec::Png16Frame;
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

fn sample_png16(width: u32, height: u32) -> Png16Frame {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let index = y * width + x;
            pixels.extend_from_slice(&[
                ((index * 1379 + 11) % 65536) as u16,
                ((index * 2531 + 23) % 65536) as u16,
                ((index * 3709 + 37) % 65536) as u16,
                [65_535u16, 32_768, 0, 12_345, 257, 65_534][(index as usize) % 6],
            ]);
        }
    }
    Png16Frame::new(width, height, pixels).unwrap()
}

fn high_byte_frame(frame: &Png16Frame) -> ninocut_codec::Frame {
    let rgba: Vec<u8> = frame
        .pixels()
        .iter()
        .map(|sample| (sample >> 8) as u8)
        .collect();
    ninocut_codec::Frame::new(frame.width(), frame.height(), rgba).unwrap()
}

fn upsample_frame(frame: &ninocut_codec::Frame) -> Png16Frame {
    let pixels: Vec<u16> = frame
        .rgba()
        .iter()
        .map(|value| u16::from(*value) * 257)
        .collect();
    Png16Frame::new(frame.width(), frame.height(), pixels).unwrap()
}

fn render_png_asset(session: &TestSession, root: &Path, bytes: Vec<u8>) {
    let source = root.join("asset16.png");
    std::fs::write(&source, bytes).unwrap();
    let imported = ok(
        session,
        &[
            "asset",
            "import",
            &path_str(&source),
            "--id",
            "pic16",
            "--filename",
            "pic16.png",
        ],
    );
    assert_eq!(imported["kind"], "image");
    ok(
        session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_png16",
            "--asset",
            "pic16",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-png16.png");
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
                .is_some_and(|code| {
                    code.contains("missing") || code.contains("invalid") || code.contains("decode")
                })
        }),
        "16-bit PNG image asset render must load cleanly: {warnings:?}"
    );
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (8, 8));
    let center = (((4 * image.width()) + 4) * 4) as usize;
    let pixel = &image.rgba()[center..center + 4];
    assert!(pixel[0].abs_diff(200) <= 1, "{pixel:?}");
    assert!(pixel[1].abs_diff(100) <= 1, "{pixel:?}");
    assert!(pixel[2].abs_diff(50) <= 1, "{pixel:?}");
    assert_eq!(pixel[3], 255);
}

#[test]
fn codec_png16_probe_convert_frames_assets_and_capabilities() {
    let session = TestSession::new("m35-png16");
    let root = session.root.clone();
    ok(&session, &["project", "create", "M35 PNG16"]);
    ok(
        &session,
        &["project", "update", "--width", "8", "--height", "8", "--fps", "30"],
    );

    let width = 5u32;
    let height = 3u32;
    let frame16 = sample_png16(width, height);
    let expected8 = high_byte_frame(&frame16);
    let source16 = root.join("source16.png");
    let source16_bytes = ninocut_codec::encode_png16(&frame16).unwrap();
    std::fs::write(&source16, &source16_bytes).unwrap();

    // Probe reports PNG IHDR bit depth and color type for 16-bit and 8-bit PNGs.
    let probed = ok(&session, &["codec", "probe", &path_str(&source16)]);
    assert_eq!(probed["format"], "png");
    assert_eq!(probed["info"]["container"], "png");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "png");
    assert_eq!(probed["info"]["image_bits_per_channel"], 16);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert!(probed["info"]["audio_codec"].is_null());

    let source8 = root.join("source8.png");
    let source8_bytes = ninocut_codec::encode_png(&expected8).unwrap();
    std::fs::write(&source8, &source8_bytes).unwrap();
    let probed8 = ok(&session, &["codec", "probe", &path_str(&source8)]);
    assert_eq!(probed8["format"], "png");
    assert_eq!(probed8["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed8["info"]["image_color_type"], "rgba");

    // 16-bit PNG -> 16-bit PNG with --bit-depth 16 preserves every sample
    // exactly and is deterministic.
    let roundtrip16 = root.join("roundtrip16.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source16),
            &path_str(&roundtrip16),
            "--bit-depth",
            "16",
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert_eq!(converted["bits_per_channel"], 16);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let roundtrip_bytes = std::fs::read(&roundtrip16).unwrap();
    assert_eq!(roundtrip_bytes, ninocut_codec::encode_png16(&frame16).unwrap());
    assert_eq!(
        ninocut_codec::decode_png16(&roundtrip_bytes).unwrap(),
        frame16
    );
    assert_eq!(roundtrip_bytes[24], 16);
    assert_eq!(roundtrip_bytes[25], 6);

    // 16-bit PNG -> default 8-bit PNG (and explicit --bit-depth 8) uses the
    // decoder's high-byte RGBA8 normalization.
    let roundtrip8 = root.join("roundtrip8.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&source16), &path_str(&roundtrip8)],
    );
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["bits_per_channel"], 8);
    let roundtrip8_bytes = std::fs::read(&roundtrip8).unwrap();
    assert_eq!(roundtrip8_bytes, ninocut_codec::encode_png(&expected8).unwrap());
    assert_eq!(ninocut_codec::decode_png(&roundtrip8_bytes).unwrap(), expected8);
    let roundtrip8_explicit = root.join("roundtrip8-explicit.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source16),
            &path_str(&roundtrip8_explicit),
            "--bit-depth",
            "8",
        ],
    );
    assert_eq!(converted["bits_per_channel"], 8);
    assert_eq!(
        std::fs::read(&roundtrip8_explicit).unwrap(),
        roundtrip8_bytes
    );

    // 8-bit PNG -> 16-bit PNG upsamples sRGB RGBA8 by v * 257.
    let upsample16 = root.join("upsample16.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source8),
            &path_str(&upsample16),
            "--bit-depth",
            "16",
        ],
    );
    assert_eq!(converted["bits_per_channel"], 16);
    let upsample_bytes = std::fs::read(&upsample16).unwrap();
    assert_eq!(
        ninocut_codec::decode_png16(&upsample_bytes).unwrap(),
        upsample_frame(&expected8)
    );

    // 16-bit PNG input converts to other 8-bit image targets too.
    let bmp_out = root.join("from16.bmp");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&source16), &path_str(&bmp_out)],
    );
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "bmp");
    assert_eq!(
        ninocut_codec::decode_bmp(&std::fs::read(&bmp_out).unwrap()).unwrap(),
        expected8
    );

    // EXR linear HDR -> 16-bit PNG clamps to [0,1] and applies sRGB OETF.
    let linear_pixels: Vec<f32> = vec![
        0.0, 0.5, 1.0, 0.25,
        2.0, -1.0, f32::NAN, 1.5,
    ];
    let hdr_source = ninocut_codec::HdrFrame::new(2, 1, linear_pixels).unwrap();
    let exr_path = root.join("linear.exr");
    std::fs::write(&exr_path, ninocut_codec::encode_exr(&hdr_source).unwrap()).unwrap();
    let hdr_png = root.join("from-exr16.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&exr_path),
            &path_str(&hdr_png),
            "--bit-depth",
            "16",
        ],
    );
    assert_eq!(converted["input_format"], "exr");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], 2);
    assert_eq!(converted["height"], 1);
    assert_eq!(converted["bits_per_channel"], 16);
    let hdr_decoded = ninocut_codec::decode_png_hdr(&std::fs::read(&hdr_png).unwrap()).unwrap();
    let expected_linear = [0.0, 0.5, 1.0, 0.25, 1.0, 0.0, 0.0, 1.0];
    for (index, expected) in expected_linear.iter().enumerate() {
        assert!(
            (hdr_decoded.pixels()[index] - expected).abs() <= 6.0e-4,
            "channel {index}: expected {expected}, got {}",
            hdr_decoded.pixels()[index]
        );
    }

    // Radiance HDR -> 16-bit PNG is also supported.
    let radiance_source = ninocut_codec::HdrFrame::new(1, 1, vec![0.5, 0.5, 0.5, 1.0]).unwrap();
    let hdr_path = root.join("source.hdr");
    std::fs::write(
        &hdr_path,
        ninocut_codec::encode_hdr(&radiance_source).unwrap(),
    )
    .unwrap();
    let hdr_from_radiance = root.join("from-radiance16.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&hdr_path),
            &path_str(&hdr_from_radiance),
            "--bit-depth",
            "16",
        ],
    );
    assert_eq!(converted["input_format"], "hdr");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["bits_per_channel"], 16);
    let decoded = ninocut_codec::decode_png_hdr(&std::fs::read(&hdr_from_radiance).unwrap()).unwrap();
    for channel in 0..3 {
        assert!(
            (decoded.pixels()[channel] - 0.5).abs() <= 0.03,
            "{:?}",
            decoded.pixels()
        );
    }

    // Flag validation and typed failures leave no partial output.
    let bad_flag_target = root.join("bad-flag.jpg");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source16),
            &path_str(&bad_flag_target),
            "--bit-depth",
            "16",
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--bit-depth applies only to .png targets")
    );
    assert!(!bad_flag_target.exists());
    let bad_depth_target = root.join("bad-depth.png");
    let output = session_output(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source16),
            &path_str(&bad_depth_target),
            "--bit-depth",
            "12",
        ],
    );
    let value = parse(&output);
    assert!(!output.status.success(), "{value}");
    assert_eq!(value["ok"], false);
    assert!(!bad_depth_target.exists());
    let truncated = root.join("truncated16.png");
    let mut truncated_bytes = source16_bytes.clone();
    truncated_bytes.truncate(truncated_bytes.len() - 8);
    std::fs::write(&truncated, truncated_bytes).unwrap();
    let truncated_out = root.join("truncated-out.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated),
            &path_str(&truncated_out),
            "--bit-depth",
            "16",
        ],
        "invalid_argument",
    );
    assert!(
        failure["error"]["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("decode")
    );
    assert!(!truncated_out.exists());

    // codec frames converts a 16-bit PNG still to one RGBA8 8-bit PNG frame.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&source16), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "png");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_bytes = std::fs::read(frames_out.join("frame-000000.png")).unwrap();
    assert_eq!(frame_bytes[24], 8);
    assert_eq!(ninocut_codec::decode_png(&frame_bytes).unwrap(), expected8);
    assert!(matches!(
        ninocut_codec::decode_png16(&frame_bytes),
        Err(ninocut_codec::CodecError::Unsupported(_))
    ));
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&source16),
            &path_str(&root.join("frames-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
    );
    let value = parse(&output);
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "invalid_argument");
    assert!(value["error"]["message"].as_str().unwrap().contains("no audio stream"));

    // Engine image asset import, validation, and render from a 16-bit PNG
    // (Opaque 4x4 sRGB 16-bit samples normalized to RGBA8 200/100/50/255).
    let asset_frame = Png16Frame::new(
        4,
        4,
        [0xC8C8u16, 0x6464, 0x3232, 0xFFFF].repeat(16),
    )
    .unwrap();
    render_png_asset(
        &session,
        &root,
        ninocut_codec::encode_png16(&asset_frame).unwrap(),
    );
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "PNG asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "16-bit PNG assets must validate cleanly: {diagnostics:?}"
    );

    // codec capabilities advertises 16-bit PNG APIs/limits and the convert flag.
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
        .find(|entry| entry["name"] == "png")
        .expect("missing png capability");
    assert_eq!(entry["extensions"], json!(["png"]));
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert_eq!(entry["limits"]["max_side"], 16_384);
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864);
    assert_eq!(entry["limits"]["max_input_bytes"], 268_435_456);
    assert_eq!(entry["limits"]["max_output_bytes"], 268_435_456);
    assert_eq!(entry["limits"]["max_intermediate_bytes"], 67_108_864);
    assert_eq!(entry["limits"]["max_rgba16_pixels"], 33_554_432);
    assert_eq!(entry["limits"]["max_hdr_working_pixels"], 16_777_216);
    let notes = entry["notes"].as_str().unwrap();
    assert!(notes.contains("decode_png16"));
    assert!(notes.contains("encode_png_hdr"));
    assert!(notes.contains("--bit-depth 8|16"));
    assert!(notes.contains("image_bits_per_channel"));

    let convert_caps = session
        .command()
        .args(["capabilities", "--json", "codec.convert"])
        .output()
        .expect("run filtered capabilities");
    let convert_caps = parse(&convert_caps);
    assert_eq!(convert_caps["ok"], true);
    let entries = convert_caps["data"].as_array().unwrap();
    let convert = entries
        .iter()
        .find(|entry| entry["command"] == "codec.convert")
        .expect("missing codec.convert capability");
    let flags = convert["flags"].as_array().unwrap();
    let bit_depth_flag = flags
        .iter()
        .find(|flag| flag["long"] == "bit-depth" || flag["name"] == "bit-depth")
        .expect("missing --bit-depth capability flag");
    assert_eq!(bit_depth_flag["takes_value"], true);
    assert_eq!(bit_depth_flag["possible_values"], json!(["8", "16"]));
}
