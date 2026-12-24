//! M37 P0 visual feedback API coverage for inspect --feedback.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_core::{AssetId, Color, NodeId, PrecompId, Vec2, Vec3};
use ninocut_scene::{
    Node, NodeKind, PrecompDefinition, Scene, TextBoxSize, TextStyle, TrackMatte,
};
use serde_json::Value;

fn scene_path(session: &TestSession, name: &str, scene: &Scene) -> PathBuf {
    let path = session.root.join(name);
    std::fs::write(&path, scene.to_json_pretty().expect("serialize scene")).expect("write scene");
    path
}

fn text_node(
    id: &str,
    content: &str,
    position: (f32, f32),
    font_size: f32,
    fixed: Option<(f32, f32)>,
) -> Node {
    let style = TextStyle {
        font_family: "Noto Sans".to_string(),
        font_size,
        ..TextStyle::default()
    };
    let mut node = Node::new(
        NodeId::new(id).expect("node id"),
        NodeKind::Text {
            content: content.to_string(),
            style,
            box_size: fixed.map(|(width, height)| TextBoxSize::Fixed(Vec2::new(width, height))),
        },
    );
    node.transform.position = Vec3::new(position.0, position.1, 0.0);
    node
}

fn rect_node(id: &str, position: (f32, f32), size: (f32, f32)) -> Node {
    let mut node = Node::rect(NodeId::new(id).expect("node id"), Vec2::new(size.0, size.1));
    node.transform.position = Vec3::new(position.0, position.1, 0.0);
    node.material.fill = Some(Color::WHITE);
    node
}

fn inspect_command(session: &TestSession, project: &Path, extra: &[&str], json: bool) -> Output {
    let mut command = session.command();
    command
        .args(["inspect", "--project", project.to_str().expect("project path")])
        .args(["--frame", "0", "--feedback", "--backend", "cpu"])
        .args(extra)
        .arg("--session-id")
        .arg(&session.id);
    if json {
        command.arg("--json");
    }
    command.output().expect("run inspect")
}

fn ok_data(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "command failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr noise: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("single JSON envelope");
    assert_eq!(value["schema"], "ninocut.cli/v1");
    assert_eq!(value["ok"], true, "failure envelope: {value}");
    assert_eq!(value["command"], "inspect");
    value["data"].clone()
}

fn error_envelope(output: &Output) -> Value {
    assert!(!output.status.success(), "command unexpectedly succeeded");
    let value: Value = serde_json::from_slice(&output.stdout).expect("single error JSON envelope");
    assert_eq!(value["schema"], "ninocut.cli/v1");
    assert_eq!(value["ok"], false, "expected error envelope: {value}");
    assert!(value.get("data").is_none());
    value
}

fn find_issue<'a>(feedback: &'a Value, code: &str, node: &str) -> &'a Value {
    feedback["issues"]
        .as_array()
        .expect("issues array")
        .iter()
        .find(|issue| issue["code"] == code && issue["node"] == node)
        .unwrap_or_else(|| panic!("missing issue {code} for {node} in {feedback}"))
}

fn find_object<'a>(feedback: &'a Value, node: &str) -> &'a Value {
    feedback["objects"]
        .as_array()
        .expect("objects array")
        .iter()
        .find(|object| object["node"] == node)
        .unwrap_or_else(|| panic!("missing object {node}"))
}

fn actions(issue: &Value) -> Vec<String> {
    issue["suggested_actions"]
        .as_array()
        .expect("suggested_actions")
        .iter()
        .map(|action| action.as_str().expect("action string").to_string())
        .collect()
}

fn canonical_display(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = text.strip_prefix("\\\\?\\") {
            return rest.to_string();
        }
    }
    text
}

