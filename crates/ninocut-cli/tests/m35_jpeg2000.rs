//! M35 CLI integration coverage: JPEG 2000 (JP2/J2K/JPH) codec
//! probe/convert/frames, deterministic lossless encode, typed errors,
//! capabilities, and engine still-image assets/render.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

const RGB8_JP2: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_rgb8.jp2");
const RGB8_J2K: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_rgb8.j2k");
const RGBA8_JP2: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_rgba8.jp2");
const GRAY8_JP2: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_gray8.jp2");
const GRAY16_JP2: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_gray16.jp2");
const LOSSY97_JP2: &[u8] = include_bytes!("../../ninocut-codec/tests/fixtures/jpeg2000_lossy97.jp2");

const JP2_SIGNATURE: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, b'j', b'P', b' ', b' ', 0x0d, 0x0a, 0x87, 0x0a,
];
const J2K_SIGNATURE: [u8; 4] = [0xff, 0x4f, 0xff, 0x51];
const ALPHA_BY_X: [u8; 8] = [255, 128, 0, 64, 200, 17, 91, 255];
const GRAY16_8BIT: [u8; 8] = [0, 1, 2, 127, 254, 255, 50, 150];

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

fn probe(session: &TestSession, path: &Path) -> Value {
    ok(session, &["codec", "probe", &path_str(path)])
}

#[allow(clippy::too_many_arguments)]
fn assert_probe(
    session: &TestSession,
    path: &Path,
    width: u64,
    height: u64,
    bits: u64,
    color_type: &str,
    channels: u64,
    colorspace: &str,
) -> Value {
    let probed = probe(session, path);
    assert_eq!(probed["format"], "jpeg2000");
    assert_eq!(probed["info"]["container"], "jpeg2000");
    assert_eq!(probed["info"]["width"], json!(width));
    assert_eq!(probed["info"]["height"], json!(height));
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "jpeg2000");
    assert_eq!(probed["info"]["image_bits_per_channel"], json!(bits));
    assert_eq!(probed["info"]["image_color_type"], color_type);
    assert_eq!(probed["info"]["image_channels"], json!(channels));
    assert_eq!(probed["info"]["image_colorspace"], colorspace);
    probed
}

fn decode_png(path: &Path) -> ninocut_codec::Frame {
    ninocut_codec::decode_png(&std::fs::read(path).unwrap()).unwrap()
}

fn pixel(frame: &ninocut_codec::Frame, x: u32, y: u32) -> [u8; 4] {
    let offset = ((y * frame.width() + x) * 4) as usize;
    let raw = &frame.rgba()[offset..offset + 4];
    [raw[0], raw[1], raw[2], raw[3]]
}

fn expected_rgb(x: u32, y: u32) -> [u8; 3] {
    [
        ((x * 37 + y * 11) % 256) as u8,
        ((x * 13 + y * 53 + 40) % 256) as u8,
        ((x * 29 + y * 7 + 120) % 256) as u8,
    ]
}

fn assert_rgb_frame(frame: &ninocut_codec::Frame) {
    assert_eq!((frame.width(), frame.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let [r, g, b] = expected_rgb(x, y);
            assert_eq!(
                pixel(frame, x, y),
                [r, g, b, 255],
                "RGB fixture pixel ({x},{y})"
            );
        }
    }
}

fn assert_pixel_near(
    frame: &ninocut_codec::Frame,
    x: u32,
    y: u32,
    expected: [u8; 4],
    tolerance: u8,
) {
    let actual = pixel(frame, x, y);
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= tolerance,
            "pixel ({x},{y}) = {actual:?}, expected {expected:?} +/- {tolerance}"
        );
    }
}

fn synthetic_rgba_frame() -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity(8 * 6 * 4);
    for y in 0..6u32 {
        for x in 0..8u32 {
            let [r, g, b] = expected_rgb(x, y);
            let a = ALPHA_BY_X[x as usize];
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    ninocut_codec::Frame::new(8, 6, rgba).expect("valid RGBA source frame")
}

fn render_frame() -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity(8 * 8 * 4);
    for y in 0..8u32 {
        for x in 0..8u32 {
            rgba.extend_from_slice(&[(x * 30) as u8, (y * 30) as u8, 100, 255]);
        }
    }
    ninocut_codec::Frame::new(8, 8, rgba).expect("valid render frame")
}

