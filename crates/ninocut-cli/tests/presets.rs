mod common;

use ninocut_core::{Color, NodeId, Vec2};
use ninocut_engine::Project;
use ninocut_render::Frame;
use ninocut_scene::Node;

#[test]
fn project_add_preset_animates_a_node() {
    let session = common::TestSession::new("preset");
    let root = session.root.clone();
    let mut project = Project::new("Preset", 8.0, 8.0).unwrap();
    let id = NodeId::new("box").unwrap();
    let mut rect = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
    rect.material.fill = Some(Color::WHITE);
    project.scene.add_node(rect).unwrap();
    let project_path = root.join("project.json");
    project.save(&project_path).unwrap();

    let add = session.run_session_json(&[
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
    ]);
    assert_eq!(add["ok"], true, "add preset failed: {add}");
    assert_eq!(add["data"]["preset"], "fade-in");
    assert_eq!(add["data"]["channels"], 1);

    let render = |frame: u64, name: &str| {
        let output = root.join(name);
        let run = session.run_session_json(&[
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
        ]);
        assert_eq!(run["ok"], true, "render failed: {run}");
        Frame::load_png(&output).unwrap()
    };
    let start = render(15, "start.png");
    let middle = render(30, "middle.png");
    let start_pixel = start.pixel(4, 4).unwrap();
    let middle_pixel = middle.pixel(4, 4).unwrap();
    assert!(start_pixel[0] < 16, "preset did not start transparent: {start_pixel:?}");
    assert!(middle_pixel[0] > 100, "preset did not animate in: {middle_pixel:?}");

    let duplicate = session.run_session(&[
        "project",
        "add-preset",
        "fade-in",
        "--node",
        "box",
        "--project",
        project_path.to_str().unwrap(),
        "--json",
    ]);
    assert!(!duplicate.status.success());
}
