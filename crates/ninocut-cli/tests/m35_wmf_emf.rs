//! M35 CLI integration coverage: EMF (.emf) and WMF (.wmf) raster codec
//! convert/probe/frames, capabilities, typed errors, deterministic encoders,
//! probe fallback, and engine still-image assets/render/validation.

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
    let created = ok(session, &["project", "create", "M35 WMF EMF"]);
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

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn get_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn get_i16(bytes: &[u8], offset: usize) -> i16 {
    i16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn get_i32(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn emf_record_with_fields(record_type: u32, size: usize) -> Vec<u8> {
    let mut record = vec![0u8; size];
    put_u32(&mut record, 0, record_type);
    put_u32(&mut record, 4, size as u32);
    record
}

fn emf_with_records(width: i32, height: i32, records: &[Vec<u8>]) -> Vec<u8> {
    let body_len: usize = records.iter().map(Vec::len).sum();
    let total = 108 + body_len + 20;
    let mut bytes = vec![0u8; total];
    put_u32(&mut bytes, 0, 1);
    put_u32(&mut bytes, 4, 108);
    put_i32(&mut bytes, 8, 0);
    put_i32(&mut bytes, 12, 0);
    put_i32(&mut bytes, 16, width);
    put_i32(&mut bytes, 20, height);
    put_i32(&mut bytes, 24, 0);
    put_i32(&mut bytes, 28, 0);
    put_i32(&mut bytes, 32, width);
    put_i32(&mut bytes, 36, height);
    put_u32(&mut bytes, 40, 0x464D_4520);
    put_u32(&mut bytes, 44, 0x0001_0000);
    put_u32(&mut bytes, 48, total as u32);
    put_u32(&mut bytes, 52, (records.len() + 2) as u32);
    put_i32(&mut bytes, 72, width);
    put_i32(&mut bytes, 76, height);
    put_i32(&mut bytes, 80, 0);
    put_i32(&mut bytes, 84, 0);
    put_i32(&mut bytes, 100, 0);
    put_i32(&mut bytes, 104, 0);
    let mut offset = 108;
    for record in records {
        bytes[offset..offset + record.len()].copy_from_slice(record);
        offset += record.len();
    }
    put_u32(&mut bytes, offset, 14);
    put_u32(&mut bytes, offset + 4, 20);
    put_u32(&mut bytes, offset + 8, 0);
    put_u32(&mut bytes, offset + 12, 16);
    put_u32(&mut bytes, offset + 16, 20);
    bytes
}

fn wmf_function_record(function: u16, words: u32) -> Vec<u8> {
    let mut record = vec![0u8; (words as usize) * 2];
    put_u32(&mut record, 0, words);
    put_u16(&mut record, 4, function);
    record
}

fn wmf_standard_only(records: &[Vec<u8>]) -> Vec<u8> {
    let mut region = Vec::new();
    for record in records {
        region.extend_from_slice(record);
    }
    region.extend_from_slice(&[3, 0, 0, 0, 0, 0]);
    let total_words = 9 + (region.len() / 2) as u32;
    let max_record = records
        .iter()
        .map(|record| (record.len() / 2) as u32)
        .max()
        .unwrap_or(3)
        .max(3);
    let mut bytes = vec![0u8; 18];
    put_u16(&mut bytes, 0, 1);
    put_u16(&mut bytes, 2, 9);
    put_u16(&mut bytes, 4, 0x0300);
    put_u16(&mut bytes, 6, (total_words & 0xFFFF) as u16);
    put_u16(&mut bytes, 8, (total_words >> 16) as u16);
    put_u16(&mut bytes, 10, 0);
    put_u32(&mut bytes, 12, max_record);
    put_u16(&mut bytes, 16, 0);
    bytes.extend_from_slice(&region);
    bytes
}

fn assert_engine_asset(
    label: &str,
    ext: &str,
    kind: &str,
    asset_id: &str,
    color: [u8; 3],
) {
    let session = TestSession::new(label);
    let root = session.root.clone();
    create_project(&session);
    let frame = uniform_frame(32, 32, [color[0], color[1], color[2], 255]);
    let encoded = match ext {
        "emf" => ninocut_codec::encode_emf(&frame).unwrap(),
        "wmf" => ninocut_codec::encode_wmf(&frame).unwrap(),
        other => panic!("unexpected extension {other}"),
    };
    let asset_path = root.join(format!("asset.{ext}"));
    std::fs::write(&asset_path, encoded).unwrap();
    let filename = format!("pic.{ext}");
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            asset_id,
            "--filename",
            &filename,
        ],
    );
    assert_eq!(imported["kind"], kind);
    assert_eq!(imported["path"], json!(format!("assets/{filename}")));
    let node_id = format!("photo_{ext}");
    ok(
        &session,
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
    let rendered_png = root.join(format!("asset-render-{ext}.png"));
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
            warning["code"].as_str().is_some_and(|code| {
                code.contains("missing") || code.contains("invalid") || code.contains("decode")
            })
        }),
        "{ext} image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, color, 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "{ext} asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "{ext} asset must validate cleanly: {diagnostics:?}"
    );
}