fn assert_rect_near(rect: &Value, expected: [f64; 4]) {
    let actual = [
        rect["x"].as_f64().expect("x"),
        rect["y"].as_f64().expect("y"),
        rect["width"].as_f64().expect("width"),
        rect["height"].as_f64().expect("height"),
    ];
    for (index, (left, right)) in actual.iter().zip(expected.iter()).enumerate() {
        assert!(
            (left - right).abs() <= 0.75,
            "rect component {index} mismatch: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn feedback_envelope_schema_human_and_existing_inspect_unchanged() {
    let session = TestSession::new("m37-feedback-basic");
    let mut scene = Scene::new(320.0, 180.0, Color::BLACK).expect("scene");
    scene
        .add_node(text_node("title", "Hello", (100.0, 70.0), 24.0, None))
        .expect("title");
    let project = scene_path(&session, "scene.json", &scene);

    let output = inspect_command(&session, &project, &[], true);
    let data = ok_data(&output);
    assert_eq!(data["schema"], "ninocut.inspect/v1");
    assert_eq!(data["frame"], 0);
    assert!(data.get("feedback").is_some());

    let feedback = &data["feedback"];
    assert_eq!(feedback["schema"], "ninocut.inspect.feedback/v1");
    assert_eq!(feedback["frame"], 0);
    assert_eq!(feedback["width"], 320);
    assert_eq!(feedback["height"], 180);
    assert_eq!(feedback["fps"], 30.0);
    assert_eq!(feedback["frame_rate"]["numerator"], 30);
    assert_eq!(feedback["frame_rate"]["denominator"], 1);
    assert_eq!(feedback["preview"]["artifact_path"], Value::Null);
    assert_eq!(feedback["preview"]["artifact_relative_path"], Value::Null);
    let thumbnail = &feedback["preview"]["thumbnail"];
    assert_eq!(thumbnail["mime"], "image/png");
    assert_eq!(thumbnail["encoding"], "base64");
    assert!(thumbnail["width"].as_u64().unwrap() <= 96);
    assert!(thumbnail["height"].as_u64().unwrap() <= 54);
    assert!(thumbnail["bytes"].as_u64().unwrap() <= 24 * 1024);
    assert!(thumbnail["data_base64"].as_str().unwrap().len() > 8);
    assert_eq!(thumbnail["omitted_reason"], Value::Null);
    assert_eq!(feedback["safe_area"]["margin_fraction"], 0.05);
    assert_rect_near(
        &feedback["safe_area"]["bounds"],
        [16.0, 9.0, 288.0, 162.0],
    );
    assert_eq!(feedback["artifacts"]["evidence_directory"], Value::Null);
    assert_eq!(feedback["artifacts"]["crop_padding"], 8);
    assert_eq!(feedback["artifacts"]["max_crops"], 64);
    let objects = feedback["objects"].as_array().expect("objects");
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0]["node"], "title");
    assert_eq!(objects[0]["kind"], "text");
    assert_eq!(objects[0]["visible"], true);
    assert_eq!(objects[0]["effective_visible"], true);
    assert_eq!(objects[0]["opacity"], 1.0);
    assert_eq!(objects[0]["text"]["auto_size"], true);
    assert_eq!(objects[0]["text"]["empty"], false);
    assert!(objects[0]["world_bounds"]["width"].as_f64().unwrap() > 0.0);
    assert!(objects[0]["clipped_bounds"].is_object());
    assert_eq!(objects[0]["offscreen"], false);
    assert_eq!(objects[0]["clipped"], false);
    assert!(feedback["issues"].as_array().unwrap().is_empty());
    assert!(feedback["overlaps"].as_array().unwrap().is_empty());
    assert_eq!(feedback["summary"]["objects"], 1);
    assert_eq!(feedback["summary"]["issues"], 0);
    assert_eq!(feedback["summary"]["errors"], 0);
    assert_eq!(feedback["summary"]["warnings"], 0);
    assert_eq!(feedback["summary"]["truncated"], false);
    assert_eq!(feedback["limits"]["max_objects"], 256);
    assert_eq!(feedback["limits"]["max_issues"], 256);
    assert_eq!(feedback["limits"]["max_overlaps"], 64);
    assert!(feedback["heuristics"]["semantics"]
        .as_str()
        .unwrap()
        .contains("no OCR"));
    assert!(feedback["heuristics"]["temporal"]
        .as_str()
        .unwrap()
        .contains("single static frame"));

    // The feedback payload and the whole inspect report validate against the
    // published schemas.
    ninocut_schemas::validate_document("feedback", feedback).expect("feedback schema");
    ninocut_schemas::validate_document("inspection-report", &data).expect("inspect schema");

    // Repeated calls produce byte-identical stdout.
    let repeated = inspect_command(&session, &project, &[], true);
    assert_eq!(output.stdout, repeated.stdout, "feedback output must be deterministic");

    // Existing inspect output is unchanged without --feedback.
    let plain_output = session
        .command()
        .args([
            "inspect",
            "--project",
            project.to_str().unwrap(),
            "--frame",
            "0",
            "--backend",
            "cpu",
            "--session-id",
            session.id.as_str(),
            "--json",
        ])
        .output()
        .expect("plain inspect");
    let plain = ok_data(&plain_output);
    assert_eq!(plain["schema"], "ninocut.inspect/v1");
    assert!(plain.get("feedback").is_none());

    // Human output remains readable and includes the feedback summary.
    let human_output = inspect_command(&session, &project, &[], false);
    assert!(human_output.status.success());
    assert!(human_output.stderr.is_empty());
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(human.contains("inspected frame 0"));
    assert!(human.contains("feedback: 0 error(s)"));
    assert!(human.contains("object(s)"));

    // Capabilities and help expose the additive flag.
    let capabilities = session
        .command()
        .args(["capabilities", "--json"])
        .output()
        .expect("capabilities");
    let capabilities_value: Value = serde_json::from_slice(&capabilities.stdout).unwrap();
    let entries = capabilities_value["data"].as_array().expect("capability list");
    let inspect = entries
        .iter()
        .find(|entry| entry["command"] == "inspect")
        .expect("inspect capability");
    assert_eq!(inspect["requires_session"], true);
    assert_eq!(inspect["mutating"], false);
    let feedback_flag = inspect["flags"]
        .as_array()
        .unwrap()
        .iter()
        .find(|flag| flag["long"] == "feedback")
        .expect("--feedback capability flag");
    let flag_help = feedback_flag["help"].as_str().expect("flag help");
    assert!(flag_help.contains("visual feedback"));
    assert!(flag_help.contains("suggested_actions"));
    let help_output = session
        .command()
        .args(["inspect", "--help"])
        .output()
        .expect("inspect help");
    assert!(help_output.status.success());
    let help = String::from_utf8_lossy(&help_output.stdout);
    assert!(help.contains("--feedback"));
    assert!(help.contains("visual feedback"));
}

