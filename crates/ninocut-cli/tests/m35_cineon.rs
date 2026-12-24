//! M35 CLI integration coverage: Cineon (.cin) codec convert/probe/frames,
//! capabilities, typed errors, handcrafted headers, and engine still-image
//! assets/render/validation.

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
    let created = ok(session, &["project", "create", "M35 Cineon"]);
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

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn handcrafted_cineon(
    width: u32,
    height: u32,
    bit_size: u8,
    channels: u8,
    packing: u8,
    interleave: u8,
    eol_padding: u32,
    eoi_padding: u32,
    data: &[u8],
) -> Vec<u8> {
    let mut bytes = vec![0u8; 2048];
    put_u32(&mut bytes, 0, 0x802A_5FD7);
    put_u32(&mut bytes, 4, 2048);
    put_u32(&mut bytes, 8, 1024);
    put_u32(&mut bytes, 12, 1024);
    put_u32(&mut bytes, 16, 0);
    put_u32(&mut bytes, 20, (2048 + data.len()) as u32);
    bytes[24..32].copy_from_slice(b"V4.5\0\0\0\0");
    bytes[192] = 0;
    bytes[193] = channels;
    for channel in 0..3 {
        let base = 196 + channel * 28;
        bytes[base] = 0;
        bytes[base + 1] = (channel + 1) as u8;
        bytes[base + 2] = bit_size;
        put_u32(&mut bytes, base + 4, width);
        put_u32(&mut bytes, base + 8, height);
        put_u32(&mut bytes, base + 20, 1023.0f32.to_bits());
        put_u32(&mut bytes, base + 24, 2.048f32.to_bits());
    }
    bytes[680] = interleave;
    bytes[681] = packing;
    bytes[682] = 0;
    bytes[683] = 0;
    put_u32(&mut bytes, 684, eol_padding);
    put_u32(&mut bytes, 688, eoi_padding);
    bytes.extend_from_slice(data);
    bytes
}

