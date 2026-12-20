//! Issue #21 gap 8 CLI coverage: image `--corner-radius` / `--corner-radii`
//! and per-corner flags, capabilities metadata, schema-visible node JSON, and
//! strict-warning render of a rotated rounded image without `clip_approximated`.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use serde_json::Value;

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

fn write_red_png(path: &Path) {
    let frame = ninocut_render::Frame::filled(
        4,
        4,
        ninocut_core::Color::from_srgba8(255, 0, 0, 255),
    )
    .expect("frame");
    frame.save_png(path).expect("write png");
}

fn assert_pixel(rgba: &[u8], width: u32, x: u32, y: u32, expected: [u8; 4], label: &str) {
    let offset = ((y * width + x) * 4) as usize;
    let actual = &rgba[offset..offset + 4];
    for channel in 0..4 {
        assert!(
            actual[channel].abs_diff(expected[channel]) <= 8,
            "{label}: pixel ({x},{y}) expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn cli_image_corner_flags_capabilities_and_render_pixels() {
    let session = TestSession::new("issue21-image-corners");
    let root = session.root.clone();
    let source = root.join("source.png");
    write_red_png(&source);

    let project = ok(&session, &["project", "create", "RoundedImage"]);
    let project_path = project["project"].as_str().expect("project path").to_string();
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "32",
            "--height",
            "32",
            "--background",
            "#000000",
            "--project",
            &project_path,
        ],
    );
    ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&source),
            "--id",
            "photo",
            "--filename",
            "photo.png",
            "--project",
            &project_path,
        ],
    );

    let capabilities = ok(&session, &["capabilities", "node.create"]);
    let entry = capabilities
        .as_array()
        .expect("capabilities array")
        .iter()
        .find(|entry| entry["command"] == "node.create")
        .expect("node.create capability");
    let flags = entry["flags"].as_array().expect("flags array");
    let corner = flags
        .iter()
        .find(|flag| flag["long"] == "corner-radius")
        .expect("corner-radius flag metadata");
    assert!(
        corner["help"]
            .as_str()
            .is_some_and(|help| help.contains("image")),
        "corner-radius help must document image nodes: {corner}"
    );
    assert!(
        corner["aliases"]
            .as_array()
            .is_some_and(|aliases| aliases.iter().any(|alias| alias == "corner-radii")),
        "corner-radius capability must expose corner-radii alias: {corner}"
    );
    assert!(
        flags.iter().any(|flag| flag["long"] == "corner-top-left"),
        "per-corner flags must remain exposed"
    );

    // Corner flags are rejected on unrelated kinds.
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "group",
            "--id",
            "root",
            "--project",
            &project_path,
        ],
    );
    err(
        &session,
        &[
            "node",
            "update",
            "root",
            "--corner-radius",
            "4",
            "--project",
            &project_path,
        ],
        "invalid_argument",
    );

    let created = ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "avatar",
            "--asset",
            "photo",
            "--size",
            "16,16",
            "--fit",
            "fill",
            "--position",
            "8,8,0",
            "--corner-radius",
            "4",
            "--corner-top-left",
            "6",
            "--project",
            &project_path,
        ],
    );
    assert_eq!(created["node"]["corner_radii"]["top_left"], 6.0);
    assert_eq!(created["node"]["corner_radii"]["top_right"], 4.0);
    assert_eq!(created["node"]["corner_radii"]["bottom_right"], 4.0);
    assert_eq!(created["node"]["corner_radii"]["bottom_left"], 4.0);

    // --corner-radii alias behaves like --corner-radius.
    let uniform = ok(
        &session,
        &[
            "node",
            "update",
            "avatar",
            "--corner-radii",
            "5",
            "--project",
            &project_path,
        ],
    );
    for corner_name in ["top_left", "top_right", "bottom_right", "bottom_left"] {
        assert_eq!(uniform["node"]["corner_radii"][corner_name], 5.0);
    }

    let updated = ok(
        &session,
        &[
            "node",
            "update",
            "avatar",
            "--corner-top-left",
            "7",
            "--corner-bottom-right",
            "3",
            "--project",
            &project_path,
        ],
    );
    assert_eq!(updated["node"]["corner_radii"]["top_left"], 7.0);
    assert_eq!(updated["node"]["corner_radii"]["top_right"], 5.0);
    assert_eq!(updated["node"]["corner_radii"]["bottom_right"], 3.0);
    assert_eq!(updated["node"]["corner_radii"]["bottom_left"], 5.0);

    let shown = ok(
        &session,
        &["node", "show", "avatar", "--project", &project_path],
    );
    assert_eq!(shown["node"]["corner_radii"]["top_left"], 7.0);
    assert_eq!(shown["node"]["corner_radii"]["bottom_right"], 3.0);

    // Non-negative validation reaches the scene validator through save.
    err(
        &session,
        &[
            "node",
            "update",
            "avatar",
            "--corner-radius",
            "-1",
            "--project",
            &project_path,
        ],
        "invalid_argument",
    );

    let rendered_png = root.join("rounded.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            &project_path,
            "--output",
            &path_str(&rendered_png),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--strict-warnings",
        ],
    );
    let warnings = rendered["warnings"].as_array().cloned().unwrap_or_default();
    assert!(warnings.is_empty(), "strict render emitted warnings: {warnings:?}");
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (32, 32));
    let rgba = image.rgba();
    assert_pixel(rgba, 32, 8, 8, [0, 0, 0, 255], "rounded top-left outside");
    assert_pixel(rgba, 32, 10, 10, [255, 0, 0, 255], "rounded top-left inside");
    assert_pixel(rgba, 32, 16, 16, [255, 0, 0, 255], "rounded center");
    assert_pixel(rgba, 32, 23, 23, [0, 0, 0, 255], "rounded bottom-right outside");
}