#[test]
fn feedback_reports_overlaps_text_overflow_offscreen_visibility_safe_area_and_content() {
    let session = TestSession::new("m37-feedback-issues");
    let mut scene = Scene::new(300.0, 200.0, Color::BLACK).expect("scene");
    scene
        .add_node(text_node(
            "a_text",
            "Hello",
            (20.0, 20.0),
            14.0,
            Some((60.0, 24.0)),
        ))
        .unwrap();
    scene
        .add_node(text_node(
            "b_text",
            "World",
            (60.0, 30.0),
            14.0,
            Some((60.0, 24.0)),
        ))
        .unwrap();
    scene
        .add_node(text_node(
            "overflow_text",
            "OVERFLOW TEXT WRAPS",
            (20.0, 80.0),
            28.0,
            Some((60.0, 20.0)),
        ))
        .unwrap();
    scene
        .add_node(rect_node("offscreen_rect", (400.0, 300.0), (50.0, 50.0)))
        .unwrap();
    scene
        .add_node(rect_node("clipped_rect", (280.0, 150.0), (40.0, 40.0)))
        .unwrap();
    let mut invisible = rect_node("invisible_rect", (40.0, 100.0), (20.0, 20.0));
    invisible.opacity = 0.0;
    scene.add_node(invisible).unwrap();
    let mut hidden = rect_node("hidden_rect", (70.0, 100.0), (20.0, 20.0));
    hidden.visible = false;
    scene.add_node(hidden).unwrap();
    scene
        .add_node(rect_node("zero_rect", (150.0, 100.0), (0.0, 0.0)))
        .unwrap();
    scene
        .add_node(text_node("empty_text", "", (200.0, 100.0), 16.0, None))
        .unwrap();
    scene
        .add_node(text_node("safe_text", "Corner", (2.0, 2.0), 12.0, None))
        .unwrap();
    let mut logo = rect_node("logo_badge", (294.0, 4.0), (4.0, 4.0));
    logo.tags = vec!["logo".to_string()];
    scene.add_node(logo).unwrap();
    let project = scene_path(&session, "scene.json", &scene);

    let output = inspect_command(&session, &project, &[], true);
    let data = ok_data(&output);
    let feedback = &data["feedback"];
    ninocut_schemas::validate_document("feedback", feedback).expect("feedback schema");

    // Objects are deterministically ordered by node id.
    let object_ids: Vec<&str> = feedback["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|object| object["node"].as_str().unwrap())
        .collect();
    let mut sorted_ids = object_ids.clone();
    sorted_ids.sort();
    assert_eq!(object_ids, sorted_ids);
    assert_eq!(object_ids.len(), 11);

    // Text vs text overlap with intersection rectangle and pair priority.
    let overlap_issues: Vec<&Value> = feedback["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|issue| issue["code"] == "overlap")
        .collect();
    let ab_overlap = overlap_issues
        .iter()
        .find(|issue| issue["nodes"] == serde_json::json!(["a_text", "b_text"]))
        .expect("a_text/b_text overlap");
    assert_eq!(ab_overlap["severity"], "warning");
    assert_rect_near(&ab_overlap["bounds"], [60.0, 30.0, 20.0, 14.0]);
    let overlap_actions = actions(ab_overlap);
    for expected in ["adjust_position", "resize_node", "reduce_font_size"] {
        assert!(overlap_actions.iter().any(|action| action == expected), "{overlap_actions:?}");
    }
    let overlaps = feedback["overlaps"].as_array().expect("overlaps");
    let pair = overlaps
        .iter()
        .find(|entry| entry["nodes"] == serde_json::json!(["a_text", "b_text"]))
        .expect("overlap pair entry");
    assert_eq!(pair["priority"], "text_text");
    assert_eq!(pair["severity"], "warning");
    assert_rect_near(&pair["bounds"], [60.0, 30.0, 20.0, 14.0]);
    let issue_index = ab_overlap["index"].as_u64().unwrap() as usize;
    assert_eq!(pair["issue_index"].as_u64().unwrap() as usize, issue_index);
    assert_eq!(feedback["issues"][issue_index]["code"], "overlap");

    // Text overflow against a fixed text box.
    let overflow = find_issue(feedback, "text_overflow", "overflow_text");
    assert_eq!(overflow["severity"], "warning");
    assert_eq!(overflow["details"]["vertical"], true);
    let overflow_actions = actions(overflow);
    for expected in [
        "reduce_font_size",
        "increase_container_height",
        "reduce_letter_spacing",
    ] {
        assert!(
            overflow_actions.iter().any(|action| action == expected),
            "{overflow_actions:?}"
        );
    }
    assert!(feedback["issues"]
        .as_array()
        .unwrap()
        .iter()
        .all(|issue| !(issue["code"] == "text_overflow" && issue["node"] == "a_text")));

    // Fully offscreen error and partially clipped warning.
    let offscreen = find_issue(feedback, "offscreen", "offscreen_rect");
    assert_eq!(offscreen["severity"], "error");
    assert_rect_near(&offscreen["bounds"], [400.0, 300.0, 50.0, 50.0]);
    let offscreen_actions = actions(offscreen);
    assert!(offscreen_actions.contains(&"adjust_position".to_string()));
    assert!(offscreen_actions.contains(&"resize_node".to_string()));
    let offscreen_object = find_object(feedback, "offscreen_rect");
    assert_eq!(offscreen_object["offscreen"], true);
    assert_eq!(offscreen_object["clipped_bounds"], Value::Null);

    let clipped = find_issue(feedback, "clipped_offscreen", "clipped_rect");
    assert_eq!(clipped["severity"], "warning");
    assert_rect_near(&clipped["bounds"], [280.0, 150.0, 20.0, 40.0]);
    let clipped_object = find_object(feedback, "clipped_rect");
    assert_eq!(clipped_object["clipped"], true);
    assert_rect_near(&clipped_object["clipped_bounds"], [280.0, 150.0, 20.0, 40.0]);

    // Invisible/zero alpha: warning for opacity 0, info for visible=false.
    let invisible_issue = find_issue(feedback, "invisible_or_zero_alpha", "invisible_rect");
    assert_eq!(invisible_issue["severity"], "warning");
    assert_eq!(actions(invisible_issue), vec!["adjust_opacity"]);
    let invisible_object = find_object(feedback, "invisible_rect");
    assert_eq!(invisible_object["effective_visible"], false);
    assert_eq!(invisible_object["opacity"], 0.0);
    assert_eq!(invisible_object["effective_opacity"], 0.0);

    let hidden_issue = find_issue(feedback, "invisible_or_zero_alpha", "hidden_rect");
    assert_eq!(hidden_issue["severity"], "info");
    assert_eq!(actions(hidden_issue), vec!["set_visible_true"]);

    // Zero size, empty text content, and safe-area violations.
    let zero_size = find_issue(feedback, "zero_size", "zero_rect");
    assert_eq!(zero_size["severity"], "warning");
    let zero_actions = actions(zero_size);
    assert!(zero_actions.contains(&"resize_node".to_string()));
    assert!(zero_actions.contains(&"set_positive_size".to_string()));

    let empty = find_issue(feedback, "missing_content", "empty_text");
    assert_eq!(empty["severity"], "warning");
    let empty_actions = actions(empty);
    assert!(empty_actions.contains(&"add_content".to_string()));
    assert!(empty_actions.contains(&"set_visible_false".to_string()));
    assert_eq!(find_object(feedback, "empty_text")["text"]["empty"], true);
    assert!(feedback["issues"]
        .as_array()
        .unwrap()
        .iter()
        .all(|issue| !(issue["code"] == "zero_size" && issue["node"] == "empty_text")));

    let safe_text = find_issue(feedback, "out_of_safe_area", "safe_text");
    assert_eq!(safe_text["severity"], "warning");
    let safe_actions = actions(safe_text);
    assert!(safe_actions.contains(&"move_inside_safe_area".to_string()));
    assert!(safe_actions.contains(&"adjust_position".to_string()));
    assert!(safe_actions.contains(&"reduce_font_size".to_string()));
    let logo_safe = find_issue(feedback, "out_of_safe_area", "logo_badge");
    assert!(actions(logo_safe).contains(&"move_inside_safe_area".to_string()));

    // Summary counts match the payload; issues are sorted and indexed.
    let summary = &feedback["summary"];
    let issues_array = feedback["issues"].as_array().unwrap();
    assert_eq!(summary["objects"], 11);
    assert_eq!(summary["objects_total"], 11);
    assert_eq!(summary["issues"], issues_array.len());
    assert_eq!(summary["overlaps"], overlaps.len());
    let severities: Vec<&str> = issues_array
        .iter()
        .map(|issue| issue["severity"].as_str().unwrap())
        .collect();
    let rank = |value: &str| match value {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    };
    assert!(severities.windows(2).all(|pair| rank(pair[0]) <= rank(pair[1])));
    for (index, issue) in issues_array.iter().enumerate() {
        assert_eq!(issue["index"].as_u64().unwrap() as usize, index);
        assert_eq!(issue["frame"], 0);
        assert!(issue["evidence_crop"].is_object());
        assert!(actions(issue).len() >= 1);
    }
    let errors = severities.iter().filter(|severity| **severity == "error").count();
    let warnings = severities.iter().filter(|severity| **severity == "warning").count();
    let infos = severities.iter().filter(|severity| **severity == "info").count();
    assert_eq!(summary["errors"].as_u64().unwrap() as usize, errors);
    assert_eq!(summary["warnings"].as_u64().unwrap() as usize, warnings);
    assert_eq!(summary["infos"].as_u64().unwrap() as usize, infos);
    assert!(errors >= 1 && warnings >= 1 && infos >= 1);
}

#[test]
fn overlap_heuristics_exclude_containers_ancestors_precomps_and_track_mattes() {
    let session = TestSession::new("m37-feedback-exclusions");
    let mut scene = Scene::new(200.0, 200.0, Color::BLACK).expect("scene");
    let group_id = NodeId::new("grp").unwrap();
    let mut group = Node::group(group_id.clone());
    group.transform.position = Vec3::new(10.0, 10.0, 0.0);
    scene.add_node(group).unwrap();
    let child_id = NodeId::new("child").unwrap();
    scene.add_node(rect_node("child", (0.0, 0.0), (40.0, 40.0))).unwrap();
    scene.reparent(&child_id, Some(&group_id), None).unwrap();

    scene
        .add_node(rect_node("a", (60.0, 20.0), (50.0, 50.0)))
        .unwrap();
    scene
        .add_node(rect_node("b", (80.0, 40.0), (50.0, 50.0)))
        .unwrap();

    // Precomposition instance canvas overlaps a sibling, but precomp instances
    // are treated as opaque containers for overlap heuristics.
    let definition = PrecompDefinition::new(40.0, 40.0, Color::TRANSPARENT).unwrap();
    scene
        .add_precomp(PrecompId::new("def").unwrap(), definition)
        .unwrap();
    let mut instance = Node::new(
        NodeId::new("inst").unwrap(),
        NodeKind::precomp(PrecompId::new("def").unwrap()),
    );
    instance.transform.position = Vec3::new(10.0, 100.0, 0.0);
    scene.add_node(instance).unwrap();
    scene
        .add_node(rect_node("touching_inst", (20.0, 110.0), (20.0, 20.0)))
        .unwrap();

    // Track matte target and matte layer overlap by design.
    scene
        .add_node(rect_node("matte_src", (120.0, 100.0), (30.0, 30.0)))
        .unwrap();
    let mut target = rect_node("matte_target", (120.0, 100.0), (30.0, 30.0));
    target.track_matte = Some(TrackMatte::new(NodeId::new("matte_src").unwrap()));
    scene.add_node(target).unwrap();
    let project = scene_path(&session, "scene.json", &scene);

    let output = inspect_command(&session, &project, &[], true);
    let data = ok_data(&output);
    let feedback = &data["feedback"];
    ninocut_schemas::validate_document("feedback", feedback).expect("feedback schema");

    assert_eq!(find_object(feedback, "grp")["container"], true);
    assert_eq!(find_object(feedback, "inst")["container"], true);

    let overlaps = feedback["overlaps"].as_array().unwrap();
    let ab = overlaps
        .iter()
        .find(|entry| entry["nodes"] == serde_json::json!(["a", "b"]))
        .expect("a/b overlap");
    assert_rect_near(&ab["bounds"], [80.0, 40.0, 30.0, 30.0]);
    assert_eq!(ab["priority"], "content_content");

    for entry in overlaps {
        let nodes = entry["nodes"].as_array().unwrap();
        let contains = |needle: &str| nodes.iter().any(|node| node == needle);
        assert!(!(contains("grp") && contains("child")), "ancestor/container pair reported: {entry}");
        assert!(!(contains("inst") && contains("touching_inst")), "precomp container pair reported: {entry}");
        assert!(
            !(contains("matte_src") && contains("matte_target")),
            "track matte pair reported: {entry}"
        );
    }
    for issue in feedback["issues"].as_array().unwrap() {
        if issue["code"] == "overlap" {
            let nodes = issue["nodes"].as_array().unwrap();
            assert!(!nodes.iter().any(|node| node == "grp"));
            assert!(!nodes.iter().any(|node| node == "inst"));
        }
    }
}

#[test]
fn feedback_evidence_writes_crops_links_and_stays_read_only() {
    let session = TestSession::new("m37-feedback-evidence");
    let mut scene = Scene::new(200.0, 100.0, Color::BLACK).expect("scene");
    scene
        .add_node(rect_node("edge", (180.0, 30.0), (40.0, 40.0)))
        .unwrap();
    scene
        .add_node(rect_node("escape", (300.0, 20.0), (40.0, 40.0)))
        .unwrap();
    let project = scene_path(&session, "scene.json", &scene);
    let scene_before = std::fs::read(&project).unwrap();

    // Without --evidence no files are written and crop geometry is still exposed.
    let mut root_entries_before: Vec<String> = std::fs::read_dir(&session.root)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    root_entries_before.sort();
    let plain_output = inspect_command(&session, &project, &[], true);
    let plain = ok_data(&plain_output);
    let plain_feedback = &plain["feedback"];
    assert_eq!(plain_feedback["preview"]["artifact_path"], Value::Null);
    assert!(plain_feedback["preview"]["thumbnail"]["data_base64"]
        .as_str()
        .is_some());
    let plain_issues = plain_feedback["issues"].as_array().unwrap();
    assert!(!plain_issues.is_empty());
    for issue in plain_issues {
        let crop = &issue["evidence_crop"];
        assert_eq!(crop["written"], false);
        assert_eq!(crop["omitted_reason"], "no_evidence_directory");
        assert_eq!(crop["artifact_path"], Value::Null);
        assert!(crop["bounds"]["width"].as_u64().unwrap() > 0);
        assert!(crop["bounds"]["height"].as_u64().unwrap() > 0);
    }
    let mut root_entries_after: Vec<String> = std::fs::read_dir(&session.root)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    root_entries_after.sort();
    assert_eq!(root_entries_before, root_entries_after);

    // With --evidence the existing evidence pack plus feedback crops are written.
    let evidence_dir = session.root.join("evidence");
    let evidence_arg = evidence_dir.to_str().unwrap().to_string();
    let output = inspect_command(&session, &project, &["--evidence", evidence_arg.as_str()], true);
    let data = ok_data(&output);
    assert!(data.get("evidence").is_some());
    assert_eq!(data["evidence"]["frame_index"], 0);
    let feedback = &data["feedback"];
    ninocut_schemas::validate_document("feedback", feedback).expect("feedback schema");

    let preview_path = feedback["preview"]["artifact_path"]
        .as_str()
        .expect("preview artifact path");
    assert_eq!(
        canonical_display(Path::new(preview_path)),
        canonical_display(&evidence_dir.join("frame.png"))
    );
    assert!(Path::new(preview_path).is_file());
    assert_eq!(feedback["preview"]["artifact_relative_path"], "frame.png");
    assert_eq!(feedback["preview"]["thumbnail"], Value::Null);
    assert_eq!(
        canonical_display(Path::new(
            feedback["artifacts"]["evidence_directory"].as_str().unwrap()
        )),
        canonical_display(&evidence_dir)
    );
    assert_eq!(
        canonical_display(Path::new(
            feedback["artifacts"]["preview_frame"].as_str().unwrap()
        )),
        canonical_display(&evidence_dir.join("frame.png"))
    );
    assert_eq!(
        canonical_display(Path::new(
            feedback["artifacts"]["feedback_crops_directory"]
                .as_str()
                .unwrap()
        )),
        canonical_display(&evidence_dir.join("feedback"))
    );
    let feedback_manifest = feedback["artifacts"]["feedback_crops_manifest"]
        .as_str()
        .expect("feedback crops manifest");
    assert!(Path::new(feedback_manifest).is_file());
    assert!(evidence_dir.join("evidence.json").is_file());
    assert!(evidence_dir.join("feedback").join("frame.png").is_file());
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(feedback_manifest).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "ninocut.evidence/v1");

    let issues = feedback["issues"].as_array().unwrap();
    let edge = find_issue(feedback, "clipped_offscreen", "edge");
    let edge_crop = &edge["evidence_crop"];
    assert_eq!(edge_crop["written"], true);
    assert_eq!(edge_crop["omitted_reason"], Value::Null);
    assert_eq!(edge_crop["bounds_source"], "issue_bounds");
    assert_rect_near(&edge_crop["bounds"], [172.0, 22.0, 28.0, 56.0]);
    let crop_file = edge_crop["file"].as_str().expect("crop file");
    assert_eq!(
        edge_crop["relative_path"].as_str().unwrap(),
        format!("feedback/{crop_file}")
    );
    let crop_artifact = PathBuf::from(edge_crop["artifact_path"].as_str().unwrap());
    assert_eq!(
        canonical_display(&crop_artifact),
        canonical_display(&evidence_dir.join("feedback").join(crop_file))
    );
    assert!(crop_artifact.is_file());
    assert_eq!(
        &std::fs::read(&crop_artifact).unwrap()[..4],
        &[137, 80, 78, 71]
    );
    assert_eq!(
        feedback["summary"]["crops_written"].as_u64().unwrap() as usize,
        issues.iter()
            .filter(|issue| issue["evidence_crop"]["written"] == true)
            .count()
    );
    let escape = find_issue(feedback, "offscreen", "escape");
    assert_eq!(escape["evidence_crop"]["bounds_source"], "full_frame_fallback");
    assert_rect_near(&escape["evidence_crop"]["bounds"], [0.0, 0.0, 200.0, 100.0]);
    assert_eq!(escape["evidence_crop"]["written"], true);

    // Project file stays untouched.
    assert_eq!(std::fs::read(&project).unwrap(), scene_before);

    // Deterministic output and deterministic crop files on repeated evidence runs.
    let repeated = inspect_command(&session, &project, &["--evidence", evidence_arg.as_str()], true);
    assert!(repeated.status.success());
    assert_eq!(output.stdout, repeated.stdout);
}

#[test]
fn feedback_typed_errors_and_missing_asset_issue() {
    let session = TestSession::new("m37-feedback-errors");
    let mut scene = Scene::new(100.0, 100.0, Color::BLACK).expect("scene");
    let asset = AssetId::new("missing").unwrap();
    let mut image = Node::new(
        NodeId::new("missing_image").unwrap(),
        NodeKind::image(asset, Vec2::new(20.0, 20.0)),
    );
    image.transform.position = Vec3::new(10.0, 10.0, 0.0);
    scene.add_node(image).unwrap();
    let project = scene_path(&session, "scene.json", &scene);

    let output = inspect_command(&session, &project, &[], true);
    let data = ok_data(&output);
    let feedback = &data["feedback"];
    ninocut_schemas::validate_document("feedback", feedback).expect("feedback schema");
    let missing = find_issue(feedback, "missing_asset", "missing_image");
    assert_eq!(missing["severity"], "error");
    let missing_actions = actions(missing);
    assert!(missing_actions.contains(&"relink_asset".to_string()));
    assert!(missing_actions.contains(&"replace_asset".to_string()));
    assert!(feedback["summary"]["errors"].as_u64().unwrap() >= 1);

    // Missing project file -> typed not_found error envelope, no partial data.
    let missing_project = session.root.join("does-not-exist.json");
    let missing_output = inspect_command(&session, &missing_project, &[], true);
    let error = error_envelope(&missing_output);
    assert_eq!(error["error"]["code"], "not_found");
    assert_eq!(missing_output.status.code(), Some(20));

    // Invalid fps -> typed invalid_argument, exit code 2.
    let fps_output = inspect_command(&session, &project, &["--fps", "0"], true);
    let error = error_envelope(&fps_output);
    assert_eq!(error["error"]["code"], "invalid_argument");
    assert_eq!(fps_output.status.code(), Some(2));
    let fps_text_output = inspect_command(&session, &project, &["--fps", "nope"], true);
    let error = error_envelope(&fps_text_output);
    assert_eq!(error["error"]["code"], "invalid_argument");

    // Invalid frame syntax -> typed invalid_argument envelope from clap parsing.
    let bad_frame = session
        .command()
        .args([
            "inspect",
            "--project",
            project.to_str().unwrap(),
            "--frame",
            "not-a-frame",
            "--feedback",
            "--json",
            "--session-id",
            session.id.as_str(),
        ])
        .output()
        .expect("bad frame");
    let error = error_envelope(&bad_frame);
    assert_eq!(error["error"]["code"], "invalid_argument");
    assert_eq!(bad_frame.status.code(), Some(2));

    // --feedback requires --frame and conflicts with --timeline.
    let no_frame = session
        .command()
        .args(["inspect", "--project", project.to_str().unwrap(), "--feedback", "--json", "--session-id", session.id.as_str()])
        .output()
        .expect("no frame");
    let error = error_envelope(&no_frame);
    assert_eq!(error["error"]["code"], "invalid_argument");
    let timeline = session
        .command()
        .args([
            "inspect",
            "--project",
            project.to_str().unwrap(),
            "--timeline",
            "0:2",
            "--feedback",
            "--json",
            "--session-id",
            session.id.as_str(),
        ])
        .output()
        .expect("timeline feedback");
    let error = error_envelope(&timeline);
    assert_eq!(error["error"]["code"], "invalid_argument");

    // Malformed scene document -> typed invalid_argument with no partial stdout.
    let bad_scene = session.root.join("bad.json");
    std::fs::write(&bad_scene, "{not json").unwrap();
    let bad_output = inspect_command(&session, &bad_scene, &[], true);
    let error = error_envelope(&bad_output);
    assert_eq!(error["error"]["code"], "invalid_argument");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("invalid JSON document"));
}