#[test]
fn codec_cineon_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-cineon");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 7u32;
    let height = 5u32;
    let frame = varied_opaque_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let cineon = root.join("frame.cin");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&cineon),
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "cineon");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let cineon_bytes = std::fs::read(&cineon).unwrap();
    assert_eq!(cineon_bytes.len(), 2048 + (width * height * 4) as usize);
    assert_eq!(converted["bytes"].as_u64().unwrap() as usize, cineon_bytes.len());
    let field32 = |offset: usize| -> u32 {
        u32::from_be_bytes(cineon_bytes[offset..offset + 4].try_into().unwrap())
    };
    assert_eq!(field32(0), 0x802A_5FD7);
    assert_eq!(field32(4), 2048);
    assert_eq!(field32(8), 1024);
    assert_eq!(field32(12), 1024);
    assert_eq!(field32(16), 0);
    assert_eq!(field32(20) as usize, cineon_bytes.len());
    assert_eq!(&cineon_bytes[24..32], b"V4.5\0\0\0\0");
    assert!(cineon_bytes[32..192].iter().all(|byte| *byte == 0));
    assert_eq!(cineon_bytes[192], 0);
    assert_eq!(cineon_bytes[193], 3);
    for channel in 0..3 {
        let base = 196 + channel * 28;
        assert_eq!(cineon_bytes[base], 0);
        assert_eq!(cineon_bytes[base + 1], (channel + 1) as u8);
        assert_eq!(cineon_bytes[base + 2], 10);
        assert_eq!(field32(base + 4), width);
        assert_eq!(field32(base + 8), height);
        assert_eq!(field32(base + 20), 1023.0f32.to_bits());
        assert_eq!(field32(base + 24), 2.048f32.to_bits());
    }
    assert_eq!(cineon_bytes[680], 0);
    assert_eq!(cineon_bytes[681], 5);
    assert_eq!(cineon_bytes[682], 0);
    assert_eq!(cineon_bytes[683], 0);
    assert_eq!(field32(684), 0);
    assert_eq!(field32(688), 0);
    assert!(cineon_bytes[692..2048].iter().all(|byte| *byte == 0));
    assert_eq!(ninocut_codec::decode_cineon(&cineon_bytes).unwrap(), frame);

    // Deterministic encode.
    let second = root.join("frame-again.cin");
    let converted_second = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&second),
        ],
    );
    assert_eq!(converted_second["output_format"], "cineon");
    assert_eq!(cineon_bytes, std::fs::read(&second).unwrap());

    // Non-opaque PNG source alpha is dropped to opaque 255.
    let alpha_frame =
        ninocut_codec::Frame::new(2, 1, vec![10, 20, 30, 40, 200, 210, 220, 128]).unwrap();
    let alpha_png = root.join("alpha.png");
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_cineon = root.join("alpha.cin");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&alpha_png),
            &path_str(&alpha_cineon),
        ],
    );
    let alpha_decoded =
        ninocut_codec::decode_cineon(&std::fs::read(&alpha_cineon).unwrap()).unwrap();
    assert_eq!(
        alpha_decoded.rgba(),
        &[10, 20, 30, 255, 200, 210, 220, 255]
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&cineon)]);
    assert_eq!(probed["format"], "cineon");
    assert_eq!(probed["info"]["container"], "cineon");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "cineon");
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
            &path_str(&cineon),
            &path_str(&roundtrip_png),
        ],
    );
    assert_eq!(converted["input_format"], "cineon");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Handcrafted 10-bit RGB with end-of-line/image padding and non-UTF8
    // metadata succeeds through probe and convert.
    let padded_data = [
        0x19, 0x0C, 0x84, 0xB0, 0xDE, 0xAD, 0xBE, 0xEF, 0x7D, 0x25, 0x8A, 0xF0, 0x11, 0x22, 0x33,
        0x44, 0xCA, 0xFE,
    ];
    let mut padded_file = handcrafted_cineon(1, 2, 10, 3, 5, 0, 4, 2, &padded_data);
    for byte in &mut padded_file[32..192] {
        *byte = 0xFF;
    }
    let padded_cineon = root.join("padded.cin");
    std::fs::write(&padded_cineon, &padded_file).unwrap();
    let padded_probe = ok(&session, &["codec", "probe", &path_str(&padded_cineon)]);
    assert_eq!(padded_probe["format"], "cineon");
    assert_eq!(padded_probe["info"]["width"], 1);
    assert_eq!(padded_probe["info"]["height"], 2);
    let padded_png = root.join("padded.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&padded_cineon),
            &path_str(&padded_png),
        ],
    );
    let padded_frame = ninocut_codec::decode_png(&std::fs::read(&padded_png).unwrap()).unwrap();
    let scale = |value: u32| ((value * 255 + 511) / 1023) as u8;
    assert_eq!(
        padded_frame.rgba(),
        &[
            scale(100),
            scale(200),
            scale(300),
            255,
            scale(500),
            scale(600),
            scale(700),
            255
        ]
    );

    // codec frames Cineon one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&cineon),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "cineon");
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
            &path_str(&cineon),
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

    // Kind mismatches, malformed/truncated/trailing Cineon, and unsupported
    // bit size / packing / channel count.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.cin")),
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
            &path_str(&cineon),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.cin");
    std::fs::write(&truncated, &cineon_bytes[..cineon_bytes.len() - 1]).unwrap();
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
    let trailing = root.join("trailing.cin");
    let mut trailing_bytes = cineon_bytes.clone();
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
    let eight_bit = root.join("eight-bit.cin");
    std::fs::write(
        &eight_bit,
        handcrafted_cineon(1, 1, 8, 3, 5, 0, 0, 0, &[1, 2, 3, 4]),
    )
    .unwrap();
    let eight_bit_out = root.join("eight-bit.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&eight_bit),
            &path_str(&eight_bit_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("bit size") || message.contains("unsupported"), "{failure}");
    assert!(!eight_bit_out.exists());
    // codec probe falls back to magic classification without info metadata
    // when the detailed probe parser rejects an unsupported payload.
    let fallback_probe = ok(&session, &["codec", "probe", &path_str(&eight_bit)]);
    assert_eq!(fallback_probe["format"], "cineon");
    assert!(fallback_probe["info"].is_null());
    let bad_packing = root.join("bad-packing.cin");
    std::fs::write(
        &bad_packing,
        handcrafted_cineon(1, 1, 10, 3, 0, 0, 0, 0, &[0; 4]),
    )
    .unwrap();
    let bad_packing_out = root.join("bad-packing.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&bad_packing),
            &path_str(&bad_packing_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("packing"));
    assert!(!bad_packing_out.exists());
    let one_channel = root.join("one-channel.cin");
    std::fs::write(
        &one_channel,
        handcrafted_cineon(1, 1, 10, 1, 5, 0, 0, 0, &[0; 4]),
    )
    .unwrap();
    let one_channel_out = root.join("one-channel.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&one_channel),
            &path_str(&one_channel_out),
        ],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("channel"));
    assert!(!one_channel_out.exists());

    // Engine asset import/render/validate for .cin.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.cin");
    std::fs::write(&asset_path, ninocut_codec::encode_cineon(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_cin",
            "--filename",
            "pic.cin",
        ],
    );
    assert_eq!(imported["kind"], "image_cineon");
    assert_eq!(imported["path"], "assets/pic.cin");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_cin",
            "--asset",
            "pic_cin",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-cin.png");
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
        "Cineon image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "Cineon asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "Cineon asset must validate cleanly: {diagnostics:?}"
    );

    let cap = capability(&session, "cineon");
    assert_eq!(cap["container_format"], "cineon");
    assert_eq!(cap["kind"], "image");
    assert_eq!(cap["extensions"], json!(["cin"]));
    assert_eq!(cap["encode"], true);
    assert_eq!(cap["decode"], true);
    assert_eq!(cap["limits"]["max_side"], 16_384);
    assert_eq!(cap["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(cap["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(cap["limits"]["max_working_bytes"], 268_435_456u64);
    assert!(cap["notes"].is_string());
}
