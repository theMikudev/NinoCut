//! M35 CLI integration coverage: HEIF/HEIC still images, codec
//! convert/probe/frames, capabilities, typed errors, and engine still-image
//! assets/render for .heic and .heif.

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
    assert!(entry["notes"].is_string());
}

fn gradient_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = (70 + (x * 60) / width.max(1)).min(255) as u8;
            let g = (60 + (y * 60) / height.max(1)).min(255) as u8;
            let b = (110 + ((x + y) * 40) / (width + height).max(2)).min(255) as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    ninocut_codec::Frame::new(width, height, rgba).unwrap()
}

fn gradient_alpha_frame(width: u32, height: u32) -> ninocut_codec::Frame {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let alpha = 60u8 + ((x + y) * 140 / (width + height).max(2)) as u8;
            rgba.extend_from_slice(&[30, 140, 210, alpha.min(230)]);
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

#[test]
fn codec_heif_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-heif");
    let root = session.root.clone();
    let _project = create_project(&session);

    let width = 16u32;
    let height = 12u32;
    let frame = uniform_frame(width, height, [30, 140, 210, 255]);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let heic = root.join("frame.heic");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&heic)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "heif");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert_eq!(converted["quality"], 80);
    assert!(converted["bytes"].as_u64().unwrap() > 0);
    let heic_bytes = std::fs::read(&heic).unwrap();
    assert_eq!(&heic_bytes[4..8], b"ftyp");
    assert_eq!(&heic_bytes[8..12], b"heic");
    assert!(heic_bytes.windows(4).any(|window| window == b"hvcC"));
    assert!(heic_bytes.windows(4).any(|window| window == b"hvc1"));
    assert!(heic_bytes.windows(4).any(|window| window == b"colr"));
    assert!(heic_bytes.windows(4).any(|window| window == b"nclx"));
    assert!(heic_bytes
        .windows(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha".len())
        .all(|window| window != b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha"));

    let probed = ok(&session, &["codec", "probe", &path_str(&heic)]);
    assert_eq!(probed["format"], "heif");
    assert_eq!(probed["info"]["container"], "heif");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "heif");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["video_pixel_format"], "yuv420p");

    let roundtrip_png = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&heic), &path_str(&roundtrip_png)],
    );
    assert_eq!(converted["input_format"], "heif");
    assert_eq!(converted["output_format"], "png");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let decoded_png =
        ninocut_codec::decode_png(&std::fs::read(&roundtrip_png).unwrap()).unwrap();
    assert_eq!((decoded_png.width(), decoded_png.height()), (width, height));
    for (index, (&actual, &expected)) in decoded_png.rgba().iter().zip(frame.rgba()).enumerate() {
        assert!(
            actual.abs_diff(expected) <= 24,
            "roundtrip byte {index}: got {actual}, expected {expected}"
        );
    }
    assert!(decoded_png.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));

    // Deterministic conversion with quality and the .heif extension target.
    let gradient = gradient_frame(24, 16);
    let gradient_png = root.join("gradient.png");
    std::fs::write(&gradient_png, ninocut_codec::encode_png(&gradient).unwrap()).unwrap();
    let first = root.join("quality-a.heic");
    let second = root.join("quality-b.heic");
    for destination in [&first, &second] {
        let converted = ok(
            &session,
            &[
                "codec",
                "convert",
                &path_str(&gradient_png),
                &path_str(destination),
                "--quality",
                "90",
            ],
        );
        assert_eq!(converted["quality"], 90);
    }
    let first_bytes = std::fs::read(&first).unwrap();
    assert_eq!(first_bytes, std::fs::read(&second).unwrap());
    let heif_target = root.join("gradient.heif");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&gradient_png),
            &path_str(&heif_target),
            "--quality",
            "75",
        ],
    );
    assert_eq!(converted["output_format"], "heif");
    assert_eq!(converted["quality"], 75);
    let probed_heif = ok(&session, &["codec", "probe", &path_str(&heif_target)]);
    assert_eq!(probed_heif["format"], "heif");
    assert_eq!(probed_heif["info"]["width"], 24);
    assert_eq!(probed_heif["info"]["height"], 16);

    // codec frames HEIC one-frame input.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &["codec", "frames", &path_str(&heic), &path_str(&frames_out)],
    );
    assert_eq!(extracted["format"], "heif");
    assert_eq!(extracted["frames"], 1);
    assert_eq!(extracted["width"], width);
    assert_eq!(extracted["height"], height);
    assert!(extracted["audio"].is_null());
    let frame_png = frames_out.join("frame-000000.png");
    assert!(frame_png.is_file());
    let extracted_frame =
        ninocut_codec::decode_png(&std::fs::read(&frame_png).unwrap()).unwrap();
    assert_eq!(
        (extracted_frame.width(), extracted_frame.height()),
        (width, height)
    );
    let output = session_output(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&heic),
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

    // Audio/image kind mismatches are typed invalid_argument errors.
    let wav = root.join("tone.wav");
    let audio = ninocut_codec::AudioBuffer::new(8_000, 1, vec![0; 800]).unwrap();
    std::fs::write(&wav, ninocut_codec::encode_wav_pcm16(&audio).unwrap()).unwrap();
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&wav),
            &path_str(&root.join("audio.heic")),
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
            &path_str(&heic),
            &path_str(&root.join("image.wav")),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("kind mismatch"));
    assert!(!root.join("audio.heic").exists());
    assert!(!root.join("image.wav").exists());

    // Non-opaque alpha is rejected honestly (native HEVC encoder is opaque).
    let alpha_png = root.join("alpha.png");
    let alpha_frame = gradient_alpha_frame(width, height);
    std::fs::write(&alpha_png, ninocut_codec::encode_png(&alpha_frame).unwrap()).unwrap();
    let alpha_heic = root.join("alpha.heic");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&alpha_png), &path_str(&alpha_heic)],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("alpha"), "{failure}");
    assert!(!alpha_heic.exists());

    // Invalid quality and malformed/truncated/animated inputs fail typed without output.
    let bad_quality = root.join("bad-quality.heic");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&bad_quality),
            "--quality",
            "0",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("quality"));
    assert!(!bad_quality.exists());

    let truncated = root.join("truncated.heic");
    std::fs::write(&truncated, &heic_bytes[..heic_bytes.len() - 1]).unwrap();
    let bad_out = root.join("truncated.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&truncated), &path_str(&bad_out)],
        "invalid_argument",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("decode") || message.contains("truncated"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    let avis = root.join("avis.heic");
    let mut avis_bytes = heic_bytes.clone();
    let mif1 = avis_bytes
        .windows(4)
        .position(|window| window == b"mif1")
        .expect("mif1 compatible brand");
    avis_bytes[mif1..mif1 + 4].copy_from_slice(b"avis");
    std::fs::write(&avis, avis_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&avis), &path_str(&root.join("avis.png"))],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(
        message.contains("unsupported") || message.contains("not supported"),
        "{failure}"
    );
    assert!(!root.join("avis.png").exists());

    let grid = root.join("grid.heic");
    let mut grid_bytes = heic_bytes.clone();
    let hvc1 = grid_bytes
        .windows(4)
        .position(|window| window == b"hvc1")
        .expect("hvc1 item type");
    grid_bytes[hvc1..hvc1 + 4].copy_from_slice(b"grid");
    std::fs::write(&grid, grid_bytes).unwrap();
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&grid), &path_str(&root.join("grid.png"))],
        "not_implemented",
    );
    let message = failure["error"]["message"].as_str().unwrap().to_lowercase();
    assert!(message.contains("grid"), "{failure}");
    assert!(!root.join("grid.png").exists());

    // Asset import + engine image rendering from HEIC and HEIF.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_heic_bytes = ninocut_codec::encode_heif(&asset_frame, 90).unwrap();
    let asset_heic = root.join("asset.heic");
    std::fs::write(&asset_heic, &asset_heic_bytes).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_heic),
            "--id",
            "pic_heic",
            "--filename",
            "pic.heic",
        ],
    );
    assert_eq!(imported["kind"], "image_heic");
    assert_eq!(imported["path"], "assets/pic.heic");
    let asset_heif = root.join("asset.heif");
    std::fs::write(&asset_heif, &asset_heic_bytes).unwrap();
    let imported_heif = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_heif),
            "--id",
            "pic_heif",
            "--filename",
            "pic.heif",
        ],
    );
    assert_eq!(imported_heif["kind"], "image_heif");
    assert_eq!(imported_heif["path"], "assets/pic.heif");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_heic",
            "--asset",
            "pic_heic",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-heic.png");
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
        "HEIC/HEIF image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 16);
    let validated = ok(&session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "HEIC/HEIF asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "HEIC/HEIF assets must validate cleanly: {diagnostics:?}"
    );
    assert_capability(&session, "heif", json!(["heic", "heif"]));
}