fn convert(session: &TestSession, input: &Path, output: &Path) -> Value {
    ok(
        session,
        &["codec", "convert", &path_str(input), &path_str(output)],
    )
}

fn assert_jpeg2000_capability(session: &TestSession) {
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
        .find(|entry| entry["name"] == "jpeg2000")
        .expect("missing jpeg2000 capability format");
    assert_eq!(entry["container_format"], "jpeg2000");
    assert_eq!(entry["kind"], "image");
    assert_eq!(entry["extensions"], json!(["jp2", "j2k", "j2c", "jph"]));
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert_eq!(entry["limits"]["max_side"], 16_384);
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(entry["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_output_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_working_bytes"], 536_870_912u64);
    let notes = entry["notes"].as_str().expect("jpeg2000 capability notes");
    assert!(notes.contains("JPEG 2000"), "{notes}");
    assert!(notes.contains("oxideav-jpeg2000"), "{notes}");
    assert!(notes.contains("deterministic lossless"), "{notes}");
    assert!(notes.contains("frame 0"), "{notes}");
    assert!(notes.contains(".jph is decode-only"), "{notes}");
    assert!(notes.contains("image_jpeg2000"), "{notes}");
    assert!(notes.contains("not a render output"), "{notes}");
}

fn assert_capability_has_no_render_output(session: &TestSession) {
    let caps = session
        .command()
        .args(["codec", "capabilities", "--json"])
        .output()
        .expect("run codec capabilities");
    let caps = parse(&caps);
    assert_eq!(caps["ok"], true);
    let render_outputs = caps["data"]["render_outputs"]
        .as_array()
        .expect("render_outputs array");
    for extension in ["jp2", "j2k", "j2c", "jph"] {
        assert!(
            !render_outputs.iter().any(|output| {
                output.as_str() == Some(extension) || output["extension"] == extension
            }),
            "{extension} must not be a render output: {render_outputs:?}"
        );
    }
}