#[test]
fn codec_emf_and_wmf_convert_probe_frames_errors_and_capabilities() {
    let session = TestSession::new("m35-wmf-emf-codec");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();
    let bits = (width * height * 4) as usize;

    // PNG -> EMF deterministic encode, header/record layout, exact pixels.
    let emf = root.join("frame.emf");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&emf),
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "emf");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let emf_bytes = std::fs::read(&emf).unwrap();
    let emf_stretch = 120 + bits;
    assert_eq!(emf_bytes.len(), 108 + emf_stretch + 20);
    assert_eq!(converted["bytes"].as_u64().unwrap() as usize, emf_bytes.len());
    assert_eq!(get_u32(&emf_bytes, 0), 1);
    assert_eq!(get_u32(&emf_bytes, 4), 108);
    assert_eq!(get_i32(&emf_bytes, 8), 0);
    assert_eq!(get_i32(&emf_bytes, 12), 0);
    assert_eq!(get_i32(&emf_bytes, 16), width as i32);
    assert_eq!(get_i32(&emf_bytes, 20), height as i32);
    assert_eq!(get_i32(&emf_bytes, 24), 0);
    assert_eq!(get_i32(&emf_bytes, 28), 0);
    assert_eq!(get_i32(&emf_bytes, 32), width as i32);
    assert_eq!(get_i32(&emf_bytes, 36), height as i32);
    assert_eq!(get_u32(&emf_bytes, 40), 0x464D_4520);
    assert_eq!(get_u32(&emf_bytes, 44), 0x0001_0000);
    assert_eq!(get_u32(&emf_bytes, 48) as usize, emf_bytes.len());
    assert_eq!(get_u32(&emf_bytes, 52), 3);
    assert_eq!(get_i32(&emf_bytes, 72), width as i32);
    assert_eq!(get_i32(&emf_bytes, 76), height as i32);
    let emf_record = 108usize;
    assert_eq!(get_u32(&emf_bytes, emf_record), 81);
    assert_eq!(get_u32(&emf_bytes, emf_record + 4) as usize, emf_stretch);
    assert_eq!(get_i32(&emf_bytes, emf_record + 16), width as i32);
    assert_eq!(get_i32(&emf_bytes, emf_record + 20), height as i32);
    assert_eq!(get_u32(&emf_bytes, emf_record + 48), 80);
    assert_eq!(get_u32(&emf_bytes, emf_record + 52), 40);
    assert_eq!(get_u32(&emf_bytes, emf_record + 56), 120);
    assert_eq!(get_u32(&emf_bytes, emf_record + 60) as usize, bits);
    assert_eq!(get_u32(&emf_bytes, emf_record + 64), 0);
    assert_eq!(get_u32(&emf_bytes, emf_record + 68), 0x00CC_0020);
    assert_eq!(get_i32(&emf_bytes, emf_record + 72), width as i32);
    assert_eq!(get_i32(&emf_bytes, emf_record + 76), height as i32);
    let emf_bmi = emf_record + 80;
    assert_eq!(get_u32(&emf_bytes, emf_bmi), 40);
    assert_eq!(get_i32(&emf_bytes, emf_bmi + 4), width as i32);
    assert_eq!(get_i32(&emf_bytes, emf_bmi + 8), height as i32);
    assert_eq!(get_u16(&emf_bytes, emf_bmi + 12), 1);
    assert_eq!(get_u16(&emf_bytes, emf_bmi + 14), 32);
    assert_eq!(get_u32(&emf_bytes, emf_bmi + 16), 0);
    assert_eq!(get_u32(&emf_bytes, emf_bmi + 20) as usize, bits);
    let emf_bits_start = emf_record + 120;
    for y in 0..height {
        for x in 0..width {
            let source_offset = ((y * width + x) * 4) as usize;
            let pixel = &frame.rgba()[source_offset..source_offset + 4];
            let offset = emf_bits_start + (((height - 1 - y) * width + x) * 4) as usize;
            assert_eq!(
                &emf_bytes[offset..offset + 4],
                &[pixel[2], pixel[1], pixel[0], 255],
                "EMF BGRA bits ({x}, {y})"
            );
        }
    }
    let emf_eof = emf_record + emf_stretch;
    assert_eq!(get_u32(&emf_bytes, emf_eof), 14);
    assert_eq!(get_u32(&emf_bytes, emf_eof + 4), 20);
    assert_eq!(get_u32(&emf_bytes, emf_eof + 8), 0);
    assert_eq!(get_u32(&emf_bytes, emf_eof + 12), 16);
    assert_eq!(get_u32(&emf_bytes, emf_eof + 16), 20);
    assert_eq!(ninocut_codec::decode_emf(&emf_bytes).unwrap(), frame);

    let second_emf = root.join("frame-again.emf");
    let converted_second = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&second_emf),
        ],
    );
    assert_eq!(converted_second["output_format"], "emf");
    assert_eq!(emf_bytes, std::fs::read(&second_emf).unwrap());

    // PNG -> WMF deterministic encode, header/record layout, exact pixels.
    let wmf = root.join("frame.wmf");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&wmf),
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "wmf");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let wmf_bytes = std::fs::read(&wmf).unwrap();
    let wmf_stretch = 68 + bits;
    assert_eq!(wmf_bytes.len(), 22 + 18 + wmf_stretch + 6);
    assert_eq!(converted["bytes"].as_u64().unwrap() as usize, wmf_bytes.len());
    assert_eq!(get_u32(&wmf_bytes, 0), 0x9AC6_CDD7);
    assert_eq!(get_u16(&wmf_bytes, 4), 0);
    assert_eq!(get_i16(&wmf_bytes, 6), 0);
    assert_eq!(get_i16(&wmf_bytes, 8), 0);
    assert_eq!(get_i16(&wmf_bytes, 10), width as i16);
    assert_eq!(get_i16(&wmf_bytes, 12), height as i16);
    assert_eq!(get_u16(&wmf_bytes, 14), 1440);
    assert_eq!(get_u32(&wmf_bytes, 16), 0);
    let mut checksum = 0u16;
    for index in 0..10 {
        checksum ^= get_u16(&wmf_bytes, index * 2);
    }
    assert_eq!(get_u16(&wmf_bytes, 20), checksum);
    let wmf_header = 22usize;
    let wmf_stretch_words = (wmf_stretch / 2) as u32;
    let wmf_total_words = ((18 + wmf_stretch + 6) / 2) as u32;
    assert_eq!(get_u16(&wmf_bytes, wmf_header), 1);
    assert_eq!(get_u16(&wmf_bytes, wmf_header + 2), 9);
    assert_eq!(get_u16(&wmf_bytes, wmf_header + 4), 0x0300);
    assert_eq!(
        u32::from(get_u16(&wmf_bytes, wmf_header + 6))
            | (u32::from(get_u16(&wmf_bytes, wmf_header + 8)) << 16),
        wmf_total_words
    );
    assert_eq!(get_u16(&wmf_bytes, wmf_header + 10), 0);
    assert_eq!(get_u32(&wmf_bytes, wmf_header + 12), wmf_stretch_words);
    assert_eq!(get_u16(&wmf_bytes, wmf_header + 16), 0);
    let wmf_record = wmf_header + 18;
    assert_eq!(get_u32(&wmf_bytes, wmf_record), wmf_stretch_words);
    assert_eq!(get_u16(&wmf_bytes, wmf_record + 4), 0x0F43);
    assert_eq!(get_u32(&wmf_bytes, wmf_record + 6), 0x00CC_0020);
    assert_eq!(get_u16(&wmf_bytes, wmf_record + 10), 0);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 12), height as i16);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 14), width as i16);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 16), 0);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 18), 0);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 20), height as i16);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 22), width as i16);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 24), 0);
    assert_eq!(get_i16(&wmf_bytes, wmf_record + 26), 0);
    let wmf_bmi = wmf_record + 28;
    assert_eq!(get_u32(&wmf_bytes, wmf_bmi), 40);
    assert_eq!(get_i32(&wmf_bytes, wmf_bmi + 4), width as i32);
    assert_eq!(get_i32(&wmf_bytes, wmf_bmi + 8), height as i32);
    assert_eq!(get_u16(&wmf_bytes, wmf_bmi + 12), 1);
    assert_eq!(get_u16(&wmf_bytes, wmf_bmi + 14), 32);
    assert_eq!(get_u32(&wmf_bytes, wmf_bmi + 16), 0);
    assert_eq!(get_u32(&wmf_bytes, wmf_bmi + 20) as usize, bits);
    let wmf_bits_start = wmf_record + 68;
    for y in 0..height {
        for x in 0..width {
            let source_offset = ((y * width + x) * 4) as usize;
            let pixel = &frame.rgba()[source_offset..source_offset + 4];
            let offset = wmf_bits_start + (((height - 1 - y) * width + x) * 4) as usize;
            assert_eq!(
                &wmf_bytes[offset..offset + 4],
                &[pixel[2], pixel[1], pixel[0], 255],
                "WMF BGRA bits ({x}, {y})"
            );
        }
    }
    let wmf_eof = wmf_record + wmf_stretch;
    assert_eq!(get_u32(&wmf_bytes, wmf_eof), 3);
    assert_eq!(get_u16(&wmf_bytes, wmf_eof + 4), 0);
    assert_eq!(ninocut_codec::decode_wmf(&wmf_bytes).unwrap(), frame);

    let second_wmf = root.join("frame-again.wmf");
    let converted_second = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&second_wmf),
        ],
    );
    assert_eq!(converted_second["output_format"], "wmf");
    assert_eq!(wmf_bytes, std::fs::read(&second_wmf).unwrap());

    // Non-opaque PNG source alpha is dropped to opaque 255 for both formats.
    let alpha_frame =
        ninocut_codec::Frame::new(2, 1, vec![10, 20, 30, 40, 200, 210, 220, 128]).unwrap();
    let alpha_png = root.join("alpha.png");
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_emf = root.join("alpha.emf");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_emf),
        ],
    );
    let alpha_decoded = ninocut_codec::decode_emf(&std::fs::read(&alpha_emf).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );
    let alpha_wmf = root.join("alpha.wmf");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_wmf),
        ],
    );
    let alpha_decoded = ninocut_codec::decode_wmf(&std::fs::read(&alpha_wmf).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );

    // Probe metadata for both formats.
    let probed = ok(&session, &["codec", "probe", &path_str(&emf)]);
    assert_eq!(probed["format"], "emf");
    assert_eq!(probed["info"]["container"], "emf");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "emf");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_compression"], "metafile");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 32);
    let probed = ok(&session, &["codec", "probe", &path_str(&wmf)]);
    assert_eq!(probed["format"], "wmf");
    assert_eq!(probed["info"]["container"], "wmf");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "wmf");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_compression"], "metafile");
    assert_eq!(probed["info"]["video_bits_per_pixel"], 32);

    // -> PNG roundtrip preserves opaque RGB exactly.
    let roundtrip_emf_png = root.join("roundtrip-emf.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&emf),
            &path_str(&roundtrip_emf_png),
        ],
    );
    assert_eq!(converted["input_format"], "emf");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_emf_png, &frame);
    let roundtrip_wmf_png = root.join("roundtrip-wmf.png");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wmf),
            &path_str(&roundtrip_wmf_png),
        ],
    );
    assert_eq!(converted["input_format"], "wmf");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_wmf_png, &frame);

    // codec frames: one frame each; --audio rejected.
    let frames_out = root.join("frames-emf-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&emf),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "emf");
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
            &path_str(&emf),
            &path_str(&root.join("frames-emf-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no audio stream"));
    let frames_out = root.join("frames-wmf-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&wmf),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "wmf");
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
            &path_str(&wmf),
            &path_str(&root.join("frames-wmf-audio-out")),
            "--audio",
            &path_str(&root.join("unused.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("no audio stream"));

    // Kind mismatches.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    for target in ["audio.emf", "audio.wmf"] {
        let failure = err(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&wav),
                &path_str(&root.join(target)),
            ],
            "invalid_argument",
        );
        assert!(failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("kind mismatch"));
    }
    for (source, target) in [(&emf, "image-emf.wav"), (&wmf, "image-wmf.wav")] {
        let failure = err(
            &session,
            &[
                "codec",
                "convert",
                &path_str(source),
                &path_str(&root.join(target)),
            ],
            "invalid_argument",
        );
        assert!(failure["error"]["message"]
            .as_str()
            .unwrap()
            .contains("kind mismatch"));
    }

    // Malformed/truncated/trailing metafiles are typed invalid_argument and
    // leave no output file behind.
    let truncated_emf = root.join("truncated.emf");
    std::fs::write(&truncated_emf, &emf_bytes[..87]).unwrap();
    let truncated_emf_out = root.join("truncated-emf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated_emf),
            &path_str(&truncated_emf_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("truncated"));
    assert!(!truncated_emf_out.exists());

    let trailing_emf = root.join("trailing.emf");
    let mut trailing_emf_bytes = emf_bytes.clone();
    trailing_emf_bytes.extend_from_slice(&[0, 0, 0, 0]);
    let new_emf_len = trailing_emf_bytes.len() as u32;
    put_u32(&mut trailing_emf_bytes, 48, new_emf_len);
    std::fs::write(&trailing_emf, &trailing_emf_bytes).unwrap();
    let trailing_emf_out = root.join("trailing-emf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&trailing_emf),
            &path_str(&trailing_emf_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("after the eof"));
    assert!(!trailing_emf_out.exists());

    let truncated_wmf = root.join("truncated.wmf");
    std::fs::write(&truncated_wmf, &wmf_bytes[..30]).unwrap();
    let truncated_wmf_out = root.join("truncated-wmf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&truncated_wmf),
            &path_str(&truncated_wmf_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("truncated"));
    assert!(!truncated_wmf_out.exists());

    let trailing_wmf = root.join("trailing.wmf");
    let mut trailing_wmf_bytes = wmf_bytes.clone();
    trailing_wmf_bytes.extend_from_slice(&[0, 0]);
    let new_wmf_words = ((trailing_wmf_bytes.len() - 22) / 2) as u32;
    put_u16(&mut trailing_wmf_bytes, 22 + 6, (new_wmf_words & 0xFFFF) as u16);
    put_u16(
        &mut trailing_wmf_bytes,
        22 + 8,
        (new_wmf_words >> 16) as u16,
    );
    std::fs::write(&trailing_wmf, &trailing_wmf_bytes).unwrap();
    let trailing_wmf_out = root.join("trailing-wmf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&trailing_wmf),
            &path_str(&trailing_wmf_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("after the meta_eof"));
    assert!(!trailing_wmf_out.exists());

    // Unsupported EMF and WMF constructs are typed not_implemented; WMF
    // detailed probe fails and falls back to magic classification without info.
    let emf_vector = emf_with_records(
        4,
        4,
        &[{
            let mut record = emf_record_with_fields(3, 8);
            record.truncate(8);
            record
        }],
    );
    let emf_vector_path = root.join("vector.emf");
    std::fs::write(&emf_vector_path, &emf_vector).unwrap();
    let emf_vector_out = root.join("vector-emf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&emf_vector_path),
            &path_str(&emf_vector_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("emr_polygon"), "{failure}");
    assert!(!emf_vector_out.exists());

    let emf_no_raster = emf_with_records(4, 4, &[emf_record_with_fields(16, 8)]);
    let emf_no_raster_path = root.join("no-raster.emf");
    std::fs::write(&emf_no_raster_path, &emf_no_raster).unwrap();
    let emf_no_raster_out = root.join("no-raster-emf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&emf_no_raster_path),
            &path_str(&emf_no_raster_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("no raster records"));
    assert!(!emf_no_raster_out.exists());

    let wmf_no_raster = wmf_standard_only(&[wmf_function_record(0x0001, 3)]);
    let wmf_no_raster_path = root.join("no-raster.wmf");
    std::fs::write(&wmf_no_raster_path, &wmf_no_raster).unwrap();
    let wmf_no_raster_out = root.join("no-raster-wmf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wmf_no_raster_path),
            &path_str(&wmf_no_raster_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("no raster records"));
    assert!(!wmf_no_raster_out.exists());
    let fallback_probe = ok(&session, &["codec", "probe", &path_str(&wmf_no_raster_path)]);
    assert_eq!(fallback_probe["format"], "wmf");
    assert!(fallback_probe["info"].is_null());

    let wmf_vector = wmf_standard_only(&[wmf_function_record(0x001B, 3)]);
    let wmf_vector_path = root.join("vector.wmf");
    std::fs::write(&wmf_vector_path, &wmf_vector).unwrap();
    let wmf_vector_out = root.join("vector-wmf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wmf_vector_path),
            &path_str(&wmf_vector_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("meta_rectangle"));
    assert!(!wmf_vector_out.exists());
    let fallback_probe = ok(&session, &["codec", "probe", &path_str(&wmf_vector_path)]);
    assert_eq!(fallback_probe["format"], "wmf");
    assert!(fallback_probe["info"].is_null());

    let mut without_bitmap = vec![0u8; 24];
    put_u32(&mut without_bitmap, 0, 12);
    put_u16(&mut without_bitmap, 4, 0x0940);
    let wmf_without_bitmap = root.join("without-bitmap.wmf");
    std::fs::write(&wmf_without_bitmap, wmf_standard_only(&[without_bitmap])).unwrap();
    let wmf_without_bitmap_out = root.join("without-bitmap-wmf.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wmf_without_bitmap),
            &path_str(&wmf_without_bitmap_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("without bitmap"));
    assert!(!wmf_without_bitmap_out.exists());
    let fallback_probe = ok(
        &session,
        &["codec", "probe", &path_str(&wmf_without_bitmap)],
    );
    assert_eq!(fallback_probe["format"], "wmf");
    assert!(fallback_probe["info"].is_null());

    // Capabilities entries for both formats.
    for (name, ext) in [("emf", "emf"), ("wmf", "wmf")] {
        let cap = capability(&session, name);
        assert_eq!(cap["container_format"], name);
        assert_eq!(cap["kind"], "image");
        assert_eq!(cap["extensions"], json!([ext]));
        assert_eq!(cap["encode"], true);
        assert_eq!(cap["decode"], true);
        assert_eq!(cap["limits"]["max_side"], 16_384);
        assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
        assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
        assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
        assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
        assert!(cap["notes"].is_string());
    }
}

#[test]
fn codec_emf_and_wmf_engine_assets_render_and_validate() {
    assert_engine_asset("m35-wmf-emf-engine", "emf", "image_emf", "pic_emf", [200, 100, 50]);
    assert_engine_asset("m35-wmf-emf-engine-wmf", "wmf", "image_wmf", "pic_wmf", [30, 160, 220]);
}
