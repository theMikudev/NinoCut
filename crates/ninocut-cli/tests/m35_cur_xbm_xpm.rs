//! M35 CLI integration coverage: CUR, XBM, and XPM codec convert/probe/frames,
//! capabilities, typed errors, and engine still-image assets/render.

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

fn assert_image_capability(session: &TestSession, name: &str, extensions: Value, max_side: u64) {
    let entry = capability(session, name);
    assert_eq!(entry["container_format"], name);
    assert_eq!(entry["kind"], "image");
    assert_eq!(entry["extensions"], extensions);
    assert_eq!(entry["encode"], true);
    assert_eq!(entry["decode"], true);
    assert!(entry["limits"].is_object());
    assert_eq!(entry["limits"]["max_side"], max_side);
    assert_eq!(entry["limits"]["max_input_bytes"], 268_435_456u64);
    assert_eq!(entry["limits"]["max_output_bytes"], 268_435_456u64);
    assert!(entry["notes"].is_string());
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

fn assert_clean_render_and_validation(session: &TestSession, rendered_png: &Path) {
    let warnings = [];
    let _ = warnings;
    assert!(rendered_png.is_file());
    let validated = ok(session, &["project", "validate", "--stats"]);
    assert_eq!(validated["valid"], true, "{validated}");
    let diagnostics = validated["diagnostics"].as_array().unwrap();
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "unsupported_asset_extension"),
        "asset extension must be supported: {diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|entry| entry["code"] == "invalid_asset_content"),
        "asset must validate cleanly: {diagnostics:?}"
    );
}

#[test]
fn codec_cur_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-cur");
    let root = session.root.clone();
    let _project = create_project(&session);
    let width = 7u32;
    let height = 5u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    // PNG -> CUR with explicit hotspot; payload and bytes carry the hotspot.
    let cur = root.join("frame.cur");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&cur),
            "--hotspot",
            "4,3",
        ],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "cur");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    assert_eq!(converted["hotspot"], json!([4, 3]));
    let cur_bytes = std::fs::read(&cur).unwrap();
    assert_eq!(&cur_bytes[0..6], &[0, 0, 2, 0, 1, 0]);
    assert_eq!(u16::from_le_bytes([cur_bytes[10], cur_bytes[11]]), 4);
    assert_eq!(u16::from_le_bytes([cur_bytes[12], cur_bytes[13]]), 3);
    assert_eq!(ninocut_codec::decode_cur(&cur_bytes).unwrap(), frame);

    // Default hotspot is 0,0.
    let default_cur = root.join("default.cur");
    let converted = ok(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&default_cur),
        ],
    );
    assert_eq!(converted["hotspot"], json!([0, 0]));
    let default_bytes = std::fs::read(&default_cur).unwrap();
    assert_eq!(u16::from_le_bytes([default_bytes[10], default_bytes[11]]), 0);
    assert_eq!(u16::from_le_bytes([default_bytes[12], default_bytes[13]]), 0);

    let probed = ok(&session, &["codec", "probe", &path_str(&cur)]);
    assert_eq!(probed["format"], "cur");
    assert_eq!(probed["info"]["container"], "cur");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "cur");

    // CUR -> PNG preserves RGBA exactly.
    let roundtrip = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&cur), &path_str(&roundtrip)],
    );
    assert_eq!(converted["input_format"], "cur");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip, &frame);

    // codec frames CUR one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&cur),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "cur");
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
            &path_str(&cur),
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

    // --hotspot validation and applicability.
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&root.join("bad-hotspot.cur")),
            "--hotspot",
            "7,0",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("hotspot"));
    assert!(!root.join("bad-hotspot.cur").exists());
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&root.join("bad-syntax.cur")),
            "--hotspot",
            "1",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--hotspot must be two decimal coordinates"));
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&png),
            &path_str(&root.join("not-cur.png")),
            "--hotspot",
            "0,0",
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .contains("--hotspot applies only to .cur"));
    assert!(!root.join("not-cur.png").exists());

    // Malformed/truncated CUR fails typed CLI JSON without output.
    let truncated = root.join("truncated.cur");
    std::fs::write(&truncated, &cur_bytes[..cur_bytes.len() - 1]).unwrap();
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
        message.contains("decode") || message.contains("truncated"),
        "{failure}"
    );
    assert!(!bad_out.exists());

    // Asset import + engine render from CUR.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.cur");
    std::fs::write(&asset_path, ninocut_codec::encode_cur(&asset_frame, 2, 2).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_cur",
            "--filename",
            "pic.cur",
        ],
    );
    assert_eq!(imported["kind"], "image_cur");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_cur",
            "--asset",
            "pic_cur",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-cur.png");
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
        "CUR image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    assert_clean_render_and_validation(&session, &rendered_png);

    assert_image_capability(&session, "cur", json!(["cur"]), 256);
    let entry = capability(&session, "cur");
    assert_eq!(entry["limits"]["max_entries"], 256);
}

