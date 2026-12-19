//! M34 CLI integration coverage for track mattes.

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

fn render_png(session: &TestSession, path: &Path) -> ninocut_render::Frame {
    let output_path = path_str(path);
    let data = ok(
        session,
        &[
            "render",
            "start",
            "--output",
            output_path.as_str(),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    assert_eq!(data["format"], "png");
    ninocut_render::Frame::load_png(path).expect("load rendered PNG")
}

#[test]
fn m34_track_matte_cli_capabilities_model_render_validate_and_errors() {
    let session = TestSession::new("m34-track-matte");
    let capabilities_output = session
        .command()
        .args(["capabilities", "--json"])
        .output()
        .expect("run capabilities");
    assert!(capabilities_output.status.success());
    let capabilities = common::json(&capabilities_output);
    let commands = capabilities["data"].as_array().expect("capabilities array");
    let find = |name: &str| {
        commands
            .iter()
            .find(|entry| entry["command"] == name)
            .unwrap_or_else(|| panic!("missing capability {name}"))
    };
    for name in ["node.create", "node.update", "node.query"] {
        assert_eq!(find(name)["implemented"], true, "{name}");
    }
    let has_flag = |command: &Value, long: &str| {
        command["flags"]
            .as_array()
            .expect("capability flags")
            .iter()
            .any(|flag| flag["long"] == long)
    };
    assert!(has_flag(find("node.create"), "track-matte"));
    assert!(has_flag(find("node.create"), "clear-track-matte"));
    assert!(has_flag(find("node.update"), "track-matte"));
    assert!(has_flag(find("node.update"), "clear-track-matte"));
    assert!(has_flag(find("node.query"), "has-track-matte"));

    let created = ok(&session, &["project", "create", "Matte"]);
    assert!(PathBuf::from(created["project"].as_str().unwrap()).is_file());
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
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "matte", "--size", "16,32", "--fill",
            "#ffffff",
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "target", "--size", "32,32", "--fill",
            "#ff0000",
        ],
    );

    // The additive --track-matte flag works on node set (alias of node update).
    let updated = ok(
        &session,
        &["node", "set", "target", "--track-matte", "matte:alpha"],
    );
    assert_eq!(
        updated["node"]["track_matte"],
        json!({"layer": "matte", "mode": "alpha"})
    );

    let shown = ok(&session, &["node", "show", "target"]);
    assert_eq!(
        shown["track_matte"],
        json!({"layer": "matte", "mode": "alpha"})
    );
    assert_eq!(shown["node"]["track_matte"], shown["track_matte"]);
    assert_eq!(shown["bounds"]["track_matte"], shown["track_matte"]);
    let shown_frame = ok(&session, &["node", "show", "target", "--frame", "0"]);
    assert_eq!(shown_frame["effective"]["node"]["track_matte"], shown["track_matte"]);
    assert_eq!(shown_frame["bounds"]["track_matte"], shown["track_matte"]);

    let matched = ok(&session, &["node", "query", "--has-track-matte", "true"]);
    assert_eq!(matched["count"], 1);
    assert_eq!(matched["nodes"][0]["id"], "target");
    assert_eq!(matched["nodes"][0]["has_track_matte"], true);
    assert_eq!(
        matched["nodes"][0]["track_matte"],
        json!({"layer": "matte", "mode": "alpha"})
    );
    assert_eq!(matched["filters"]["has_track_matte"], true);
    let unmatched = ok(&session, &["node", "query", "--has-track-matte", "false"]);
    assert_eq!(unmatched["count"], 1);
    assert_eq!(unmatched["nodes"][0]["id"], "matte");

    ok(&session, &["project", "validate"]);

    let alpha_frame = render_png(&session, &session.root.join("alpha.png"));
    assert_eq!(alpha_frame.pixel(8, 16), Some([255, 0, 0, 255]));
    assert_eq!(alpha_frame.pixel(24, 16), Some([0, 0, 0, 255]));

    // Inverted luma hides the target where the opaque white matte is and reveals
    // it outside, while the matte sibling itself remains rendered normally.
    ok(
        &session,
        &[
            "node",
            "update",
            "target",
            "--track-matte",
            "matte:luma-inverted",
        ],
    );
    let inverted = render_png(&session, &session.root.join("inverted.png"));
    assert_eq!(inverted.pixel(8, 16), Some([255, 255, 255, 255]));
    assert_eq!(inverted.pixel(24, 16), Some([255, 0, 0, 255]));

    // Extra node creation with the flag, then clear it.
    let extra = ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "extra", "--size", "8,8", "--fill",
            "#00ff00", "--track-matte", "matte:luma",
        ],
    );
    assert_eq!(
        extra["node"]["track_matte"],
        json!({"layer": "matte", "mode": "luma"})
    );
    let cleared = ok(&session, &["node", "update", "extra", "--clear-track-matte"]);
    assert!(cleared["node"]["track_matte"].is_null());
    let show_cleared = ok(&session, &["node", "show", "extra"]);
    assert!(show_cleared["track_matte"].is_null());
    assert!(show_cleared["node"]["track_matte"].is_null());
    let cleared_query = ok(&session, &["node", "query", "--has-track-matte", "true"]);
    assert_eq!(cleared_query["count"], 1);
    assert_eq!(cleared_query["nodes"][0]["id"], "target");

    // Error paths stay transactional and typed.
    err(
        &session,
        &[
            "node",
            "update",
            "target",
            "--track-matte",
            "matte",
            "--clear-track-matte",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "update", "target", "--track-matte", "matte:alpha-bogus"],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "update", "target", "--track-matte", "missing"],
        "not_found",
    );
    err(
        &session,
        &["node", "update", "target", "--track-matte", "target"],
        "invalid_state",
    );
    ok(&session, &["node", "create", "--kind", "group", "--id", "grp"]);
    err(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "child", "--parent", "grp",
            "--size", "8,8", "--fill", "#00ff00", "--track-matte", "matte",
        ],
        "invalid_state",
    );
    err(&session, &["node", "show", "child"], "not_found");

    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "a", "--size", "8,8", "--fill",
            "#0000ff",
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "b", "--size", "8,8", "--fill",
            "#0000ff", "--track-matte", "matte",
        ],
    );
    ok(&session, &["node", "update", "a", "--track-matte", "b"]);
    let cycle_error = err(
        &session,
        &["node", "update", "b", "--track-matte", "a"],
        "invalid_state",
    );
    assert!(
        cycle_error["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("track matte cycle"),
        "{cycle_error}"
    );
    let b_after = ok(&session, &["node", "show", "b"]);
    assert_eq!(b_after["node"]["track_matte"]["layer"], "matte");

    ok(&session, &["node", "update", "target", "--clear-track-matte"]);
    ok(&session, &["node", "update", "target", "--track-matte", "matte"]);
    err(&session, &["node", "delete", "matte"], "not_found");
    ok(&session, &["node", "show", "matte"]);
    ok(&session, &["project", "validate"]);
}