fn create_dir_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }
}

fn assert_directory_empty(path: &Path) {
    let entries: Vec<_> = std::fs::read_dir(path)
        .expect("read outside directory")
        .filter_map(Result::ok)
        .collect();
    assert!(entries.is_empty(), "outside directory received writes: {entries:?}");
}

#[test]
fn feedback_rejects_symlinked_feedback_directory_without_outside_writes() {
    let session = TestSession::new("m37-feedback-symlink");
    let mut scene = Scene::new(200.0, 100.0, Color::BLACK).expect("scene");
    scene
        .add_node(rect_node("escape", (300.0, 20.0), (40.0, 40.0)))
        .unwrap();
    let project = scene_path(&session, "scene.json", &scene);
    let outside = session.root.join("outside-feedback");
    std::fs::create_dir_all(&outside).unwrap();
    let evidence_dir = session.root.join("evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    if !create_dir_symlink(&outside, &evidence_dir.join("feedback")) {
        let _ = std::fs::remove_dir_all(&session.root);
        return;
    }
    let output = inspect_command(
        &session,
        &project,
        &["--evidence", evidence_dir.to_str().expect("evidence path")],
        true,
    );
    let error = error_envelope(&output);
    assert_eq!(error["error"]["code"], "invalid_state");
    assert_directory_empty(&outside);
    assert!(!evidence_dir.join("evidence.json").exists());
}