#[test]
fn cli_rotated_group_rounded_image_renders_strict_without_clip_approximated() {
    let session = TestSession::new("issue21-image-corners-rotated");
    let root = session.root.clone();
    let source = root.join("source.png");
    write_red_png(&source);

    let project = ok(&session, &["project", "create", "RotatedRoundedImage"]);
    let project_path = project["project"].as_str().expect("project path").to_string();
    ok(
        &session,
        &[
            "project",
            "update",
            "--width",
            "64",
            "--height",
            "64",
            "--background",
            "#000000",
            "--project",
            &project_path,
        ],
    );
    ok(
        &session,
        &[
            "asset",
            "import",
            &path_str(&source),
            "--id",
            "photo",
            "--filename",
            "photo.png",
            "--project",
            &project_path,
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "group",
            "--id",
            "fan",
            "--position",
            "32,32,0",
            "--rotation",
            "0,0,20",
            "--anchor",
            "0.5,0.5",
            "--anchor-mode",
            "pivot",
            "--project",
            &project_path,
        ],
    );
    ok(
        &session,
        &[
            "node",
            "create",
            "--kind",
            "image",
            "--id",
            "card",
            "--parent",
            "fan",
            "--asset",
            "photo",
            "--size",
            "16,16",
            "--fit",
            "cover",
            "--position",
            "0,0,0",
            "--anchor",
            "0.5,0.5",
            "--anchor-mode",
            "pivot",
            "--corner-radius",
            "4",
            "--project",
            &project_path,
        ],
    );

    let rendered_png = root.join("rotated-rounded.png");
    let rendered = ok(
        &session,
        &[
            "render",
            "start",
            &project_path,
            "--output",
            &path_str(&rendered_png),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--strict-warnings",
        ],
    );
    let warnings = rendered["warnings"].as_array().cloned().unwrap_or_default();
    assert!(
        !warnings
            .iter()
            .any(|warning| warning["code"] == "clip_approximated"),
        "rounded image in rotated group must not emit clip_approximated: {warnings:?}"
    );
    assert!(warnings.is_empty(), "strict render emitted warnings: {warnings:?}");
    let image = ninocut_codec::decode_png(&std::fs::read(&rendered_png).unwrap()).unwrap();
    assert_eq!((image.width(), image.height()), (64, 64));
    assert_pixel(image.rgba(), 64, 32, 32, [255, 0, 0, 255], "rotated center");
}
