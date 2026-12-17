//! M26 user font import/remove coverage: persistent user font directory,
//! loader integration, validation, replacement, removal, override precedence,
//! and capability metadata.

mod common;

use std::path::{Path, PathBuf};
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

fn global_err(session: &TestSession, user_dir: &Path, args: &[&str], code: &str) -> Value {
    let output = global_command(session, user_dir, args);
    let value = parse(&output);
    assert!(
        !output.status.success(),
        "global command unexpectedly succeeded: {args:?}\n{value}"
    );
    assert_eq!(value["ok"], false, "expected failure envelope: {value}");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    value
}

fn session_ok(session: &TestSession, user_dir: &Path, args: &[&str]) -> Value {
    let output = session
        .command()
        .env("NINOCUT_USER_FONTS", user_dir)
        .env_remove("NINOCUT_FONTS")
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

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn bundled_font_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/fonts/NotoSans-Regular.ttf")
}

fn bundled_font_bytes() -> Vec<u8> {
    std::fs::read(bundled_font_path()).expect("read bundled Noto Sans")
}

/// Copy the bundled Noto Sans bytes with the family name record renamed to
/// `Nino Test` so tests can prove user-font loading without relying on the
/// embedded Noto Sans fallback.
fn custom_font_bytes() -> Vec<u8> {
    let mut bytes = bundled_font_bytes();
    let needle: Vec<u8> = "Noto Sans"
        .encode_utf16()
        .flat_map(|unit| unit.to_be_bytes())
        .collect();
    let replacement: Vec<u8> = "Nino Test"
        .encode_utf16()
        .flat_map(|unit| unit.to_be_bytes())
        .collect();
    assert_eq!(needle.len(), replacement.len());
    let mut replaced = 0usize;
    let mut index = 0usize;
    while index + needle.len() <= bytes.len() {
        if bytes[index..index + needle.len()] == needle {
            bytes[index..index + needle.len()].copy_from_slice(&replacement);
            replaced += 1;
            index += needle.len();
        } else {
            index += 1;
        }
    }
    assert!(replaced >= 1, "bundled font name record was not found");
    bytes
}

fn write_source(path: &Path, bytes: &[u8]) -> String {
    std::fs::write(path, bytes).expect("write test source file");
    path_str(path)
}

fn string_array(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("string array")
        .iter()
        .map(|entry| entry.as_str().expect("string entry").to_string())
        .collect()
}