#[test]
fn codec_xbm_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-xbm");
    let root = session.root.clone();
    let _project = create_project(&session);
    let width = 5u32;
    let height = 3u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let xbm = root.join("frame.xbm");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&xbm)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "xbm");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let xbm_bytes = std::fs::read(&xbm).unwrap();
    let text = String::from_utf8(xbm_bytes.clone()).unwrap();
    assert!(text.starts_with("#define ninocut_width 5\n#define ninocut_height 3\n"));
    assert_eq!(ninocut_codec::decode_xbm(&xbm_bytes).unwrap().rgba().len(), (width * height * 4) as usize);

    let probed = ok(&session, &["codec", "probe", &path_str(&xbm)]);
    assert_eq!(probed["format"], "xbm");
    assert_eq!(probed["info"]["container"], "xbm");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "xbm");
    assert_eq!(probed["info"]["image_bits_per_channel"], 1);
    assert_eq!(probed["info"]["image_color_type"], "blackandwhite_alpha");
    assert_eq!(probed["info"]["image_channels"], 1);

    // XBM decode maps bit 1 -> opaque black and bit 0 -> transparent.
    let roundtrip = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&xbm), &path_str(&roundtrip)],
    );
    assert_eq!(converted["input_format"], "xbm");
    let decoded = ninocut_codec::decode_png(&std::fs::read(&roundtrip).unwrap()).unwrap();
    for (actual, source) in decoded.rgba().chunks_exact(4).zip(frame.rgba().chunks_exact(4)) {
        if source[3] >= 128 {
            assert_eq!(actual, &[0, 0, 0, 255]);
        } else {
            assert_eq!(actual, &[0, 0, 0, 0]);
        }
    }

    // codec frames XBM one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&xbm),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "xbm");
    assert_eq!(extracted["frames"], 1);
    assert!(frames_out.join("frame-000000.png").is_file());
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&xbm),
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

    // Malformed/truncated XBM fails typed CLI JSON without output.
    for (name, bytes) in [
        ("truncated.xbm", b"#define a_width 1\n".to_vec()),
        ("bad.xbm", b"#define a_width 1\n#define a_height 1\nstatic char a_bits[] = { 0x100 };\n".to_vec()),
    ] {
        let path = root.join(name);
        std::fs::write(&path, bytes).unwrap();
        let out = root.join(format!("{name}.png"));
        let failure = err(
            &session,
            &["codec", "convert", &path_str(&path), &path_str(&out)],
            "invalid_argument",
        );
        assert!(
            failure["error"]["message"].as_str().unwrap().to_lowercase().contains("decode"),
            "{failure}"
        );
        assert!(!out.exists());
    }

    // Asset import + engine render from XBM (opaque black after alpha threshold).
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.xbm");
    std::fs::write(&asset_path, ninocut_codec::encode_xbm(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_xbm",
            "--filename",
            "pic.xbm",
        ],
    );
    assert_eq!(imported["kind"], "image_xbm");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_xbm",
            "--asset",
            "pic_xbm",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-xbm.png");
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
        "XBM image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [0, 0, 0], 1);
    assert_clean_render_and_validation(&session, &rendered_png);

    assert_image_capability(&session, "xbm", json!(["xbm"]), 16_384);
    let entry = capability(&session, "xbm");
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864u64);
}