#[test]
fn codec_jpeg2000_probe_and_decode_convert_to_png() {
    let session = TestSession::new("m35-jpeg2000-probe");
    let root = session.root.clone();
    let _project = create_project(&session);

    let rgb_jp2 = root.join("rgb8.jp2");
    let rgb_j2k = root.join("rgb8.j2k");
    let rgba_jp2 = root.join("rgba8.jp2");
    let gray8_jp2 = root.join("gray8.jp2");
    let gray16_jp2 = root.join("gray16.jp2");
    let lossy_jp2 = root.join("lossy97.jp2");
    std::fs::write(&rgb_jp2, RGB8_JP2).unwrap();
    std::fs::write(&rgb_j2k, RGB8_J2K).unwrap();
    std::fs::write(&rgba_jp2, RGBA8_JP2).unwrap();
    std::fs::write(&gray8_jp2, GRAY8_JP2).unwrap();
    std::fs::write(&gray16_jp2, GRAY16_JP2).unwrap();
    std::fs::write(&lossy_jp2, LOSSY97_JP2).unwrap();

    assert_probe(&session, &rgb_jp2, 8, 6, 8, "rgb", 3, "rgb");
    assert_probe(&session, &rgb_j2k, 8, 6, 8, "rgb", 3, "unspecified");
    assert_probe(&session, &rgba_jp2, 8, 6, 8, "rgba", 4, "rgb");
    assert_probe(&session, &gray8_jp2, 8, 6, 8, "grayscale", 1, "gray");
    assert_probe(&session, &gray16_jp2, 8, 6, 16, "grayscale", 1, "gray");
    assert_probe(&session, &lossy_jp2, 8, 8, 8, "rgb", 3, "rgb");

    // RGB JP2 and raw J2K decode identically to straight-alpha RGBA8 PNG.
    let jp2_png = root.join("rgb8-jp2.png");
    let j2k_png = root.join("rgb8-j2k.png");
    let converted = convert(&session, &rgb_jp2, &jp2_png);
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "jpeg2000");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], 8);
    assert_eq!(converted["height"], 6);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    convert(&session, &rgb_j2k, &j2k_png);
    let jp2_frame = decode_png(&jp2_png);
    let j2k_frame = decode_png(&j2k_png);
    assert_rgb_frame(&jp2_frame);
    assert_rgb_frame(&j2k_frame);
    assert_eq!(jp2_frame.rgba(), j2k_frame.rgba());

    // RGBA JP2 preserves straight alpha, including RGB under alpha 0.
    let rgba_png = root.join("rgba8.png");
    convert(&session, &rgba_jp2, &rgba_png);
    let rgba_frame = decode_png(&rgba_png);
    assert_eq!((rgba_frame.width(), rgba_frame.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let [r, g, b] = expected_rgb(x, y);
            assert_eq!(
                pixel(&rgba_frame, x, y),
                [r, g, b, ALPHA_BY_X[x as usize]],
                "RGBA fixture pixel ({x},{y})"
            );
        }
    }

    // Grayscale8 expands opaque.
    let gray8_png = root.join("gray8.png");
    convert(&session, &gray8_jp2, &gray8_png);
    let gray8_frame = decode_png(&gray8_png);
    assert_eq!((gray8_frame.width(), gray8_frame.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let value = ((x * 31 + y * 17) % 256) as u8;
            assert_eq!(pixel(&gray8_frame, x, y), [value, value, value, 255]);
        }
    }

    // Gray16 scales to 8 bits with deterministic rounding.
    let gray16_png = root.join("gray16.png");
    convert(&session, &gray16_jp2, &gray16_png);
    let gray16_frame = decode_png(&gray16_png);
    assert_eq!((gray16_frame.width(), gray16_frame.height()), (8, 6));
    for y in 0..6u32 {
        for x in 0..8u32 {
            let value = GRAY16_8BIT[((x + y * 8) % 8) as usize];
            assert_eq!(pixel(&gray16_frame, x, y), [value, value, value, 255]);
        }
    }

    // Lossy 9-7 decodes close to the smooth source gradient.
    let lossy_png = root.join("lossy97.png");
    convert(&session, &lossy_jp2, &lossy_png);
    let lossy_frame = decode_png(&lossy_png);
    assert_eq!((lossy_frame.width(), lossy_frame.height()), (8, 8));
    for y in 0..8u32 {
        for x in 0..8u32 {
            let expected = [
                (x * 30 + 10) as u8,
                (y * 30 + 20) as u8,
                128,
                255,
            ];
            assert_pixel_near(&lossy_frame, x, y, expected, 4);
        }
    }
}