#[test]
fn frame_evidence_rejects_symlinked_frame_directory_without_outside_writes() {
    let session = TestSession::new("m37-frame-evidence-symlink");
    let mut scene = Scene::new(32.0, 32.0, Color::BLACK).expect("scene");
    scene
        .add_node(rect_node("box", (0.0, 0.0), (8.0, 8.0)))
        .unwrap();
    let project = scene_path(&session, "scene.json", &scene);
    let outside = session.root.join("outside-frame");
    std::fs::create_dir_all(&outside).unwrap();
    let evidence_dir = session.root.join("evidence");
    std::fs::create_dir_all(&evidence_dir).unwrap();
    if !create_dir_symlink(&outside, &evidence_dir.join("frame-000000")) {
        let _ = std::fs::remove_dir_all(&session.root);
        return;
    }
    let output = session
        .command()
        .args([
            "inspect",
            "--project",
            project.to_str().expect("project path"),
            "--timeline",
            "0:1",
            "--evidence",
            evidence_dir.to_str().expect("evidence path"),
            "--backend",
            "cpu",
            "--json",
            "--session-id",
            session.id.as_str(),
        ])
        .output()
        .expect("run timeline inspect");
    let error = error_envelope(&output);
    assert_eq!(error["error"]["code"], "invalid_state");
    assert_directory_empty(&outside);
}
