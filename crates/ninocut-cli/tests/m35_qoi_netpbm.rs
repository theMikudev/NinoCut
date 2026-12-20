//! M35 CLI integration coverage: QOI and Netpbm (PNM/PBM/PGM/PPM/PAM) codec
//! convert/probe/frames, capabilities, typed errors, and engine still-image
//! assets/render.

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

#[test]
fn codec_qoi_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-qoi");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 16u32;
    let height = 12u32;
    let frame = gradient_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let qoi = root.join("frame.qoi");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&qoi)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "qoi");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let qoi_bytes = std::fs::read(&qoi).unwrap();
    assert_eq!(&qoi_bytes[0..4], b"qoif");
    assert_eq!(u32::from_be_bytes(qoi_bytes[4..8].try_into().unwrap()), width);
    assert_eq!(u32::from_be_bytes(qoi_bytes[8..12].try_into().unwrap()), height);
    assert_eq!(qoi_bytes[12], 4, "alpha frame encodes 4-channel QOI");
    assert_eq!(qoi_bytes[13], 0, "encoder writes sRGB colorspace 0");
    assert_eq!(
        &qoi_bytes[qoi_bytes.len() - 8..],
        &[0, 0, 0, 0, 0, 0, 0, 1]
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&qoi)]);
    assert_eq!(probed["format"], "qoi");
    assert_eq!(probed["info"]["container"], "qoi");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "qoi");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_channels"], 4);
    assert_eq!(probed["info"]["image_colorspace"], "srgb");

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&qoi), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "qoi");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip_png, &frame);

    // Deterministic opaque QOI encodes 3 channels.
    let opaque = uniform_frame(24, 16, [30, 140, 210, 255]);
    let opaque_png = root.join("opaque.png");
    std::fs::write(&opaque_png, ninocut_codec::encode_png(&opaque).unwrap()).unwrap();
    let first = root.join("opaque-a.qoi");
    let second = root.join("opaque-b.qoi");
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
        assert_eq!(converted["output_format"], "qoi");
    }
    let first_bytes = std::fs::read(&first).unwrap();
    assert_eq!(first_bytes, std::fs::read(&second).unwrap());
    assert_eq!(first_bytes[12], 3);
    let probed_opaque = ok(&session, &["codec", "probe", &path_str(&first)]);
    assert_eq!(probed_opaque["format"], "qoi");
    assert_eq!(probed_opaque["info"]["image_color_type"], "rgb");
    assert_eq!(probed_opaque["info"]["image_channels"], 3);
    assert_eq!(probed_opaque["info"]["image_colorspace"], "srgb");

    // codec frames QOI one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&qoi), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "qoi");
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
            &path_str(&qoi),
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

    // Audio/image kind mismatches and malformed QOI conversion errors.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.qoi")),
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
            &path_str(&qoi),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.qoi");
    std::fs::write(&truncated, &qoi_bytes[..qoi_bytes.len() - 1]).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&bad_out)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated") || message.contains("marker"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Asset import + engine render from QOI.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.qoi");
    std::fs::write(&asset_path, ninocut_codec::encode_qoi(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_qoi",
            "--filename",
            "pic.qoi",
        ],
    );
    assert_eq!(imported["kind"], "image_qoi");
    assert_eq!(imported["path"], "assets/pic.qoi");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_qoi",
            "--asset",
            "pic_qoi",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-qoi.png");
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
        "QOI image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 0);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "QOI asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "QOI assets must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "qoi", json!(["qoi"]));
}