#[test]
fn codec_xpm_convert_probe_frames_errors_assets_and_capabilities() {
    let session = TestSession::new("m35-xpm");
    let root = session.root.clone();
    let _project = create_project(&session);
    let width = 9u32;
    let height = 6u32;
    let frame = varied_frame(width, height, true);
    let png = root.join("source.png");
    std::fs::write(&png, ninocut_codec::encode_png(&frame).unwrap()).unwrap();

    let xpm = root.join("frame.xpm");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&png), &path_str(&xpm)],
    );
    assert_eq!(converted["kind"], "image");
    assert_eq!(converted["input_format"], "png");
    assert_eq!(converted["output_format"], "xpm");
    assert_eq!(converted["width"], width);
    assert_eq!(converted["height"], height);
    let xpm_bytes = std::fs::read(&xpm).unwrap();
    assert!(xpm_bytes.starts_with(b"/* XPM */\nstatic char *ninocut[] = {\n"));
    assert_eq!(ninocut_codec::decode_xpm(&xpm_bytes).unwrap(), frame);

    let probed = ok(&session, &["codec", "probe", &path_str(&xpm)]);
    assert_eq!(probed["format"], "xpm");
    assert_eq!(probed["info"]["container"], "xpm");
    assert_eq!(probed["info"]["width"], width);
    assert_eq!(probed["info"]["height"], height);
    assert_eq!(probed["info"]["frame_count"], 1);
    assert_eq!(probed["info"]["has_video"], true);
    assert_eq!(probed["info"]["has_audio"], false);
    assert_eq!(probed["info"]["video_codec"], "xpm");
    assert_eq!(probed["info"]["image_bits_per_channel"], 8);
    assert_eq!(probed["info"]["image_color_type"], "rgba");
    assert_eq!(probed["info"]["image_channels"], 4);

    // XPM -> PNG preserves RGBA exactly (lossless #rrggbb/#rrggbbaa).
    let roundtrip = root.join("roundtrip.png");
    let converted = ok(
        &session,
        &["codec", "convert", &path_str(&xpm), &path_str(&roundtrip)],
    );
    assert_eq!(converted["input_format"], "xpm");
    assert_eq!(converted["output_format"], "png");
    assert_frame_equal(&roundtrip, &frame);

    // codec frames XPM one-frame input; --audio rejected.
    let frames_out = root.join("frames-out");
    let extracted = ok(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&xpm),
            &path_str(&frames_out),
        ],
    );
    assert_eq!(extracted["format"], "xpm");
    assert_eq!(extracted["frames"], 1);
    assert_frame_equal(&frames_out.join("frame-000000.png"), &frame);
    let failure = err(
        &session,
        &[
            "codec",
            "frames",
            &path_str(&xpm),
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

    // Unsupported named color is typed not_implemented without output.
    let named = root.join("named.xpm");
    std::fs::write(
        &named,
        b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c red\",\n\"a\"\n};\n",
    )
    .unwrap();
    let named_out = root.join("named.png");
    let failure = err(
        &session,
        &["codec", "convert", &path_str(&named), &path_str(&named_out)],
        "not_implemented",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("named color"));
    assert!(!named_out.exists());
    // Malformed/truncated XPM is typed invalid_argument without output.
    let malformed = root.join("malformed.xpm");
    std::fs::write(
        &malformed,
        b"/* XPM */\nstatic char *a[] = {\n\"1 1 1 1\",\n\"a c #fff\",\n\"a\"\n};\n trailing",
    )
    .unwrap();
    let malformed_out = root.join("malformed.png");
    let failure = err(
        &session,
        &[
            "codec",
            "convert",
            &path_str(&malformed),
            &path_str(&malformed_out),
        ],
        "invalid_argument",
    );
    assert!(failure["error"]["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("decode"));
    assert!(!malformed_out.exists());

    // Asset import + engine render from XPM.
    let asset_frame = uniform_frame(32, 32, [200, 100, 50, 255]);
    let asset_path = root.join("asset.xpm");
    std::fs::write(&asset_path, ninocut_codec::encode_xpm(&asset_frame).unwrap()).unwrap();
    let imported = ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&asset_path),
            "--id",
            "pic_xpm",
            "--filename",
            "pic.xpm",
        ],
    );
    assert_eq!(imported["kind"], "image_xpm");
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "photo_xpm",
            "--asset",
            "pic_xpm",
            "--size",
            "8,8",
            "--fit",
            "fill",
        ],
    );
    let rendered_png = root.join("asset-render-xpm.png");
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
        "XPM image asset render must load cleanly: {warnings:?}"
    );
    assert_render_center(&rendered_png, [200, 100, 50], 1);
    assert_clean_render_and_validation(&session, &rendered_png);

    assert_image_capability(&session, "xpm", json!(["xpm"]), 16_384);
    let entry = capability(&session, "xpm");
    assert_eq!(entry["limits"]["max_pixels"], 67_108_864u64);
    assert_eq!(entry["limits"]["max_colors"], 65_536);
}
