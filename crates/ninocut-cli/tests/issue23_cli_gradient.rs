mod common;

use common::TestSession;

fn ok(session: &TestSession, args: &[&str]) -> serde_json::Value {
    let output = session
        .command()
        .args(args)
        .arg("--session-id")
        .arg(&session.id)
        .arg("--json")
        .output()
        .expect("run ninocut");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
        panic!(
            "invalid json {e}: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert!(output.status.success(), "failed {args:?}: {value}");
    assert_eq!(value["ok"], true, "{value}");
    value["data"].clone()
}

#[test]
fn probe_cli_project_gradient_render() {
    let session = TestSession::new("issue23-cli");
    let created = ok(&session, &["project", "create", "Grad"]);
    let project = created["project"].as_str().unwrap().to_string();
    ok(
        &session,
        &[
            "project", "update", "--project", &project, "--width", "96", "--height", "96",
        ],
    );
    ok(
        &session,
        &[
            "node", "create", "--project", &project, "--kind", "ellipse", "--id", "blob",
            "--size", "64,64", "--position", "16,16", "--fill", "#2e6bff",
        ],
    );
    let updated = ok(
        &session,
        &[
            "node", "update", "blob", "--project", &project,
            "--fill-gradient-kind", "radial", "--fill-gradient-shape", "ellipse",
            "--fill-gradient-center", "32,32",
            "--fill-gradient-stop", "#2e6bff@0",
            "--fill-gradient-stop", "#2e6bff00@1",
        ],
    );
    eprintln!("saved gradient = {}", updated["node"]["material"]["fill_gradient"]);
    let png = session.root.join("out.png");
    let png_text = png.to_string_lossy().into_owned();
    let rendered = ok(
        &session,
        &[
            "render", "start", "--project", &project, "--output", &png_text, "--frame", "0",
            "--backend", "cpu",
        ],
    );
    eprintln!("render data = {rendered}");
    let frame = ninocut_render::Frame::load_png(&png).expect("load png");
    let center = frame.pixel(48, 48).unwrap();
    let right = frame.pixel(78, 48).unwrap();
    let edge = frame.pixel(80, 48).unwrap();
    let mut row = String::new();
    for x in 14..=82 {
        row.push_str(&format!("{x}:{:?} ", frame.pixel(x, 48).unwrap()));
    }
    eprintln!("cli row48: {row}");
    eprintln!("cli center={center:?} right={right:?} edge={edge:?}");
    assert!(center[3] >= 245, "center alpha {center:?}");
    assert!(right[3] <= 120, "outer alpha should fade: {right:?}");
}