#[test]
fn codec_netpbm_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-netpbm");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 16u32;
    let height = 12u32;
    let frame = gradient_frame(width, height);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let ppm = root.join("frame.ppm");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&ppm)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "netpbm");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let ppm_bytes = std::fs::read(&ppm).unwrap();
    let expected_header = format!("P6\n{width} {height}\n255\n");
    assert!(ppm_bytes.starts_with(expected_header.as_bytes()));
    assert_eq!(
        ppm_bytes.len(),
        expected_header.len() + (width * height * 3) as usize
    );

    let probed = ok(&session, &["codec", "probe", &path_str(&ppm)]);
    assert_eq!(probed["format"], "netpbm");
    assert_eq!(probed["info"]["container"], "netpbm");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "netpbm");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_color_type"], "rgb");
    assert_eq!(probed["info"]["image_channels"], 3);
    assert!(probed["info"]["image_colorspace"].is_null());

    // .pnm target is the same deterministic binary PPM P6 encode.
    let pnm = root.join("frame.pnm");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&pnm)],
    );
    assert_eq!(converted["output_format"], "netpbm");
    assert_eq!(std::fs::read(&pnm).unwrap(), ppm_bytes);
    let probed = ok(&session, &["codec", "probe", &path_str(&pnm)]);
    assert_eq!(probed["format"], "netpbm");

    // PPM decode drops alpha to opaque RGB; parser ROUNDTRIP exact RGB.
    let roundtrip_png = root.join("roundtrip.png");
    ok(
        &session,
        &["codec", "convert", &path_str(&ppm), &path_str(&roundtrip_png)],
    );
    let decoded_png = ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!(
        (decoded_png.width(), decoded_png.height()),
        (width, height)
    );
    for (actual, expected) in decoded_png.rgba().chunks_exact(4).zip(frame.rgba().chunks_exact(4)) {
        assert_eq!(&actual[..3], &expected[..3]);
        assert_eq!(actual[3], 255, "PPM encode drops alpha to opaque");
    }

    // Cross-codec conversions: PEM PPM -> QOI -> PNG exact opaque RGB.
    let from_ppm_qoi = root.join("from-ppm.qoi");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&ppm),
            &path_str(&from_ppm_qoi),
        ],
    );
    let from_ppm_png = root.join("from-ppm.png");
    ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&from_ppm_qoi),
            &path_str(&from_ppm_png),
        ],
    );
    assert_eq!(
        ninocut_codec::decode_png(&std::fs::read(&from_ppm_png).unwrap())
            .unwrap()
            .rgba(),
        decoded_png.rgba()
    );

    // PAM RGBA decode preserves straight alpha through CLI convert.
    let pam = root.join("alpha.pam");
    let pam_header = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n";
    let mut pam_bytes = pam_header.to_vec();
    pam_bytes.extend_from_slice(&[10, 20, 30, 128, 200, 100, 50, 0]);
    std::fs::write(&pam, &pam_bytes).unwrap();
    let probed = ok(&session, &["codec", "probe", &path_str(&pam)]);
    assert_eq!(probed["format"], "netpbm");
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_channels"], 4);
    let pam_png = root.join("pam.png");
    ok(
        &session,
        &["codec", "convert", &path_str(&pam), &path_str(&pam_png)],
    );
    let pam_decoded = ninocut_codec::decode_png(&std::fs::read(&pam_png).unwrap()).unwrap();
    assert_eq!(pam_decoded.rgba(), &[10, 20, 30, 128, 200, 100, 50, 0]);

    // codec frames PPM one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&ppm), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "netpbm");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(frames_out.join("frame-000000.png")).unwrap())
            .unwrap();
    assert_eq!(extracted_frame.rgba(), decoded_png.rgba());
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&ppm),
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

    // Kind mismatch, malformed/truncated PPM, and 16-bit maxval typed errors.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.ppm")),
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
            &path_str(&ppm),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    let truncated = root.join("truncated.ppm");
    std::fs::write(&truncated, &ppm_bytes[..ppm_bytes.len() - 1]).unwrap();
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
    let sixteen_bit = root.join("sixteen.pgm");
    let mut pgm16 = b"P5\n1 1\n256\n".to_vec();
    pgm16.extend_from_slice(&[0, 1]);
    std::fs::write(&sixteen_bit, &pgm16).unwrap();
    let bad_pgm_out = root.join("sixteen.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&sixteen_bit),
            &path_str(&bad_pgm_out),
        ],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("maxval") && message.contains("16-bit"), "{failure}");
    assert!(!bad_pgm_out.exists());

    // Asset import for all five Netpbm extensions + engine render.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_ppm_bytes = ninocut_codec::encode_netpbm(&asset_frame).unwrap();
    for (extension, bytes) in [
        ("ppm", asset_ppm_bytes.clone()),
        ("pnm", asset_ppm_bytes.clone()),
    ] {
        let path = root.join(format!("asset.{extension}"));
        std::fs::write(&path, &bytes).unwrap();
        let imported = ok(
            &session,
            &[
                "asset",
                "import",
                &path_str(&path),
                "--id",
                &format!("pic_{extension}"),
                "--filename",
                &format!("pic.{extension}"),
            ],
        );
        assert_eq!(imported["kind"], "image_netpbm");
        assert_eq!(imported["path"], format!("assets/pic.{extension}"));
    }
    let mut pgm_bytes = b"P5\n32 32\n255\n".to_vec();
    pgm_bytes.extend(std::iter::repeat(100u8).take(32 * 32));
    let mut pbm_bytes = b"P4\n32 32\n".to_vec();
    pbm_bytes.extend(std::iter::repeat(0u8).take(32 * 4));
    let mut pam_asset_bytes = b"P7\nWIDTH 32\nHEIGHT 32\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec();
    for _ in 0..32 * 32 {
        pam_asset_bytes.extend_from_slice(&[200, 100, 50, 255]);
    }
    for (extension, bytes) in [
        ("pgm", pgm_bytes),
        ("pbm", pbm_bytes),
        ("pam", pam_asset_bytes),
    ] {
        let path = root.join(format!("asset.{extension}"));
        std::fs::write(&path, &bytes).unwrap();
        let imported = ok(
            &session,
            &[
                "asset",
                "import",
                &path_str(&path),
                "--id",
                &format!("pic_{extension}"),
                "--filename",
                &format!("pic.{extension}"),
            ],
        );
        assert_eq!(imported["kind"], "image_netpbm");
        assert_eq!(imported["path"], format!("assets/pic.{extension}"));
    }
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_ppm",
            "--asset",
            "pic_ppm",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-ppm.png");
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
        "Netpbm image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 0);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "Netpbm asset extensions must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "Netpbm assets must validate cleanly: {diagnostics:?}"
    );
    assert_capability(
        &session,
        "netpbm",
        json!(["pnm", "ppm", "pgm", "pbm", "pam"]),
    );
}
