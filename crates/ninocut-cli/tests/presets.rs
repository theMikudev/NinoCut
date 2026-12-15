use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use ninocut_core::{Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_render::Frame;
use ninocut_scene::Node;

#[test]
fn project_add_preset_animates_a_node() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "ninocut-cli-preset-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let mut project = Project::new("Preset", 8.0, 8.0).unwrap();
    let id = NodeId::new("box").unwrap();
    let mut rect = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::WHITE);
    project.scene.add_node(rect).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let add = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "add-preset",
            "fade-in",
            "--node",
            "box",
            "--start",
            "15",
            "--duration",
            "30",
            "--project",
            project_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("add preset");
    assert!(
        add.status.success(),
        "add preset failed: {}",
        String::from_utf8_lossy(&add.stdout)
    );
    let response: serde_json::Value = serde_json::from_slice(&add.stdout).unwrap();
    assert_eq!(response["data"]["preset"], "fade-in");
    assert_eq!(response["data"]["channels"], 1);

    let render = |frame: u64, name: &str| {
        let output = root.join(name);
        let run = Command::new(env!("CARGO_BIN_EXE_ninocut"))
            .args([
                "render",
                "start",
                project_path.to_str().unwrap(),
                "--output",
                output.to_str().unwrap(),
                "--frame",
                &frame.to_string(),
                "--backend",
                "cpu",
                "--json",
            ])
            .output()
            .expect("render preset");
        assert!(run.status.success());
        Frame::load_png(&output).unwrap()
    };
    let start = render(15, "start.png");
    let middle = render(30, "middle.png");
    let start_pixel = start.pixel(4, 4).unwrap();
    let middle_pixel = middle.pixel(4, 4).unwrap();
    assert!(start_pixel[0] < 16, "preset did not start transparent: {start_pixel:?}");
    assert!(middle_pixel[0] > 100, "preset did not animate in: {middle_pixel:?}");

    let duplicate = Command::new(env!("CARGO_BIN_EXE_ninocut"))
        .args([
            "project",
            "add-preset",
            "fade-in",
            "--node",
            "box",
            "--project",
            project_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("duplicate preset");
    assert!(!duplicate.status.success());
    let _ = std::fs::remove_dir_all(root);
}