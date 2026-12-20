//! Issue #21 gap [7] CLI coverage: text font style flags, capabilities,
//! measure/font metadata, node create/update, rendering, and validation.

mod common;

use std::path::Path;
use std::process::Output;

use common::TestSession;
use serde_json::{json, Value};

fn parse(output: &Output) -> Value {
    common::json(output)
}

fn global_command(session: &TestSession, user_dir: &Path, args: &[&str]) -> Output {
    session
        .command()
        .env("NINOCUT_USER_FONTS", user_dir)
        .env_remove("NINOCUT_FONTS")
        .args(args)
        .arg("--json")
        .output()
        .expect("run global ninocut")
}

fn global_ok(session: &TestSession, user_dir: &Path, args: &[&str]) -> Value {
    let output = global_command(session, user_dir, args);
    let value = parse(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected envelope: {value}");
    value["data"].clone()
}

fn session_ok(session: &TestSession, args: &[&str]) -> Value {
    let output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run session ninocut");
    let value = parse(&output);
    assert!(
        output.status.success(),
        "session command failed: {args:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(value["ok"], true, "unexpected envelope: {value}");
    value["data"].clone()
}

fn session_err(session: &TestSession, args: &[&str], code: &str) -> Value {
    let output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run session ninocut");
    let value = parse(&output);
    assert!(
        !output.status.success(),
        "session command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn icon_font_bytes(family: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/NotoSans-Regular.ttf");
    let mut bytes = std::fs::read(&path).expect("read bundled font");
    let needle: Vec<u8> = "Noto Sans"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let replacement: Vec<u8> = family
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert_eq!(needle.len(), replacement.len());
    let mut replaced = 0usize;
    let mut index = 0usize;
    while index + needle.len() <= bytes.len() {
        if &bytes[index..index + needle.len()] == needle.as_slice() {
            bytes[index..index + needle.len()].copy_from_slice(&replacement);
            replaced += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    assert!(replaced >= 1, "bundled font family name record was not found");
    let table_count = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let mut post_offset = None;
    let mut os2_offset = None;
    for table_index in 0..table_count {
        let record = 12 + table_index * 16;
        let tag = &bytes[record..record + 4];
        let offset = u32::from_be_bytes([
            bytes[record + 8],
            bytes[record + 9],
            bytes[record + 10],
            bytes[record + 11],
        ]) as usize;
        if tag == b"post" {
            post_offset = Some(offset);
        } else if tag == b"OS/2" {
            os2_offset = Some(offset);
        }
    }
    let post = post_offset.expect("post table");
    bytes[post + 4..post + 8].copy_from_slice(&0x000C_0000u32.to_be_bytes());
    if let Some(os2) = os2_offset {
        let selection = u16::from_be_bytes([bytes[os2 + 62], bytes[os2 + 63]]);
        let selection = (selection | 0x0001) & !0x0040;
        bytes[os2 + 62..os2 + 64].copy_from_slice(&selection.to_be_bytes());
    }
    bytes
}

fn capability_flag<'a>(entry: &'a Value, long: &str) -> &'a Value {
    entry["flags"]
        .as_array()
        .expect("flags array")
        .iter()
        .find(|flag| flag["long"] == long)
        .unwrap_or_else(|| panic!("missing flag --{long}: {entry}"))
}

fn assert_font_style_flag(entry: &Value, default: Option<&str>, label: &str) {
    let flag = capability_flag(entry, "font-style");
    assert_eq!(flag["takes_value"], true, "{label}");
    assert_eq!(
        flag["possible_values"],
        json!(["normal", "italic", "oblique"]),
        "{label}"
    );
    match default {
        Some(value) => assert_eq!(flag["default"], value, "{label}"),
        None => assert!(flag["default"].is_null(), "{label}"),
    }
}

fn has_missing_font(measured: &Value) -> bool {
    measured["warnings"]
        .as_array()
        .is_some_and(|warnings| warnings.iter().any(|warning| warning["kind"] == "missing_font"))
}

fn render_png(session: &TestSession, project: &str, name: &str) -> ninocut_render::Frame {
    let png = session.root.join(name);
    let png_text = png.to_string_lossy().into_owned();
    let rendered = session_ok(
        session,
        &[
            "render",
            "start",
            project,
            "--output",
            &png_text,
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(rendered["format"], "png");
    assert!(
        rendered["warnings"]
            .as_array()
            .is_some_and(|warnings| warnings.is_empty()),
        "unexpected render warnings: {rendered}"
    );
    ninocut_render::Frame::load_png(&png).expect("decode rendered PNG")
}

#[test]
fn text_measure_capabilities_and_font_metadata_expose_style() {
    let session = TestSession::new("issue21-italic-measure");
    let user_dir = session.root.join("user-fonts");

    let capabilities = global_ok(&session, &user_dir, &["capabilities"]);
    let commands = capabilities.as_array().expect("capabilities array");
    for (name, default) in [
        ("text.measure", Some("normal")),
        ("node.create", None),
        ("node.update", None),
    ] {
        let entry = commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"));
        assert_font_style_flag(entry, default, name);
    }

    let default = global_ok(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Slanted",
            "--font-family",
            "Noto Sans",
        ],
    );
    assert_eq!(default["font_style"], "normal");
    assert!(!has_missing_font(&default));

    let italic = global_ok(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Slanted",
            "--font-family",
            "Noto Sans",
            "--font-style",
            "italic",
        ],
    );
    assert_eq!(italic["font_style"], "italic");
    assert!(!has_missing_font(&italic));
    assert!(italic["layout"]["width"].as_f64().unwrap() > 0.0);

    let oblique = global_ok(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Slanted",
            "--font-family",
            "Noto Sans",
            "--font-style",
            "oblique",
        ],
    );
    assert_eq!(oblique["font_style"], "oblique");
    assert!(!has_missing_font(&oblique));

    let alias = global_ok(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Slanted",
            "--font-family",
            "Noto Sans Italic",
        ],
    );
    assert_eq!(alias["font_style"], "normal");
    assert!(
        !has_missing_font(&alias),
        "Italic suffix alias must resolve base family without missing_font: {alias}"
    );
    assert!(alias["layout"]["width"].as_f64().unwrap() > 0.0);

    let output = global_command(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Slanted",
            "--font-style",
            "slanted",
        ],
    );
    let value = parse(&output);
    assert!(!output.status.success(), "invalid style must fail: {value}");
    assert_eq!(value["error"]["code"], "invalid_argument");

    let source = session.root.join("NinoTest-Italic.ttf");
    std::fs::write(&source, icon_font_bytes("Nino Test")).expect("write italic test font");
    let source_text = source.to_string_lossy().into_owned();
    let imported = global_ok(
        &session,
        &user_dir,
        &[
            "font",
            "import",
            &source_text,
            "--name",
            "NinoTest-Italic.ttf",
        ],
    );
    assert_eq!(imported["filename"], "NinoTest-Italic.ttf");

    let listed = global_ok(&session, &user_dir, &["font", "list", "--contains", "Nino Test"]);
    let families: Vec<&str> = listed["families"]
        .as_array()
        .expect("families")
        .iter()
        .map(|value| value.as_str().expect("family"))
        .collect();
    assert!(families.contains(&"Nino Test"), "{families:?}");
    let faces = listed["faces"].as_array().expect("faces metadata");
    assert!(
        faces.iter().any(|face| face["family"] == "Nino Test"
            && face["style"] == "italic"
            && face["weight"] == 400),
        "italic-only imported face metadata missing: {faces:?}"
    );

    for args in [
        vec![
            "text", "measure", "--content", "Imported", "--font-family", "Nino Test",
            "--font-style", "italic",
        ],
        vec![
            "text", "measure", "--content", "Imported", "--font-family", "Nino Test Italic",
        ],
        vec![
            "text", "measure", "--content", "Imported", "--font-family", "Nino Test",
        ],
    ] {
        let measured = global_ok(&session, &user_dir, &args);
        assert!(
            !has_missing_font(&measured),
            "italic-only imported family must resolve for {args:?}: {measured}"
        );
        assert!(measured["layout"]["width"].as_f64().unwrap() > 0.0);
    }
}

