//! M34 adjustment-layer CLI coverage: create/update/show/query/validate/render.

mod common;

use common::TestSession;
use ninocut_render::Frame;
use serde_json::Value;

fn session_output(session: &TestSession, args: &[&str]) -> std::process::Output {
    session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut")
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

fn global(session: &TestSession, args: &[&str]) -> Value {
    let output = session.command().args(args).output().expect("run ninocut");
    let value = common::json(&output);
    assert!(
        output.status.success(),
        "global command failed: {args:?}\nstdout: {}\nstderr: {}",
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

fn render_cpu(session: &TestSession, name: &str) -> Frame {
    let output = session.root.join(name);
    ok(
        session,
        &[
            "render",
            "start",
            "--output",
            output.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
        ],
    );
    Frame::load_png(&output).expect("rendered PNG decodes")
}

#[test]
fn adjustment_layer_cli_create_update_query_validate_and_render() {
    let session = TestSession::new("m34-adjust");
    ok(&session, &["project", "create", "Adjustment"]);
    ok(
        &session,
        &[
            "project", "update", "--width", "32", "--height", "16", "--fps", "30",
            "--background", "#000000",
        ],
    );

    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "lower", "--size", "32,8",
            "--fill", "#ff0000",
        ],
    );
    let created = ok(
        &session,
        &["node", "create", "--kind", "group", "--id", "grade", "--adjustment"],
    );
    assert_eq!(created["id"], "grade");
    assert_eq!(created["node"]["kind"], "group");
    assert_eq!(created["node"]["adjustment"], true);
    ok(
        &session,
        &[
            "node", "effect", "add", "grade", "--type", "color_adjust", "--brightness", "0.5",
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "upper", "--size", "32,8",
            "--fill", "#00ff00", "--position", "0,8",
        ],
    );

    let shown = ok(&session, &["node", "show", "grade"]);
    assert_eq!(shown["node"]["adjustment"], true);
    assert_eq!(shown["adjustment"], true);
    let shown_sampled = ok(&session, &["node", "show", "grade", "--frame", "0"]);
    assert_eq!(shown_sampled["effective"]["adjustment"], true);
    let plain_shown = ok(&session, &["node", "show", "lower"]);
    assert!(plain_shown["node"].get("adjustment").is_none());
    assert!(plain_shown.get("adjustment").is_none());

    let query = ok(&session, &["node", "query", "--name-contains", "grade"]);
    assert_eq!(query["count"], 1);
    assert_eq!(query["nodes"][0]["adjustment"], true);
    let plain_query = ok(&session, &["node", "query", "--name-contains", "lower"]);
    assert_eq!(plain_query["count"], 1);
    assert!(plain_query["nodes"][0].get("adjustment").is_none());

    let bounds = ok(&session, &["node", "bounds", "grade"]);
    assert_eq!(bounds["adjustment"], true);
    let plain_bounds = ok(&session, &["node", "bounds", "lower"]);
    assert!(plain_bounds.get("adjustment").is_none());

    let evaluated = ok(&session, &["animation", "evaluate", "grade", "--frame", "0"]);
    assert_eq!(evaluated["adjustment"], true);
    let plain_evaluated = ok(&session, &["animation", "evaluate", "lower", "--frame", "0"]);
    assert!(plain_evaluated.get("adjustment").is_none());

    let validation = ok(&session, &["project", "validate"]);
    assert_eq!(validation["valid"], true);

    let frame = render_cpu(&session, "adjusted.png");
    let lower = frame.pixel(16, 4).unwrap();
    assert!(
        (180..=196).contains(&lower[0]),
        "adjusted lower should be dimmed red: {lower:?}"
    );
    assert_eq!(lower[1], 0);
    assert_eq!(lower[2], 0);
    assert_eq!(lower[3], 255);
    assert_eq!(frame.pixel(16, 12), Some([0, 255, 0, 255]));

    // Explicit false clears the adjustment layer without changing the node.
    let cleared = ok(
        &session,
        &["node", "update", "grade", "--adjustment", "false"],
    );
    assert_eq!(cleared["node"]["kind"], "group");
    assert!(cleared["node"].get("adjustment").is_none());
    let cleared_show = ok(&session, &["node", "show", "grade"]);
    assert!(cleared_show.get("adjustment").is_none());
    let plain_frame = render_cpu(&session, "plain.png");
    assert_eq!(plain_frame.pixel(16, 4), Some([255, 0, 0, 255]));
    assert_eq!(plain_frame.pixel(16, 12), Some([0, 255, 0, 255]));

    let restored = ok(
        &session,
        &["node", "update", "grade", "--adjustment", "true"],
    );
    assert_eq!(restored["node"]["adjustment"], true);

    // Validation and flag restrictions.
    err(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "bad", "--size", "4,4",
            "--adjustment", "true",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "bad2", "--size", "4,4",
            "--adjustment",
        ],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "update", "lower", "--adjustment", "true"],
        "invalid_argument",
    );
    err(
        &session,
        &["node", "create", "--kind", "group", "--id", "child", "--parent", "grade"],
        "invalid_argument",
    );
    ok(
        &session,
        &["node", "create", "--kind", "group", "--id", "with-child"],
    );
    ok(
        &session,
        &[
            "node", "create", "--kind", "rect", "--id", "kid", "--parent", "with-child",
            "--size", "4,4",
        ],
    );
    err(
        &session,
        &["node", "update", "with-child", "--adjustment", "true"],
        "invalid_argument",
    );

    let caps = global(&session, &["capabilities", "--json", "node.update"]);
    let flags = caps[0]["flags"].as_array().expect("flags");
    let adjustment = flags
        .iter()
        .find(|flag| flag["long"] == "adjustment")
        .expect("node.update --adjustment metadata");
    assert_eq!(adjustment["takes_value"], true);
    assert!(adjustment["help"]
        .as_str()
        .is_some_and(|help| help.contains("adjustment")));
    let create_caps = global(&session, &["capabilities", "--json", "node.create"]);
    assert!(create_caps[0]["flags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|flag| flag["long"] == "adjustment"));
}