#[test]
fn user_font_import_list_status_measure_render_and_remove() {
    let session = TestSession::new("m26-font-user");
    let user_dir = session.root.join("user-fonts");

    let before = global_ok(&session, &user_dir, &["font", "list"]);
    assert_eq!(before["source"], "system+bundled");
    assert_eq!(before["user_fonts"], path_str(&user_dir));
    assert_eq!(before["user_fonts_count"], 0);
    assert_eq!(before["user_font_faces"], 0);
    assert_eq!(before["user_font_family_count"], 0);
    assert_eq!(string_array(&before["user_font_families"]), Vec::<String>::new());
    assert!(!string_array(&before["sources"]).contains(&path_str(&user_dir)));
    assert!(string_array(&before["families"]).contains(&"Noto Sans".to_string()));

    let custom = custom_font_bytes();
    let source = session.root.join("NinoTest-Regular.ttf");
    let source_text = write_source(&source, &custom);
    let imported = global_ok(
        &session,
        &user_dir,
        &[
            "font",
            "import",
            &source_text,
            "--name",
            "NinoTest-Regular.ttf",
        ],
    );
    let destination = user_dir.join("NinoTest-Regular.ttf");
    assert_eq!(imported["source"], source_text);
    assert_eq!(imported["destination"], path_str(&destination));
    assert_eq!(imported["filename"], "NinoTest-Regular.ttf");
    assert_eq!(imported["replaced"], false);
    assert!(imported["faces"].as_u64().unwrap() >= 1);
    assert_eq!(imported["bytes"], custom.len());
    let imported_families = string_array(&imported["families"]);
    assert!(
        imported_families.contains(&"Nino Test".to_string()),
        "families: {imported_families:?}"
    );
    assert_eq!(imported["family_count"], imported_families.len());
    assert!(destination.is_file());
    assert_eq!(std::fs::read(&destination).unwrap(), custom);
    let entries: Vec<String> = std::fs::read_dir(&user_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["NinoTest-Regular.ttf".to_string()]);

    let listed = global_ok(&session, &user_dir, &["font", "list"]);
    assert_eq!(listed["user_fonts"], path_str(&user_dir));
    assert_eq!(listed["user_fonts_count"], 1);
    assert_eq!(listed["user_font_faces"], imported["faces"]);
    assert_eq!(listed["user_font_family_count"], imported["family_count"]);
    assert!(string_array(&listed["user_font_families"]).contains(&"Nino Test".to_string()));
    assert!(string_array(&listed["sources"]).contains(&path_str(&user_dir)));
    assert!(string_array(&listed["families"]).contains(&"Nino Test".to_string()));

    let status_output = session
        .command()
        .env("NINOCUT_USER_FONTS", &user_dir)
        .env_remove("NINOCUT_FONTS")
        .args(["status", "--json"])
        .output()
        .expect("run status");
    let status_value = parse(&status_output);
    assert!(status_output.status.success(), "{status_value}");
    let fonts = &status_value["data"]["fonts"];
    assert_eq!(fonts["source"], "system+bundled");
    assert_eq!(fonts["user_fonts"], path_str(&user_dir));
    assert_eq!(fonts["user_fonts_count"], 1);
    assert_eq!(fonts["user_font_faces"], imported["faces"]);
    assert!(string_array(&fonts["user_font_families"]).contains(&"Nino Test".to_string()));
    assert!(string_array(&fonts["sources"]).contains(&path_str(&user_dir)));

    let measured = global_ok(
        &session,
        &user_dir,
        &[
            "text",
            "measure",
            "--content",
            "Hello",
            "--font-family",
            "Nino Test",
        ],
    );
    let measure_warnings = measured["warnings"].as_array().expect("warnings");
    assert!(
        !measure_warnings
            .iter()
            .any(|warning| warning["kind"] == "missing_font"),
        "user font should resolve: {measured}"
    );
    assert!(measured["layout"]["width"].as_f64().unwrap() > 0.0);

    session_ok(&session, &user_dir, &["project", "create", "UserFont"]);
    session_ok(
        &session,
        &user_dir,
        &[
            "project", "update", "--width", "96", "--height", "48", "--fps", "30",
        ],
    );
    session_ok(
        &session,
        &user_dir,
        &[
            "node",
            "create",
            "--kind",
            "text",
            "--id",
            "title",
            "--content",
            "Hello",
            "--font-family",
            "Nino Test",
            "--font-size",
            "16",
            "--position",
            "4,4",
            "--box-size",
            "auto",
        ],
    );
    let png = session.root.join("user-font-frame.png");
    let png_text = path_str(&png);
    let rendered = session_ok(
        &session,
        &user_dir,
        &[
            "render",
            "start",
            "--output",
            &png_text,
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert!(png.is_file());
    let render_warnings = rendered["warnings"].as_array().expect("warnings");
    assert!(
        !render_warnings
            .iter()
            .any(|warning| warning["code"] == "missing_font"),
        "user font should resolve during render: {rendered}"
    );

    let removed = global_ok(
        &session,
        &user_dir,
        &["font", "remove", "NinoTest-Regular.ttf"],
    );
    assert_eq!(removed["filename"], "NinoTest-Regular.ttf");
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["path"], path_str(&destination));
    assert!(!destination.exists());
    let after = global_ok(&session, &user_dir, &["font", "list"]);
    assert_eq!(after["user_fonts"], path_str(&user_dir));
    assert_eq!(after["user_fonts_count"], 0);
    assert_eq!(after["user_font_faces"], 0);
    assert_eq!(after["user_font_family_count"], 0);
    assert_eq!(string_array(&after["user_font_families"]), Vec::<String>::new());
    assert!(!string_array(&after["sources"]).contains(&path_str(&user_dir)));
    assert!(!string_array(&after["families"]).contains(&"Nino Test".to_string()));
    global_err(
        &session,
        &user_dir,
        &["font", "remove", "NinoTest-Regular.ttf"],
        "not_found",
    );
}

#[test]
fn font_import_validation_replace_sanitize_and_remove_edges() {
    let session = TestSession::new("m26-font-edges");
    let user_dir = session.root.join("user-fonts");
    let custom = custom_font_bytes();
    let original = bundled_font_bytes();
    let good_source = session.root.join("good.ttf");
    let good_text = write_source(&good_source, &custom);
    let original_source = session.root.join("original.ttf");
    let original_text = write_source(&original_source, &original);

    let bad_source = session.root.join("bad.ttf");
    let bad_text = write_source(&bad_source, b"not a valid font");
    let invalid = global_err(&session, &user_dir, &["font", "import", &bad_text], "invalid_argument");
    assert!(invalid["error"]["message"].as_str().unwrap().contains("not a valid font"));
    assert!(!user_dir.exists(), "invalid import must not create the user font directory");

    let unsupported_source = session.root.join("unsupported.woff");
    let unsupported_text = write_source(&unsupported_source, &custom);
    let unsupported = global_err(
        &session,
        &user_dir,
        &["font", "import", &unsupported_text],
        "invalid_argument",
    );
    let unsupported_message = unsupported["error"]["message"].as_str().unwrap();
    assert!(unsupported_message.contains("unsupported font format"));
    assert!(unsupported_message.contains(".ttf, .otf, .ttc, and .otc"));
    let woff2_source = session.root.join("unsupported.woff2");
    let woff2_text = write_source(&woff2_source, &custom);
    global_err(
        &session,
        &user_dir,
        &["font", "import", &woff2_text],
        "invalid_argument",
    );

    let directory_source = session.root.join("directory.ttf");
    std::fs::create_dir_all(&directory_source).unwrap();
    global_err(
        &session,
        &user_dir,
        &["font", "import", &path_str(&directory_source)],
        "invalid_argument",
    );

    let oversized_source = session.root.join("oversized.ttf");
    let oversized_file = std::fs::File::create(&oversized_source).unwrap();
    oversized_file.set_len(64 * 1024 * 1024 + 1).unwrap();
    drop(oversized_file);
    let oversized = global_err(
        &session,
        &user_dir,
        &["font", "import", &path_str(&oversized_source)],
        "invalid_argument",
    );
    assert!(oversized["error"]["message"].as_str().unwrap().contains("64 MiB"));

    let missing_source = session.root.join("missing.ttf");
    global_err(
        &session,
        &user_dir,
        &["font", "import", &path_str(&missing_source)],
        "not_found",
    );

    for name in [
        "../evil.ttf",
        "sub/evil.ttf",
        "sub\\evil.ttf",
        "bad?.ttf",
        "evil.woff",
        "noext",
        ".hidden.ttf",
    ] {
        global_err(
            &session,
            &user_dir,
            &["font", "import", &good_text, "--name", name],
            "invalid_argument",
        );
    }
    assert!(!session.root.join("evil.ttf").exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let link = session.root.join("link.ttf");
        symlink(&good_source, &link).unwrap();
        let value = global_err(
            &session,
            &user_dir,
            &["font", "import", &path_str(&link)],
            "invalid_argument",
        );
        assert!(value["error"]["message"].as_str().unwrap().contains("symbolic link"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::symlink_file;
        let link = session.root.join("link.ttf");
        if symlink_file(&good_source, &link).is_ok() {
            let value = global_err(
                &session,
                &user_dir,
                &["font", "import", &path_str(&link)],
                "invalid_argument",
            );
            assert!(value["error"]["message"].as_str().unwrap().contains("symbolic link"));
        }
    }

    let fancy_source = session.root.join("Fancy Font (1).TTF");
    let fancy_text = write_source(&fancy_source, &custom);
    let sanitized = global_ok(&session, &user_dir, &["font", "import", &fancy_text]);
    assert_eq!(sanitized["filename"], "Fancy-Font--1.ttf");
    assert!(user_dir.join("Fancy-Font--1.ttf").is_file());
    assert!(string_array(&sanitized["families"]).contains(&"Nino Test".to_string()));

    let first = global_ok(
        &session,
        &user_dir,
        &["font", "import", &good_text, "--name", "dup.ttf"],
    );
    assert_eq!(first["replaced"], false);
    let duplicate = global_err(
        &session,
        &user_dir,
        &["font", "import", &good_text, "--name", "dup.ttf"],
        "invalid_state",
    );
    assert!(duplicate["error"]["message"].as_str().unwrap().contains("--replace"));
    let replaced = global_ok(
        &session,
        &user_dir,
        &[
            "font",
            "import",
            &original_text,
            "--name",
            "dup.ttf",
            "--replace",
        ],
    );
    assert_eq!(replaced["replaced"], true);
    assert_eq!(replaced["bytes"], original.len());
    assert!(string_array(&replaced["families"]).contains(&"Noto Sans".to_string()));
    assert_eq!(std::fs::read(user_dir.join("dup.ttf")).unwrap(), original);

    global_ok(
        &session,
        &user_dir,
        &["font", "import", &good_text, "--name", "NoExtTest.ttf"],
    );
    let no_ext = global_ok(&session, &user_dir, &["font", "remove", "NoExtTest"]);
    assert_eq!(no_ext["filename"], "NoExtTest.ttf");
    assert!(!user_dir.join("NoExtTest.ttf").exists());

    global_ok(
        &session,
        &user_dir,
        &["font", "import", &good_text, "--name", "same.ttf"],
    );
    global_ok(
        &session,
        &user_dir,
        &["font", "import", &good_text, "--name", "same.otf"],
    );
    let ambiguous = global_err(&session, &user_dir, &["font", "remove", "same"], "invalid_argument");
    assert!(ambiguous["error"]["message"].as_str().unwrap().contains("ambiguous"));
    global_ok(&session, &user_dir, &["font", "remove", "same.ttf"]);
    global_ok(&session, &user_dir, &["font", "remove", "same.otf"]);

    global_err(
        &session,
        &user_dir,
        &["font", "remove", "../evil.ttf"],
        "invalid_argument",
    );
    global_err(
        &session,
        &user_dir,
        &["font", "remove", "sub/evil.ttf"],
        "invalid_argument",
    );
    global_err(
        &session,
        &user_dir,
        &["font", "remove", "missing.ttf"],
        "not_found",
    );
    let unsupported_remove = global_err(
        &session,
        &user_dir,
        &["font", "remove", "font.woff"],
        "invalid_argument",
    );
    assert!(unsupported_remove["error"]["message"]
        .as_str()
        .unwrap()
        .contains(".ttf, .otf, .ttc, and .otc"));

    let directory_in_user_dir = user_dir.join("dir.ttf");
    std::fs::create_dir_all(&directory_in_user_dir).unwrap();
    global_err(
        &session,
        &user_dir,
        &["font", "remove", "dir.ttf"],
        "invalid_argument",
    );
}

#[test]
fn fonts_override_excludes_user_fonts_and_capabilities_metadata() {
    let session = TestSession::new("m26-font-override");
    let user_dir = session.root.join("user-fonts");
    let custom = custom_font_bytes();
    let source = session.root.join("custom.ttf");
    let source_text = write_source(&source, &custom);
    global_ok(
        &session,
        &user_dir,
        &["font", "import", &source_text, "--name", "Custom.ttf"],
    );

    let override_dir = session.root.join("override-fonts");
    std::fs::create_dir_all(&override_dir).unwrap();
    let override_source = override_dir.join("OnlyNoto.ttf");
    write_source(&override_source, &bundled_font_bytes());

    let list_output = session
        .command()
        .env("NINOCUT_USER_FONTS", &user_dir)
        .env("NINOCUT_FONTS", &override_dir)
        .args(["font", "list", "--json"])
        .output()
        .expect("run font list with override");
    let list_value = parse(&list_output);
    assert!(list_output.status.success(), "{list_value}");
    let listed = &list_value["data"];
    assert_eq!(listed["source"], "NINOCUT_FONTS");
    assert_eq!(listed["ninocut_fonts"], path_str(&override_dir));
    assert_eq!(listed["user_fonts"], path_str(&user_dir));
    assert_eq!(listed["user_fonts_count"], 0);
    assert_eq!(listed["user_font_faces"], 0);
    assert_eq!(string_array(&listed["user_font_families"]), Vec::<String>::new());
    assert!(string_array(&listed["families"]).contains(&"Noto Sans".to_string()));
    assert!(!string_array(&listed["families"]).contains(&"Nino Test".to_string()));
    assert!(!string_array(&listed["sources"]).contains(&path_str(&user_dir)));

    let status_output = session
        .command()
        .env("NINOCUT_USER_FONTS", &user_dir)
        .env("NINOCUT_FONTS", &override_dir)
        .args(["status", "--json"])
        .output()
        .expect("run status with override");
    let status_value = parse(&status_output);
    assert!(status_output.status.success(), "{status_value}");
    let fonts = &status_value["data"]["fonts"];
    assert_eq!(fonts["source"], "NINOCUT_FONTS");
    assert_eq!(fonts["user_fonts"], path_str(&user_dir));
    assert_eq!(fonts["user_fonts_count"], 0);
    assert_eq!(string_array(&fonts["user_font_families"]), Vec::<String>::new());
    assert!(!string_array(&fonts["sources"]).contains(&path_str(&user_dir)));

    let capabilities = global_ok(&session, &user_dir, &["capabilities"]);
    let entries = capabilities.as_array().expect("capabilities array");
    let find = |name: &str| {
        entries
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    let flag = |entry: &Value, name: &str| -> Value {
        entry["flags"]
            .as_array()
            .expect("flags array")
            .iter()
            .find(|flag| flag["long"] == name || flag["name"] == name)
            .unwrap_or_else(|| panic!("missing flag {name}"))
            .clone()
    };
    for (name, requires_session, mutating) in [
        ("font.list", false, false),
        ("font.import", false, true),
        ("font.remove", false, true),
    ] {
        let entry = find(name);
        assert_eq!(entry["implemented"], true, "{name}");
        assert_eq!(entry["requires_session"], requires_session, "{name}");
        assert_eq!(entry["mutating"], mutating, "{name}");
        assert!(entry["summary"].as_str().is_some_and(|value| !value.is_empty()));
    }
    let import = find("font.import");
    assert_eq!(flag(import, "source")["positional"], true);
    assert_eq!(flag(import, "source")["required"], true);
    assert_eq!(flag(import, "name")["takes_value"], true);
    assert_eq!(flag(import, "name")["required"], false);
    assert_eq!(flag(import, "replace")["takes_value"], false);
    assert!(flag(import, "replace")["aliases"].is_array());
    let remove = find("font.remove");
    assert_eq!(flag(remove, "name")["positional"], true);
    assert_eq!(flag(remove, "name")["required"], true);

    let filtered = global_ok(&session, &user_dir, &["capabilities", "font.import"]);
    let filtered_entries = filtered.as_array().expect("filtered capabilities");
    assert_eq!(filtered_entries.len(), 1);
    assert_eq!(filtered_entries[0]["command"], "font.import");
}