#[test]
fn codec_jpeg2000_encode_roundtrip_frames_and_errors() {
    let session = TestSession::new("m35-jpeg2000-convert");
    let root = session.root.clone();
    let _project = create_project(&session);

    let source = synthetic_rgba_frame();
    let source_png_bytes = ninocut_codec::encode_png(&source).expect("encode source PNG");
    let source_png = root.join("source.png");
    std::fs::write(&source_png, &source_png_bytes).unwrap();
    let expected = decode_png(&source_png);

    // PNG -> JP2/J2K/J2C deterministic lossless encoded outputs.
    for extension in ["jp2", "j2k", "j2c"] {
        let first = root.join(format!("encoded.{extension}"));
        let second = root.join(format!("encoded-again.{extension}"));
        let converted = convert(&session, &source_png, &first);
        assert_eq!(converted["kind"], "image");
        assert_eq!(converted["input_format"], "png");
        assert_eq!(converted["output_format"], "jpeg2000");
        assert_eq!(converted["width"], 8);
        assert_eq!(converted["height"], 6);
        assert!(converted["bytes"].as_u64().unwrap() > 0);
        convert(&session, &source_png, &second);
        let bytes = std::fs::read(&first).unwrap();
        assert_eq!(
            bytes,
            std::fs::read(&second).unwrap(),
            "{extension} encode must be deterministic"
        );
        if extension == "jp2" {
            assert_eq!(&bytes[..12], &JP2_SIGNATURE);
            assert_eq!(&bytes[16..20], b"ftyp");
            assert_eq!(&bytes[20..24], b"jp2 ");
            assert!(bytes.windows(4).any(|window| window == b"jp2c"));
            assert_probe(&session, &first, 8, 6, 8, "rgba", 4, "rgb");
        } else {
            assert_eq!(&bytes[..4], &J2K_SIGNATURE);
            assert!(!bytes.starts_with(&JP2_SIGNATURE));
            assert!(!bytes.windows(4).any(|window| window == b"jp2c"));
            assert_probe(&session, &first, 8, 6, 8, "rgba", 4, "unspecified");
        }
        let roundtrip = root.join(format!("roundtrip-{extension}.png"));
        let converted_back = convert(&session, &first, &roundtrip);
        assert_eq!(converted_back["input_format"], "jpeg2000");
        assert_eq!(converted_back["output_format"], "png");
        let decoded = decode_png(&roundtrip);
        assert_eq!(
            (decoded.width(), decoded.height()),
            (8, 6),
            "{extension} round-trip dimensions"
        );
        assert_eq!(
            decoded.rgba(),
            expected.rgba(),
            "{extension} round-trip pixels"
        );
    }

    // .jph is decode-only for encode but remains a valid decode input.
    let rejected_jph = root.join("encoded.jph");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&source_png),
            &path_str(&rejected_jph),
        ],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap();
    assert!(message.contains("decode-only"), "{failure}");
    assert!(message.contains("JPEG 2000"), "{failure}");
    assert!(message.contains("HTJ2K"), "{failure}");
    assert!(message.contains(".jp2"), "{failure}");
    assert!(!rejected_jph.exists());
    let jph_input = root.join("input.jph");
    std::fs::write(&jph_input, RGB8_JP2).unwrap();
    let jph_png = root.join("input-jph.png");
    let converted = convert(&session, &jph_input, &jph_png);
    assert_eq!(converted["input_format"], "jpeg2000");
    assert_eq!(converted["output_format"], "png");
    assert_rgb_frame(&decode_png(&jph_png));

    // codec frames extracts one PNG frame from JP2 and raw J2K; --audio rejected.
    let rgb_jp2 = root.join("rgb8.jp2");
    let rgb_j2k = root.join("rgb8.j2k");
    std::fs::write(&rgb_jp2, RGB8_JP2).unwrap();
    std::fs::write(&rgb_j2k, RGB8_J2K).unwrap();
    for (label, input) in [("jp2", &rgb_jp2), ("j2k", &rgb_j2k)] {
        let frames_out = root.join(format!("frames-{label}"));
        let extracted = ok(
            &session,
            &[
                "codec",
                "frames",
                &path_str(input),
                &path_str(&frames_out),
            ],
        );
        assert_eq!(extracted["format"], "jpeg2000");
        assert_eq!(extracted["frames"], 1);
        assert_eq!(extracted["width"], 8);
        assert_eq!(extracted["height"], 6);
        assert!(extracted["audio"].is_null());
        assert_rgb_frame(&decode_png(&frames_out.join("frame-000000.png")));
    }
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&rgb_jp2),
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

    // Audio/image kind mismatches.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.jp2")),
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
            &path_str(&rgb_jp2),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));

    // Truncated signatures/files, trailing bytes, and ihdr/SIZ mismatch fail as decode errors.
    let mut damaged_cases: Vec<(&str, Vec<u8>, Vec<&str>)> = vec![
        (
            "truncated.jp2",
            RGB8_JP2[..RGB8_JP2.len() - 1].to_vec(),
            vec!["decode", "truncated", "jpeg 2000"],
        ),
        (
            "signature.jp2",
            RGB8_JP2[..6].to_vec(),
            vec!["truncated", "jpeg 2000"],
        ),
        (
            "trailing.j2k",
            {
                let mut bytes = RGB8_J2K.to_vec();
                bytes.push(0);
                bytes
            },
            vec!["decode", "trailing"],
        ),
        (
            "ihdr-mismatch.jp2",
            {
                let mut bytes = RGB8_JP2.to_vec();
                bytes[52..56].copy_from_slice(&7u32.to_be_bytes());
                bytes
            },
            vec!["decode", "ihdr", "disagrees"],
        ),
    ];
    for (name, bytes, expected_fragments) in damaged_cases.drain(..) {
        let input = root.join(name);
        std::fs::write(&input, &bytes).unwrap();
        let bad_out = root.join(format!("{name}.png"));
        let failure = err(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&input),
                &path_str(&bad_out),
            ],
            "invalid_argument",
        );
        let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
        assert!(
            expected_fragments
                .iter()
                .any(|fragment| message.contains(fragment)),
            "unexpected error for {name}: {failure}"
        );
        assert!(!bad_out.exists(), "failed convert must not create {bad_out:?}");
    }

    // Unsupported component layout and unimplemented coding tool map to typed unsupported.
    let siz = RGB8_J2K
        .windows(2)
        .position(|window| window == [0xff, 0x51])
        .expect("fixture has SIZ");
    let mut signed = RGB8_J2K.to_vec();
    signed[siz + 40] |= 0x80;
    let signed_path = root.join("signed.j2k");
    std::fs::write(&signed_path, &signed).unwrap();
    let signed_out = root.join("signed.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&signed_path),
            &path_str(&signed_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("jpeg 2000") || message.contains("unsupported"),
        "{failure}"
    );
    assert!(!signed_out.exists());

    let cod = RGB8_J2K
        .windows(2)
        .position(|window| window == [0xff, 0x52])
        .expect("fixture has COD");
    let mut reserved = RGB8_J2K.to_vec();
    reserved[cod + 13] = 0x02;
    let reserved_path = root.join("reserved-transform.j2k");
    std::fs::write(&reserved_path, &reserved).unwrap();
    let reserved_out = root.join("reserved.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&reserved_path),
            &path_str(&reserved_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("coding tool") || message.contains("not implemented"),
        "{failure}"
    );
    assert!(!reserved_out.exists());
}

#[test]
fn codec_jpeg2000_assets_render_and_capabilities() {
    let session = TestSession::new("m35-jpeg2000-assets");
    let root = session.root.clone();
    let _project = create_project(&session);

    // 8x8 opaque fixture generated deterministically through the public encoder.
    let render_source = root.join("render8.jp2");
    std::fs::write(
        &render_source,
        ninocut_codec::encode_jpeg2000(&render_frame()).expect("encode render JP2"),
    )
    .unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&render_source),
            "--id",
            "pic_jp2",
            "--filename",
            "pic.jp2",
        ],
    );
    assert_eq!(imported["kind"], "image_jpeg2000");
    assert_eq!(imported["path"], "assets/pic.jp2");

    // All JPEG 2000 extensions map to the same image_jpeg2000 asset kind.
    let j2k_source = root.join("source.j2k");
    let j2c_source = root.join("source.j2c");
    let jph_source = root.join("source.jph");
    std::fs::write(&j2k_source, RGB8_J2K).unwrap();
    std::fs::write(&j2c_source, RGB8_J2K).unwrap();
    std::fs::write(&jph_source, RGB8_JP2).unwrap();
    for (id, filename, source) in [
        ("alias_j2k", "alias.j2k", &j2k_source),
        ("alias_j2c", "alias.j2c", &j2c_source),
        ("alias_jph", "alias.jph", &jph_source),
    ] {
        let imported = ok(
            &session,
            &[
                "asset",
                "import",
                &path_str(source),
                "--id",
                id,
                "--filename",
                filename,
            ],
        );
        assert_eq!(imported["kind"], "image_jpeg2000");
        assert_eq!(imported["path"], format!("assets/{filename}"));
    }

    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_jp2",
            "--asset",
            "pic_jp2",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-jp2.png");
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
        "JPEG 2000 image asset render must load cleanly: {warnings:?}"
    );
    let image = decode_png(&rendered_png);
    assert_eq!((image.width(), image.height()), (8, 8));
    assert_eq!(pixel(&image, 4, 4), [120, 120, 100, 255]);
    assert_eq!(pixel(&image, 0, 0), [0, 0, 100, 255]);
    assert_eq!(pixel(&image, 7, 7), [210, 210, 100, 255]);

    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "JPEG 2000 asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "JPEG 2000 assets must validate cleanly: {diagnostics:?}"
    );

    assert_jpeg2000_capability(&session);
    assert_capability_has_no_render_output(&session);
}
