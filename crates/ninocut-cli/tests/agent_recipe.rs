use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_render::Frame;

fn run(args: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut");
    assert!(
        output.status.success(),
        "command {args:?} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("json envelope")
}

fn run_stub(args: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args(args)
        .output()
        .expect("run ninocut");
    assert_eq!(
        output.status.code(),
        Some(10),
        "command {args:?} should report not_implemented: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("json envelope");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"]["code"], "not_implemented");
    envelope
}

#[test]
fn an_agent_can_create_render_inspect_fix_and_rerender() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-recipe-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let session = root.join("session.json");
    let create = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "create",
            "Recipe",
            "--path",
            root.to_str().unwrap(),
            "--json",
        ])
        .env("NINOCUT_SESSION_FILE", &session)
        .output()
        .expect("project create");
    assert!(
        create.status.success(),
        "project create failed: {}",
        String::from_utf8_lossy(&create.stdout)
    );
    let created: serde_json::Value = serde_json::from_slice(&create.stdout).unwrap();
    let project = std::path::PathBuf::from(created["data"]["project"].as_str().unwrap());
    let project_text = project.to_str().unwrap();
    run(&[
        "project", "add-node", "rect", "--id", "box", "--position", "0,0", "--size", "32,32",
        "--fill", "#00ff00", "--project", project_text, "--json",
    ]);
    run(&[
        "project", "add-preset", "fade-in", "--node", "box", "--start", "0", "--duration", "30",
        "--project", project_text, "--json",
    ]);
    run(&[
        "project", "add-node", "rect", "--id", "dim", "--position", "100,100", "--size", "32,32",
        "--fill", "#00ff00", "--project", project_text, "--json",
    ]);

    let first = root.join("first.png");
    run(&[
        "render", "start", project_text, "--output", first.to_str().unwrap(), "--frame", "30",
        "--backend", "cpu", "--json",
    ]);
    let first_frame = Frame::load_png(&first).unwrap();
    let before = first_frame.pixel(110, 110).unwrap();
    assert!(before[1] > 100, "recipe rect did not render: {before:?}");

    let evidence = root.join("evidence");
    let inspected = run(&[
        "inspect", "--project", project_text, "--frame", "30", "--evidence",
        evidence.to_str().unwrap(), "--backend", "cpu", "--json",
    ]);
    assert!(inspected["data"]["evidence"]["manifest"].is_string());

    let script = root.join("fix.js");
    std::fs::write(
        &script,
        "document.getElementById('dim').style.opacity = '0.25';",
    )
    .unwrap();
    let scripted = run_stub(&[
        "project", "run-script", script.to_str().unwrap(), "--project", project_text, "--json",
    ]);
    assert!(
        scripted["error"]["message"]
            .as_str()
            .unwrap()
            .contains("JavaScript runtime was removed")
    );

    // Native animation presets replace script-driven fixes.
    run(&[
        "project", "add-preset", "fade-out", "--node", "dim", "--start", "0", "--duration", "60",
        "--project", project_text, "--json",
    ]);

    let second = root.join("second.png");
    run(&[
        "render", "start", project_text, "--output", second.to_str().unwrap(), "--frame", "30",
        "--backend", "cpu", "--json",
    ]);
    let second_frame = Frame::load_png(&second).unwrap();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&project).unwrap()).unwrap();
    let _ = saved;
    let after = second_frame.pixel(110, 110).unwrap();
    assert!(
        after[1] < before[1],
        "native preset did not dim the render: before {before:?} after {after:?}"
    );
    let _ = std::fs::remove_dir_all(root);
}