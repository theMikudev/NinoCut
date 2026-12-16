mod common;
use ninocut_render::Frame;

fn run_session(session: &common::TestSession, args: &[&str]) -> serde_json::Value {
    let value = session.run_session_json(args);
    assert_eq!(value["ok"], true, "command {args:?} failed: {value}");
    value
}

fn run_stub(session: &common::TestSession, args: &[&str]) -> serde_json::Value {
    let output = session.command().args(args).output().expect("run ninocut");
    assert_eq!(
        output.status.code(),
        Some(10),
        "command {args:?} should report not_implemented: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: serde_json::Value = common::json(&output);
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "not_implemented");
    envelope
}

#[test]
fn an_agent_can_create_render_inspect_fix_and_rerender() {
    let session = common::TestSession::new("recipe");
    let root = session.root.clone();
    let created = run_session(
        &session,
        &["project", "create", "Recipe", "--path", root.to_str().unwrap(), "--json"],
    );
    let project = std::path::PathBuf::from(created["data"]["project"].as_str().unwrap());
    let project_text = project.to_str().unwrap();
    run_session(
        &session,
        &[
            "project", "add-node", "rect", "--id", "box", "--position", "0,0", "--size", "32,32",
            "--fill", "#00ff00", "--project", project_text, "--json",
        ],
    );
    run_session(
        &session,
        &[
            "project", "add-preset", "fade-in", "--node", "box", "--start", "0", "--duration", "30",
            "--project", project_text, "--json",
        ],
    );
    run_session(
        &session,
        &[
            "project", "add-node", "rect", "--id", "dim", "--position", "100,100", "--size", "32,32",
            "--fill", "#00ff00", "--project", project_text, "--json",
        ],
    );

    let first = root.join("first.png");
    run_session(
        &session,
        &[
            "render", "start", project_text, "--output", first.to_str().unwrap(), "--frame", "30",
            "--backend", "cpu", "--json",
        ],
    );
    let first_frame = Frame::load_png(&first).unwrap();
    let before = first_frame.pixel(110, 110).unwrap();
    assert!(before[1] > 100, "recipe rect did not render: {before:?}");

    let evidence = root.join("evidence");
    let inspected = run_session(
        &session,
        &[
            "inspect", "--project", project_text, "--frame", "30", "--evidence",
            evidence.to_str().unwrap(), "--backend", "cpu", "--json",
        ],
    );
    assert!(inspected["data"]["evidence"]["manifest"].is_string());

    let script = root.join("fix.js");
    std::fs::write(
        &script,
        "document.getElementById('dim').style.opacity = '0.25';",
    )
    .unwrap();
    let scripted = run_stub(
        &session,
        &["project", "run-script", script.to_str().unwrap(), "--project", project_text, "--json"],
    );
    assert!(scripted["error"]["message"]
        .as_str()
        .unwrap()
        .contains("JavaScript runtime was removed"));

    run_session(
        &session,
        &[
            "project", "add-preset", "fade-out", "--node", "dim", "--start", "0", "--duration", "60",
            "--project", project_text, "--json",
        ],
    );

    let second = root.join("second.png");
    run_session(
        &session,
        &[
            "render", "start", project_text, "--output", second.to_str().unwrap(), "--frame", "30",
            "--backend", "cpu", "--json",
        ],
    );
    let second_frame = Frame::load_png(&second).unwrap();
    let after = second_frame.pixel(110, 110).unwrap();
    assert!(
        after[1] < before[1],
        "native preset did not dim the render: before {before:?} after {after:?}"
    );
}