#[test]
fn node_create_update_render_validate_and_capabilities_cover_font_style() {
    let session = TestSession::new("issue21-italic-cli");
    let user_dir = session.root.join("user-fonts");
    let listed = global_ok(&session, &user_dir, &["font", "list"]);
    let faces = listed["faces"].as_array().expect("faces metadata");
    let mut slanted_family = None;
    for slanted in faces.iter().filter(|face| face["style"] != "normal") {
        let family = slanted["family"].as_str().unwrap_or_default();
        if faces
            .iter()
            .any(|face| face["family"] == family && face["style"] == "normal")
        {
            slanted_family = Some(family.to_string());
            break;
        }
    }
    let family = slanted_family.unwrap_or_else(|| "Noto Sans".to_string());

    let created_project = session_ok(&session, &["project", "create", "Italic"]);
    let project = created_project["project"]
        .as_str()
        .expect("project path")
        .to_string();
    session_ok(
        &session,
        &[
            "project",
            "update",
            "--project",
            &project,
            "--width",
            "360",
            "--height",
            "96",
            "--background",
            "#000000",
        ],
    );

    let created = session_ok(
        &session,
        &[
            "node",
            "create",
            "--project",
            &project,
            "--kind",
            "text",
            "--id",
            "title",
            "--content",
            "Italic",
            "--font-family",
            &family,
            "--font-size",
            "56",
            "--font-weight",
            "400",
            "--font-style",
            "italic",
            "--text-color",
            "#ffffff",
            "--max-width",
            "340",
            "--position",
            "10,4",
        ],
    );
    assert_eq!(created["node"]["style"]["font_style"], "italic");

    for args in [
        vec![
            "node", "create", "--project", project.as_str(), "--kind", "text", "--id",
            "bad-create", "--font-style", "slanted",
        ],
        vec![
            "node", "update", "title", "--project", project.as_str(), "--font-style", "slanted",
        ],
    ] {
        session_err(&session, &args, "invalid_argument");
    }

    let stored: Value =
        serde_json::from_slice(&std::fs::read(&project).expect("read project.json"))
            .expect("project JSON");
    assert_eq!(
        stored["scene"]["nodes"]["title"]["style"]["font_style"],
        "italic"
    );
    let validated = session_ok(&session, &["project", "validate", "--project", &project]);
    assert_eq!(validated["valid"], true, "{validated}");

    let italic_frame = render_png(&session, &project, "italic.png");
    let updated_normal = session_ok(
        &session,
        &[
            "node", "update", "title", "--project", &project, "--font-style", "normal",
        ],
    );
    assert!(
        updated_normal["node"]["style"].get("font_style").is_none(),
        "normal font style must be omitted from serialized node JSON: {updated_normal}"
    );
    let normal_frame = render_png(&session, &project, "normal.png");
    if family != "Noto Sans" {
        assert_ne!(
            italic_frame.pixels(),
            normal_frame.pixels(),
            "italic and normal renders must differ for slanted system family {family:?}"
        );
    }
    let validated = session_ok(&session, &["project", "validate", "--project", &project]);
    assert_eq!(validated["valid"], true, "{validated}");

    let updated_oblique = session_ok(
        &session,
        &[
            "node", "update", "title", "--project", &project, "--font-style", "oblique",
        ],
    );
    assert_eq!(updated_oblique["node"]["style"]["font_style"], "oblique");
    let _oblique_frame = render_png(&session, &project, "oblique.png");
}
