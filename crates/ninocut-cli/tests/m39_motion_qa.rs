//! M39 project motion QA deterministic read-only checks coverage.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestSession;
use ninocut_anim::{AnimValue, AnimationChannel, AnimationClip, ClipId, Keyframe, PropertyPath};
use ninocut_core::{Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::{Project, SceneRenderer};
use ninocut_render::Backend;
use ninocut_scene::{
    CornerRadii, Effect, Gradient, GradientStop, Node, NodeKind, Scene, TextStyle, TrackMatte,
};
use serde_json::{json, Value};

fn project_file(session: &TestSession, name: &str, project: &Project) -> PathBuf {
    let path = session.root.join(name);
    std::fs::write(
        &path,
        project.to_json_pretty().expect("serialize project"),
    )
    .expect("write project");
    path
}

fn base_project(width: f32, height: f32, background: Color) -> Project {
    let mut project = Project::new("Motion QA", width, height).expect("project");
    project.scene.set_background(background).expect("background");
    project
}

fn rect_node(id: &str, position: (f32, f32), size: (f32, f32), fill: Color) -> Node {
    let mut node = Node::rect(
        NodeId::new(id).expect("node id"),
        Vec2::new(size.0, size.1),
    );
    node.transform.position = Vec3::new(position.0, position.1, 0.0);
    node.material.fill = Some(fill);
    node
}

fn text_node(content_id: &str, content: &str, position: (f32, f32), size: f32, color: Color) -> Node {
    let style = TextStyle {
        font_family: "Noto Sans".to_string(),
        font_size: size,
        color,
        ..TextStyle::default()
    };
    let mut node = Node::new(
        NodeId::new(content_id).expect("node id"),
        NodeKind::Text {
            content: content.to_string(),
            style,
            box_size: None,
        },
    );
    node.transform.position = Vec3::new(position.0, position.1, 0.0);
    node
}

fn attach_clip(
    scene: &mut Scene,
    fps: FrameRate,
    node_id: &str,
    duration_frames: u64,
    channels: Vec<AnimationChannel>,
) {
    let duration = Time::from_frames(duration_frames, fps);
    let clip_id = ClipId::new(format!("clip_{node_id}")).expect("clip id");
    let mut clip = AnimationClip::new(clip_id, format!("{node_id} animation"), duration)
        .expect("clip");
    for channel in channels {
        clip.add_channel(channel).expect("channel");
    }
    scene
        .attach_animation(&NodeId::new(node_id).expect("node id"), clip)
        .expect("attach animation");
}

fn position_channel(fps: FrameRate, keys: &[(u64, (f32, f32))]) -> AnimationChannel {
    let keyframes = keys
        .iter()
        .map(|(frame, (x, y))| {
            Keyframe::new(
                Time::from_frames(*frame, fps),
                AnimValue::vec3(Vec3::new(*x, *y, 0.0)),
            )
        })
        .collect();
    AnimationChannel::new(PropertyPath::Position, keyframes).expect("position channel")
}

fn opacity_channel(fps: FrameRate, keys: &[(u64, f32)]) -> AnimationChannel {
    let keyframes = keys
        .iter()
        .map(|(frame, value)| {
            Keyframe::new(
                Time::from_frames(*frame, fps),
                AnimValue::scalar(*value),
            )
        })
        .collect();
    AnimationChannel::new(PropertyPath::Opacity, keyframes).expect("opacity channel")
}

fn fill_color_channel(fps: FrameRate, keys: &[(u64, Color)]) -> AnimationChannel {
    let keyframes = keys
        .iter()
        .map(|(frame, color)| {
            Keyframe::new(
                Time::from_frames(*frame, fps),
                AnimValue::color(*color),
            )
        })
        .collect();
    AnimationChannel::new(PropertyPath::FillColor, keyframes).expect("fill channel")
}

fn qa_command(session: &TestSession, project: &Path, extra: &[&str], json: bool) -> Output {
    let mut command = session.command();
    command
        .args(["project", "qa", "--project", project.to_str().expect("project path")])
        .args(extra)
        .arg("--session-id")
        .arg(&session.id);
    if json {
        command.arg("--json");
    }
    command.output().expect("run project qa")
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
    assert_eq!(value["command"], "project.qa");
    value["data"].clone()
}

fn error_envelope(output: &Output, code: &str) -> Value {
    assert!(!output.status.success(), "command unexpectedly succeeded");
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr noise on error: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("single error JSON envelope");
    assert_eq!(value["schema"], "ninocut.cli/v1");
    assert_eq!(value["ok"], false, "expected error envelope: {value}");
    assert_eq!(value["command"], "project.qa");
    assert_eq!(value["error"]["code"], code, "wrong error code: {value}");
    assert!(value.get("data").is_none());
    value
}

fn find_issue<'a>(data: &'a Value, code: &str, node: &str) -> &'a Value {
    data["issues"]
        .as_array()
        .expect("issues array")
        .iter()
        .find(|issue| issue["code"] == code && issue["node"] == node)
        .unwrap_or_else(|| panic!("missing issue {code} for {node} in {data}"))
}

fn find_code_issue<'a>(data: &'a Value, code: &str) -> &'a Value {
    data["issues"]
        .as_array()
        .expect("issues array")
        .iter()
        .find(|issue| issue["code"] == code)
        .unwrap_or_else(|| panic!("missing issue code {code} in {data}"))
}

fn assert_frame_range(value: &Value, start: u64, end: u64) {
    assert_eq!(value["start"], json!(start), "frame_range start: {value}");
    assert_eq!(value["end"], json!(end), "frame_range end: {value}");
}

fn range_contains(range: &Value, frame: u64) -> bool {
    let start = range["start"].as_u64().expect("start");
    let end = range["end"].as_u64().expect("end");
    frame >= start && frame < end
}

fn snapshot_dir(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(base: &Path, directory: &Path, map: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries: Vec<_> = std::fs::read_dir(directory)
            .expect("read dir")
            .filter_map(Result::ok)
            .collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if directory == base && entry.file_name().to_string_lossy() == ".test-sessions" {
                continue;
            }
            let path = entry.path();
            let relative = path
                .strip_prefix(base)
                .expect("relative path")
                .to_path_buf();
            let metadata = entry.metadata().expect("metadata");
            if metadata.is_dir() {
                map.insert(relative, Vec::new());
                visit(base, &path, map);
            } else {
                map.insert(relative, std::fs::read(&path).expect("read file"));
            }
        }
    }
    let mut map = BTreeMap::new();
    visit(root, root, &mut map);
    map
}

#[test]
fn m39_qa_envelope_schema_determinism_capabilities_and_human() {
    let session = TestSession::new("m39-qa-basic");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    project
        .scene
        .add_node(text_node(
            "title",
            "Hello",
            (100.0, 50.0),
            24.0,
            Color::WHITE,
        ))
        .expect("text");
    project
        .scene
        .add_node(rect_node(
            "panel",
            (200.0, 100.0),
            (40.0, 30.0),
            Color::WHITE,
        ))
        .expect("rect");
    let path = project_file(&session, "project.json", &project);

    let output = qa_command(&session, &path, &[], true);
    let data = ok_data(&output);
    assert_eq!(data["schema"], "ninocut.motion.qa/v1");
    assert_eq!(data["width"].as_f64(), Some(320.0));
    assert_eq!(data["height"].as_f64(), Some(180.0));
    assert_eq!(data["fps"].as_f64(), Some(30.0));
    assert_eq!(data["frame_rate"]["numerator"], 30);
    assert_eq!(data["frame_rate"]["denominator"], 1);
    assert_frame_range(&data["frame_range"], 0, 1);
    assert_eq!(data["step"], 1);
    assert_eq!(data["sampled_frames"], json!([0]));
    assert_eq!(data["safe_area"]["margin_fraction"], 0.05);
    assert_eq!(data["safe_area"]["bounds"]["x"].as_f64(), Some(16.0));
    assert_eq!(data["safe_area"]["bounds"]["y"].as_f64(), Some(9.0));
    assert_eq!(data["safe_area"]["bounds"]["width"].as_f64(), Some(288.0));
    assert_eq!(data["safe_area"]["bounds"]["height"].as_f64(), Some(162.0));
    let checks = data["checks"].as_array().expect("checks");
    let pin = checks
        .iter()
        .find(|check| check["code"] == "pin_validation")
        .expect("pin check metadata");
    assert_eq!(pin["status"], "not_applicable");
    assert_eq!(data["summary"]["issues_total"], 0);
    assert_eq!(data["summary"]["issues_returned"], 0);
    assert_eq!(data["summary"]["issues_omitted"], 0);
    assert_eq!(data["summary"]["errors"], 0);
    assert_eq!(data["summary"]["warnings"], 0);
    assert_eq!(data["summary"]["infos"], 0);
    assert_eq!(data["summary"]["sampled_frames"], 1);
    assert_eq!(data["summary"]["checks_run"], 9);
    assert_eq!(data["summary"]["checks_not_applicable"], 1);
    assert_eq!(data["summary"]["truncated"], false);
    assert_eq!(data["summary"]["by_code"], json!({}));
    assert_eq!(data["limits"]["max_sampled_frames"], 300);
    assert_eq!(data["limits"]["max_issues"], 256);
    assert_eq!(data["limits"]["max_issues_limit"], 1000);
    assert_eq!(data["limits"]["min_text_hold_frames"], 45);
    assert_eq!(data["limits"]["crowd_threshold"], 8);
    assert_eq!(data["limits"]["not_applicable"], json!(["pin_validation"]));
    assert!(data["issues"].as_array().expect("issues").is_empty());
    assert!(data["heuristics"]["flash"]
        .as_str()
        .expect("flash heuristic")
        .contains("not pixel-accurate"));
    assert!(data["heuristics"]["contrast"]
        .as_str()
        .expect("contrast heuristic")
        .contains("gradients"));
    assert!(data["heuristics"]["pin_validation"]
        .as_str()
        .expect("pin heuristic")
        .contains("no corner-pin"));
    ninocut_schemas::validate_document("motion-qa", &data).expect("motion-qa schema");
    assert_eq!(
        ninocut_schemas::schema_for("motion-qa")
            .expect("registered schema")
            .id,
        "ninocut.motion.qa/v1"
    );

    let repeated = qa_command(&session, &path, &[], true);
    assert_eq!(output.stdout, repeated.stdout, "output must be deterministic");

    let human_output = qa_command(&session, &path, &[], false);
    assert!(human_output.status.success());
    assert!(human_output.stderr.is_empty());
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(human.contains("motion QA"), "human output: {human}");
    assert!(human.contains("no issues found"), "human output: {human}");
    assert!(human.contains("not applicable: pin_validation"));
    assert!(human.contains("0 issue(s) returned"));

    let capability_output = session
        .command()
        .args(["capabilities", "--json"])
        .output()
        .expect("capabilities");
    assert!(capability_output.status.success());
    let capability_value: Value =
        serde_json::from_slice(&capability_output.stdout).expect("capabilities JSON");
    let entries = capability_value["data"].as_array().expect("capability list");
    let qa_entry = entries
        .iter()
        .find(|entry| entry["command"] == "project.qa")
        .expect("project.qa capability");
    assert_eq!(qa_entry["implemented"], true);
    assert_eq!(qa_entry["mutating"], false);
    assert_eq!(qa_entry["requires_session"], true);
    let flags = qa_entry["flags"].as_array().expect("flags");
    for long in [
        "frame-range",
        "step",
        "min-text-hold-frames",
        "max-issues",
        "crowd-threshold",
        "project",
    ] {
        assert!(
            flags.iter().any(|flag| flag["long"] == long),
            "project.qa missing capability flag --{long}: {qa_entry}"
        );
    }
    let range_flag = flags
        .iter()
        .find(|flag| flag["long"] == "frame-range")
        .expect("frame-range flag");
    assert!(range_flag["help"]
        .as_str()
        .expect("frame-range help")
        .contains("START:END"));
    let step_flag = flags
        .iter()
        .find(|flag| flag["long"] == "step")
        .expect("step flag");
    assert!(step_flag["help"]
        .as_str()
        .expect("step help")
        .contains("300"));

    let help_output = session
        .command()
        .args(["project", "qa", "--help"])
        .output()
        .expect("qa help");
    assert!(help_output.status.success());
    let help = String::from_utf8_lossy(&help_output.stdout);
    for token in [
        "--frame-range",
        "--step",
        "--min-text-hold-frames",
        "--max-issues",
        "--crowd-threshold",
        "START:END",
        "300",
    ] {
        assert!(help.contains(token), "help missing {token}: {help}");
    }
}

#[test]
fn m39_qa_static_and_empty_projects_have_no_false_issues() {
    let session = TestSession::new("m39-qa-static");
    let empty = base_project(160.0, 90.0, Color::BLACK);
    let empty_path = project_file(&session, "empty.json", &empty);
    let empty_data = ok_data(&qa_command(&session, &empty_path, &[], true));
    assert!(empty_data["issues"].as_array().unwrap().is_empty());
    assert_eq!(empty_data["sampled_frames"], json!([0]));
    assert_frame_range(&empty_data["frame_range"], 0, 1);
    ninocut_schemas::validate_document("motion-qa", &empty_data).expect("schema empty");

    let mut static_project = base_project(320.0, 180.0, Color::BLACK);
    static_project
        .scene
        .add_node(text_node(
            "static_text",
            "Hello",
            (100.0, 50.0),
            24.0,
            Color::WHITE,
        ))
        .unwrap();
    static_project
        .scene
        .add_node(rect_node(
            "static_rect",
            (200.0, 100.0),
            (40.0, 30.0),
            Color::WHITE,
        ))
        .unwrap();
    let static_path = project_file(&session, "static.json", &static_project);
    let static_data = ok_data(&qa_command(&session, &static_path, &[], true));
    assert!(
        static_data["issues"].as_array().unwrap().is_empty(),
        "static project must not report false issues: {static_data}"
    );
    assert_eq!(static_data["summary"]["issues_total"], 0);
    assert_eq!(static_data["summary"]["truncated"], false);
    ninocut_schemas::validate_document("motion-qa", &static_data).expect("schema static");
}

#[test]
fn m39_qa_offscreen_clipped_and_safe_area_checks() {
    let session = TestSession::new("m39-qa-bounds");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    project
        .scene
        .add_node(rect_node(
            "offscreen_rect",
            (400.0, 300.0),
            (50.0, 50.0),
            Color::WHITE,
        ))
        .unwrap();
    project
        .scene
        .add_node(rect_node(
            "clipped_rect",
            (300.0, 100.0),
            (40.0, 40.0),
            Color::WHITE,
        ))
        .unwrap();
    let mut hidden = rect_node("hidden_rect", (400.0, 300.0), (20.0, 20.0), Color::WHITE);
    hidden.visible = false;
    project.scene.add_node(hidden).unwrap();
    project
        .scene
        .add_node(text_node(
            "corner_text",
            "Corner",
            (2.0, 2.0),
            12.0,
            Color::WHITE,
        ))
        .unwrap();
    let mut logo = rect_node("logo_badge", (290.0, 150.0), (30.0, 30.0), Color::WHITE);
    logo.tags = vec!["logo".to_string()];
    project.scene.add_node(logo).unwrap();
    project
        .scene
        .add_node(rect_node(
            "plain_badge",
            (2.0, 150.0),
            (12.0, 12.0),
            Color::WHITE,
        ))
        .unwrap();
    let path = project_file(&session, "bounds.json", &project);
    let data = ok_data(&qa_command(&session, &path, &[], true));
    let issues = data["issues"].as_array().expect("issues");
    assert_eq!(issues.len(), 4, "unexpected issues: {data}");
    let offscreen = find_issue(&data, "offscreen", "offscreen_rect");
    assert_eq!(offscreen["severity"], "error");
    assert_frame_range(&offscreen["frame_range"], 0, 1);
    assert_eq!(offscreen["nodes"], json!(["offscreen_rect"]));
    assert_eq!(offscreen["fix"]["action"], "move_inside_frame");
    assert!(!offscreen["suggested_action"].as_str().unwrap().is_empty());
    let clipped = find_issue(&data, "clipped_offscreen", "clipped_rect");
    assert_eq!(clipped["severity"], "warning");
    assert_frame_range(&clipped["frame_range"], 0, 1);
    let corner = find_issue(&data, "out_of_safe_area", "corner_text");
    assert_eq!(corner["severity"], "warning");
    assert_eq!(corner["fix"]["action"], "move_inside_safe_area");
    assert_eq!(corner["fix"]["margin_fraction"], 0.05);
    let logo_issue = find_issue(&data, "out_of_safe_area", "logo_badge");
    assert_eq!(logo_issue["severity"], "warning");
    assert!(
        !issues
            .iter()
            .any(|issue| issue["node"] == "hidden_rect"
                || issue["node"] == "plain_badge"),
        "hidden and non-text/non-logo nodes must not be reported: {data}"
    );
    assert_eq!(data["summary"]["errors"], 1);
    assert_eq!(data["summary"]["warnings"], 3);
    assert_eq!(data["summary"]["by_code"]["out_of_safe_area"], 2);
    ninocut_schemas::validate_document("motion-qa", &data).expect("schema");
}

#[test]
fn m39_qa_overlap_excludes_containers_ancestors_and_matte_pairs() {
    let session = TestSession::new("m39-qa-overlap");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    project
        .scene
        .add_node(rect_node("pair_a", (40.0, 30.0), (40.0, 40.0), Color::WHITE))
        .unwrap();
    project
        .scene
        .add_node(rect_node("pair_b", (60.0, 40.0), (40.0, 40.0), Color::WHITE))
        .unwrap();

    let group_id = NodeId::new("container_group").expect("group id");
    let mut group = Node::group(group_id.clone());
    group.transform.position = Vec3::new(40.0, 100.0, 0.0);
    project.scene.add_node(group).unwrap();
    let mut group_a = rect_node("group_a", (0.0, 0.0), (20.0, 20.0), Color::WHITE);
    group_a.parent = Some(group_id.clone());
    project.scene.add_node(group_a).unwrap();
    let mut group_b = rect_node("group_b", (10.0, 5.0), (20.0, 20.0), Color::WHITE);
    group_b.parent = Some(group_id);
    project.scene.add_node(group_b).unwrap();

    let ancestor_id = NodeId::new("ancestor_rect").expect("ancestor id");
    project
        .scene
        .add_node(rect_node(
            "ancestor_rect",
            (200.0, 70.0),
            (80.0, 70.0),
            Color::WHITE,
        ))
        .unwrap();
    let mut child = rect_node("child_rect", (10.0, 10.0), (40.0, 40.0), Color::WHITE);
    child.parent = Some(ancestor_id);
    project.scene.add_node(child).unwrap();

    let layer_id = NodeId::new("matte_layer").expect("matte layer id");
    project
        .scene
        .add_node(rect_node(
            "matte_layer",
            (20.0, 140.0),
            (50.0, 30.0),
            Color::WHITE,
        ))
        .unwrap();
    project
        .scene
        .add_node(rect_node(
            "matte_target",
            (35.0, 145.0),
            (50.0, 30.0),
            Color::WHITE,
        ))
        .unwrap();
    let target_id = NodeId::new("matte_target").expect("target id");
    project
        .scene
        .update_node(&target_id, |node| {
            node.track_matte = Some(TrackMatte::new(layer_id));
            Ok(())
        })
        .expect("set track matte");

    let path = project_file(&session, "overlap.json", &project);
    let data = ok_data(&qa_command(&session, &path, &[], true));
    let issues = data["issues"].as_array().expect("issues");
    let overlaps: Vec<&Value> = issues
        .iter()
        .filter(|issue| issue["code"] == "overlap")
        .collect();
    assert_eq!(overlaps.len(), 2, "unexpected overlaps: {data}");
    assert_eq!(overlaps[0]["node"], "group_a");
    assert_eq!(overlaps[0]["nodes"], json!(["group_a", "group_b"]));
    assert_eq!(overlaps[0]["frame_range"]["start"], 0);
    assert_eq!(overlaps[0]["frame_range"]["end"], 1);
    assert_eq!(overlaps[1]["node"], "pair_a");
    assert_eq!(overlaps[1]["nodes"], json!(["pair_a", "pair_b"]));
    assert_eq!(overlaps[1]["fix"]["action"], "adjust_position_or_size");
    assert_eq!(overlaps[1]["details"]["priority"], "content_content");
    for issue in issues {
        let nodes = issue["nodes"].as_array().expect("nodes");
        for excluded in [
            "container_group",
            "ancestor_rect",
            "child_rect",
            "matte_target",
            "matte_layer",
        ] {
            assert!(
                !nodes.iter().any(|node| node == excluded),
                "excluded node {excluded} appeared in issue: {data}"
            );
        }
    }
    assert_eq!(data["summary"]["warnings"], 2);
    assert_eq!(data["summary"]["by_code"]["overlap"], 2);
    ninocut_schemas::validate_document("motion-qa", &data).expect("schema");
}

#[test]
fn m39_qa_text_hold_and_analytic_contrast_checks() {
    // Text hold: visible frames 0..7, invisible from frame 8 inside a 20-frame clip.
    let session = TestSession::new("m39-qa-text");
    let mut hold_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = hold_project.fps;
    hold_project
        .scene
        .add_node(text_node(
            "hold_text",
            "Hold",
            (100.0, 50.0),
            20.0,
            Color::WHITE,
        ))
        .unwrap();
    attach_clip(
        &mut hold_project.scene,
        fps,
        "hold_text",
        20,
        vec![opacity_channel(fps, &[(0, 1.0), (8, 0.0)])],
    );
    let hold_path = project_file(&session, "hold.json", &hold_project);
    let hold_data = ok_data(&qa_command(&session, &hold_path, &[], true));
    let hold_issue = find_issue(&hold_data, "text_hold", "hold_text");
    assert_eq!(hold_issue["severity"], "warning");
    assert_frame_range(&hold_issue["frame_range"], 0, 8);
    assert_eq!(hold_issue["fix"]["duration_frames"], 45);
    assert_eq!(hold_issue["details"]["estimated_duration_frames"], 8);
    assert_eq!(hold_issue["details"]["min_text_hold_frames"], 45);
    assert_eq!(hold_issue["details"]["short_intervals"], 1);
    assert_eq!(hold_data["summary"]["by_code"]["text_hold"], 1);
    ninocut_schemas::validate_document("motion-qa", &hold_data).expect("schema hold");

    let relaxed = ok_data(&qa_command(
        &session,
        &hold_path,
        &["--min-text-hold-frames", "8"],
        true,
    ));
    assert!(
        relaxed["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["code"] != "text_hold"),
        "hold duration 8 must not be shorter than threshold 8: {relaxed}"
    );
    let stricter = ok_data(&qa_command(
        &session,
        &hold_path,
        &["--min-text-hold-frames", "9"],
        true,
    ));
    assert_eq!(
        find_issue(&stricter, "text_hold", "hold_text")["fix"]["duration_frames"],
        9
    );

    // Contrast: white text on a white background fails; black text on white passes.
    let mut contrast_project = base_project(320.0, 180.0, Color::WHITE);
    contrast_project
        .scene
        .add_node(text_node(
            "bad_text",
            "Bad",
            (80.0, 40.0),
            18.0,
            Color::WHITE,
        ))
        .unwrap();
    contrast_project
        .scene
        .add_node(text_node(
            "good_text",
            "Good",
            (80.0, 100.0),
            18.0,
            Color::BLACK,
        ))
        .unwrap();
    let contrast_path = project_file(&session, "contrast.json", &contrast_project);
    let contrast_data = ok_data(&qa_command(&session, &contrast_path, &[], true));
    let bad = find_issue(&contrast_data, "low_contrast", "bad_text");
    assert_eq!(bad["severity"], "warning");
    assert_eq!(bad["fix"]["min_contrast_ratio"], 3.0);
    assert!(bad["details"]["min_contrast_ratio"].as_f64().unwrap() < 3.0);
    assert_eq!(bad["details"]["threshold"], 3.0);
    assert!(
        contrast_data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["node"] != "good_text"),
        "high-contrast text must not be reported: {contrast_data}"
    );
    assert_eq!(contrast_data["summary"]["by_code"]["low_contrast"], 1);
    ninocut_schemas::validate_document("motion-qa", &contrast_data).expect("schema contrast");

    // Gradient background: contrast is honestly skipped, not guessed.
    let mut gradient_project = base_project(320.0, 180.0, Color::WHITE);
    let mut gradient_rect = rect_node(
        "gradient_bg",
        (40.0, 40.0),
        (200.0, 80.0),
        Color::WHITE,
    );
    gradient_rect.material.fill = None;
    gradient_rect.material.fill_gradient = Some(Gradient::linear(
        0.0,
        vec![
            GradientStop {
                color: Color::WHITE,
                position: Some(0.0),
            },
            GradientStop {
                color: Color::BLACK,
                position: Some(1.0),
            },
        ],
    ));
    gradient_project.scene.add_node(gradient_rect).unwrap();
    gradient_project
        .scene
        .add_node(text_node(
            "gradient_text",
            "Grad",
            (80.0, 60.0),
            18.0,
            Color::WHITE,
        ))
        .unwrap();
    let gradient_path = project_file(&session, "gradient.json", &gradient_project);
    let gradient_data = ok_data(&qa_command(&session, &gradient_path, &[], true));
    assert!(
        gradient_data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["code"] != "low_contrast"),
        "gradient background contrast must be skipped: {gradient_data}"
    );
}

#[test]
fn m39_qa_low_contrast_marks_adjustment_scopes_not_evaluated() {
    let session = TestSession::new("m39-qa-adjust-contrast");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    project
        .scene
        .add_node(rect_node(
            "white_panel",
            (60.0, 30.0),
            (220.0, 120.0),
            Color::WHITE,
        ))
        .unwrap();
    project
        .scene
        .add_node(text_node("text", "Risk", (100.0, 60.0), 18.0, Color::BLACK))
        .unwrap();
    let mut grade = Node::adjustment_group(NodeId::new("grade").expect("grade id"));
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    project.scene.add_node(grade).unwrap();
    let path = project_file(&session, "adjust-contrast.json", &project);
    let data = ok_data(&qa_command(&session, &path, &[], true));
    let skipped = find_issue(&data, "low_contrast_not_evaluated", "text");
    assert_eq!(skipped["severity"], "info");
    assert!(skipped["details"]["reason"]
        .as_str()
        .expect("reason")
        .contains("grade"));
    assert!(
        data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["code"] != "low_contrast" || issue["node"] != "text"),
        "adjustment scope must not emit a confident low_contrast result: {data}"
    );
    assert_eq!(
        data["summary"]["by_code"]["low_contrast_not_evaluated"],
        1
    );
    assert_eq!(data["summary"]["infos"], 1);
    ninocut_schemas::validate_document("motion-qa", &data).expect("schema adjust contrast");
}

#[test]
fn m39_qa_text_hold_skips_open_start_intervals_and_reports_closed_short_holds() {
    let session = TestSession::new("m39-qa-hold-range");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    let fps = project.fps;
    project
        .scene
        .add_node(text_node("mid_hold_start", "Mid", (40.0, 40.0), 18.0, Color::WHITE))
        .unwrap();
    attach_clip(
        &mut project.scene,
        fps,
        "mid_hold_start",
        600,
        vec![opacity_channel(fps, &[(0, 1.0), (105, 0.0), (599, 0.0)])],
    );
    project
        .scene
        .add_node(text_node("long_visible", "Long", (40.0, 80.0), 18.0, Color::WHITE))
        .unwrap();
    attach_clip(
        &mut project.scene,
        fps,
        "long_visible",
        600,
        vec![opacity_channel(fps, &[(0, 1.0), (500, 0.0)])],
    );
    project
        .scene
        .add_node(text_node("short_inside", "Short", (40.0, 120.0), 18.0, Color::WHITE))
        .unwrap();
    attach_clip(
        &mut project.scene,
        fps,
        "short_inside",
        600,
        vec![opacity_channel(
            fps,
            &[(0, 0.0), (99, 0.0), (100, 1.0), (108, 0.0), (599, 0.0)],
        )],
    );
    let path = project_file(&session, "hold-range.json", &project);
    let data = ok_data(&qa_command(
        &session,
        &path,
        &["--frame-range", "100:130"],
        true,
    ));
    let issues = data["issues"].as_array().expect("issues");
    assert!(
        issues
            .iter()
            .all(|issue| !(issue["code"] == "text_hold"
                && (issue["node"] == "mid_hold_start" || issue["node"] == "long_visible"))),
        "holds that started before the checked range must not be reported as short: {data}"
    );
    let short = find_issue(&data, "text_hold", "short_inside");
    assert_eq!(short["severity"], "warning");
    assert_frame_range(&short["frame_range"], 100, 108);
    assert_eq!(short["details"]["estimated_duration_frames"], 8);
    assert_eq!(data["summary"]["by_code"]["text_hold"], 1);
    ninocut_schemas::validate_document("motion-qa", &data).expect("schema hold range");
}

#[test]
fn m39_qa_contrast_respects_ellipse_and_rounded_rect_geometry() {
    let session = TestSession::new("m39-qa-shape-contrast");
    let mut project = base_project(400.0, 200.0, Color::BLACK);
    let mut ellipse = Node::new(
        NodeId::new("ellipse_bg").expect("ellipse id"),
        NodeKind::Ellipse {
            radii: Vec2::new(60.0, 60.0),
        },
    );
    ellipse.transform.position = Vec3::new(40.0, 40.0, 0.0);
    ellipse.material.fill = Some(Color::WHITE);
    project.scene.add_node(ellipse).unwrap();
    project
        .scene
        .add_node(text_node(
            "inside_ellipse",
            "In",
            (85.0, 85.0),
            18.0,
            Color::WHITE,
        ))
        .unwrap();
    project
        .scene
        .add_node(text_node(
            "outside_ellipse",
            "Out",
            (44.0, 42.0),
            14.0,
            Color::WHITE,
        ))
        .unwrap();

    let mut rounded = Node::new(
        NodeId::new("rounded_bg").expect("rounded id"),
        NodeKind::Rect {
            size: Vec2::new(100.0, 100.0),
            corner_radii: CornerRadii::uniform(40.0),
        },
    );
    rounded.transform.position = Vec3::new(240.0, 40.0, 0.0);
    rounded.material.fill = Some(Color::WHITE);
    project.scene.add_node(rounded).unwrap();
    project
        .scene
        .add_node(text_node(
            "inside_rounded",
            "In",
            (278.0, 85.0),
            18.0,
            Color::WHITE,
        ))
        .unwrap();
    project
        .scene
        .add_node(text_node(
            "outside_rounded",
            "Out",
            (244.0, 42.0),
            14.0,
            Color::WHITE,
        ))
        .unwrap();

    let path = project_file(&session, "shape-contrast.json", &project);
    let data = ok_data(&qa_command(&session, &path, &[], true));
    let contrast_nodes: Vec<&str> = data["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|issue| issue["code"] == "low_contrast")
        .filter_map(|issue| issue["node"].as_str())
        .collect();
    assert!(contrast_nodes.contains(&"inside_ellipse"), "{data}");
    assert!(contrast_nodes.contains(&"inside_rounded"), "{data}");
    assert!(
        !contrast_nodes.contains(&"outside_ellipse"),
        "text at the bounding-box corner outside an ellipse must not get a confident low_contrast issue: {data}"
    );
    assert!(
        !contrast_nodes.contains(&"outside_rounded"),
        "text outside a rounded-rect corner must not get a confident low_contrast issue: {data}"
    );
    ninocut_schemas::validate_document("motion-qa", &data).expect("schema shape contrast");
}

#[test]
fn m39_qa_crowd_threshold_and_judder_checks() {
    let session = TestSession::new("m39-qa-motion");
    let mut crowd_project = base_project(360.0, 200.0, Color::BLACK);
    let fps = crowd_project.fps;
    for index in 0..9u64 {
        let id = format!("mover_{index}");
        let y = 10.0 + index as f32 * 20.0;
        crowd_project
            .scene
            .add_node(rect_node(
                &id,
                (20.0, y),
                (10.0, 10.0),
                Color::WHITE,
            ))
            .unwrap();
        attach_clip(
            &mut crowd_project.scene,
            fps,
            &id,
            20,
            vec![position_channel(fps, &[(0, (20.0, y)), (19, (100.0, y))])],
        );
    }
    let crowd_path = project_file(&session, "crowd.json", &crowd_project);
    let crowd_data = ok_data(&qa_command(&session, &crowd_path, &[], true));
    let crowd = find_code_issue(&crowd_data, "crowd");
    // Crowd issues are frame-level: node is null and nodes lists movers.
    assert_eq!(crowd["node"], Value::Null);
    assert_eq!(crowd["severity"], "warning");
    assert_eq!(crowd["details"]["max_moving_elements"], 9);
    assert_eq!(crowd["fix"]["crowd_threshold"], 8);
    assert_frame_range(&crowd["frame_range"], 0, 20);
    assert_eq!(crowd["nodes"].as_array().expect("nodes").len(), 9);
    assert_eq!(crowd["nodes"][0], "mover_0");
    assert_eq!(crowd["details"]["nodes_total"], 9);
    assert_eq!(crowd["details"]["nodes_truncated"], false);
    assert_eq!(crowd["details"]["transitions"], 19);
    assert!(crowd_data["issues"]
        .as_array()
        .unwrap()
        .iter()
        .all(|issue| issue["code"] != "judder"));
    ninocut_schemas::validate_document("motion-qa", &crowd_data).expect("schema crowd");

    let raised = ok_data(&qa_command(
        &session,
        &crowd_path,
        &["--crowd-threshold", "9"],
        true,
    ));
    assert!(
        raised["issues"]
            .as_array()
            .unwrap()
            .iter()
            .all(|issue| issue["code"] != "crowd"),
        "9 moving elements must not exceed threshold 9: {raised}"
    );

    // Abrupt stop after one fast frame triggers judder.
    let mut judder_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = judder_project.fps;
    judder_project
        .scene
        .add_node(rect_node("jerk", (20.0, 60.0), (20.0, 20.0), Color::WHITE))
        .unwrap();
    attach_clip(
        &mut judder_project.scene,
        fps,
        "jerk",
        20,
        vec![position_channel(
            fps,
            &[(0, (20.0, 60.0)), (1, (100.0, 60.0)), (20, (100.0, 60.0))],
        )],
    );
    let judder_path = project_file(&session, "judder.json", &judder_project);
    let judder_data = ok_data(&qa_command(&session, &judder_path, &[], true));
    let judder = find_issue(&judder_data, "judder", "jerk");
    assert_eq!(judder["severity"], "warning");
    assert_eq!(judder["fix"]["action"], "smooth_motion_or_add_easing");
    assert_eq!(judder["details"]["sample_frames"], json!([0, 1, 2]));
    assert!(judder["details"]["max_acceleration_px_per_s2"]
        .as_f64()
        .unwrap()
        >= 2000.0);
    assert!(range_contains(&judder["frame_range"], 2));
    assert!(judder["message"].as_str().unwrap().contains("px/s^2"));
    ninocut_schemas::validate_document("motion-qa", &judder_data).expect("schema judder");

    // Smooth linear motion does not trigger judder or flash.
    let mut smooth_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = smooth_project.fps;
    smooth_project
        .scene
        .add_node(rect_node("smooth", (20.0, 60.0), (20.0, 20.0), Color::WHITE))
        .unwrap();
    attach_clip(
        &mut smooth_project.scene,
        fps,
        "smooth",
        20,
        vec![position_channel(
            fps,
            &[(0, (20.0, 60.0)), (19, (100.0, 60.0))],
        )],
    );
    let smooth_path = project_file(&session, "smooth.json", &smooth_project);
    let smooth_data = ok_data(&qa_command(&session, &smooth_path, &[], true));
    assert!(
        smooth_data["issues"].as_array().unwrap().is_empty(),
        "smooth linear motion should not produce issues: {smooth_data}"
    );
}

#[test]
fn m39_qa_flash_opacity_and_color_changes() {
    let session = TestSession::new("m39-qa-flash");
    let mut opacity_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = opacity_project.fps;
    opacity_project
        .scene
        .add_node(rect_node(
            "flash_rect",
            (0.0, 0.0),
            (320.0, 180.0),
            Color::WHITE,
        ))
        .unwrap();
    attach_clip(
        &mut opacity_project.scene,
        fps,
        "flash_rect",
        20,
        vec![opacity_channel(fps, &[(0, 0.0), (1, 1.0), (2, 0.0)])],
    );
    let opacity_path = project_file(&session, "opacity.json", &opacity_project);
    let opacity_data = ok_data(&qa_command(&session, &opacity_path, &[], true));
    let flash = find_code_issue(&opacity_data, "flash");
    assert_eq!(flash["node"], Value::Null);
    assert_eq!(flash["nodes"], json!([]));
    assert_eq!(flash["severity"], "warning");
    assert_frame_range(&flash["frame_range"], 1, 2);
    assert_eq!(flash["details"]["kind"], "bright");
    assert_eq!(flash["details"]["peak_frame"], 1);
    assert_eq!(flash["details"]["previous_sample_frame"], 0);
    assert_eq!(flash["details"]["next_sample_frame"], 2);
    assert!(flash["details"]["max_delta"].as_f64().unwrap() >= 0.35);
    assert_eq!(flash["fix"]["action"], "spread_or_reduce_flash");
    assert!(flash["message"].as_str().unwrap().contains("not pixel-accurate"));
    assert_eq!(opacity_data["summary"]["by_code"]["flash"], 1);
    ninocut_schemas::validate_document("motion-qa", &opacity_data).expect("schema flash");

    // Smooth fade must not be reported as a flash.
    let mut fade_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = fade_project.fps;
    fade_project
        .scene
        .add_node(rect_node(
            "fade_rect",
            (0.0, 0.0),
            (320.0, 180.0),
            Color::WHITE,
        ))
        .unwrap();
    attach_clip(
        &mut fade_project.scene,
        fps,
        "fade_rect",
        20,
        vec![opacity_channel(fps, &[(0, 0.0), (19, 1.0)])],
    );
    let fade_path = project_file(&session, "fade.json", &fade_project);
    let fade_data = ok_data(&qa_command(&session, &fade_path, &[], true));
    assert!(
        fade_data["issues"].as_array().unwrap().is_empty(),
        "smooth fade must not be reported as a flash: {fade_data}"
    );

    // Full-frame color transient (red -> green -> red) is detected analytically.
    let mut color_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = color_project.fps;
    color_project
        .scene
        .add_node(rect_node(
            "color_flash",
            (0.0, 0.0),
            (320.0, 180.0),
            Color::WHITE,
        ))
        .unwrap();
    attach_clip(
        &mut color_project.scene,
        fps,
        "color_flash",
        20,
        vec![fill_color_channel(
            fps,
            &[
                (0, Color::new(1.0, 0.0, 0.0, 1.0)),
                (1, Color::new(0.0, 1.0, 0.0, 1.0)),
                (2, Color::new(1.0, 0.0, 0.0, 1.0)),
            ],
        )],
    );
    let color_path = project_file(&session, "color.json", &color_project);
    let color_data = ok_data(&qa_command(&session, &color_path, &[], true));
    let color_flash = find_code_issue(&color_data, "flash");
    assert_frame_range(&color_flash["frame_range"], 1, 2);
    assert!(color_flash["details"]["max_delta"].as_f64().unwrap() >= 0.35);
}

#[test]
fn m39_qa_frame_range_aggregation_sampling_caps_and_bounds_errors() {
    let session = TestSession::new("m39-qa-range");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    let fps = project.fps;
    project
        .scene
        .add_node(rect_node("jump", (100.0, 60.0), (20.0, 20.0), Color::WHITE))
        .unwrap();
    attach_clip(
        &mut project.scene,
        fps,
        "jump",
        20,
        vec![position_channel(
            fps,
            &[
                (0, (100.0, 60.0)),
                (4, (100.0, 60.0)),
                (5, (400.0, 60.0)),
                (9, (400.0, 60.0)),
                (10, (100.0, 60.0)),
                (19, (100.0, 60.0)),
            ],
        )],
    );
    let path = project_file(&session, "range.json", &project);

    let full = ok_data(&qa_command(&session, &path, &[], true));
    let offscreen = find_issue(&full, "offscreen", "jump");
    assert_frame_range(&offscreen["frame_range"], 5, 10);
    assert_eq!(full["summary"]["sampled_frames"], 20);
    assert_eq!(full["sampled_frames"].as_array().unwrap().len(), 20);
    assert_eq!(full["sampled_frames"][0], 0);
    assert_eq!(full["sampled_frames"][19], 19);
    ninocut_schemas::validate_document("motion-qa", &full).expect("schema range");

    let sub = ok_data(&qa_command(
        &session,
        &path,
        &["--frame-range", "6:9"],
        true,
    ));
    let sub_offscreen = find_issue(&sub, "offscreen", "jump");
    assert_frame_range(&sub_offscreen["frame_range"], 6, 9);
    assert_frame_range(&sub["frame_range"], 6, 9);
    assert_eq!(sub["sampled_frames"], json!([6, 7, 8]));
    assert_eq!(sub["summary"]["sampled_frames"], 3);

    let stepped = ok_data(&qa_command(
        &session,
        &path,
        &["--frame-range", "5:20", "--step", "2"],
        true,
    ));
    let stepped_offscreen = find_issue(&stepped, "offscreen", "jump");
    assert_frame_range(&stepped_offscreen["frame_range"], 5, 10);
    assert_eq!(stepped["step"], 2);
    assert_eq!(stepped["sampled_frames"], json!([5, 7, 9, 11, 13, 15, 17, 19]));
    assert_eq!(stepped["summary"]["sampled_frames"], 8);

    for extra in [
        vec!["--frame-range", "0:21"],
        vec!["--frame-range", "0:0"],
        vec!["--frame-range", "9:5"],
        vec!["--frame-range", "abc"],
        vec!["--frame-range", "0"],
    ] {
        let output = qa_command(&session, &path, &extra, true);
        error_envelope(&output, "invalid_argument");
    }

    // A 600-frame project samples at most 300 frames; explicit too-small steps fail.
    let mut long_project = base_project(320.0, 180.0, Color::BLACK);
    let fps = long_project.fps;
    long_project
        .scene
        .add_node(rect_node("long_mover", (20.0, 60.0), (10.0, 10.0), Color::WHITE))
        .unwrap();
    attach_clip(
        &mut long_project.scene,
        fps,
        "long_mover",
        600,
        vec![position_channel(
            fps,
            &[(0, (20.0, 60.0)), (599, (100.0, 60.0))],
        )],
    );
    let long_path = project_file(&session, "long.json", &long_project);
    let long_data = ok_data(&qa_command(&session, &long_path, &[], true));
    assert_eq!(long_data["frame_range"], json!({"start": 0, "end": 600}));
    assert_eq!(long_data["step"], 2);
    assert_eq!(long_data["sampled_frames"].as_array().unwrap().len(), 300);
    assert_eq!(long_data["sampled_frames"][0], 0);
    assert_eq!(long_data["sampled_frames"][299], 598);
    assert_eq!(long_data["summary"]["sampled_frames"], 300);
    assert_eq!(long_data["limits"]["max_sampled_frames"], 300);
    ninocut_schemas::validate_document("motion-qa", &long_data).expect("schema long");

    let too_fine = qa_command(&session, &long_path, &["--step", "1"], true);
    let error = error_envelope(&too_fine, "invalid_argument");
    assert!(
        error["error"]["message"]
            .as_str()
            .expect("error message")
            .contains("300"),
        "sample cap error should mention 300: {error}"
    );
    let explicit_ok = ok_data(&qa_command(&session, &long_path, &["--step", "2"], true));
    assert_eq!(explicit_ok["summary"]["sampled_frames"], 300);
    let step_three = ok_data(&qa_command(&session, &long_path, &["--step", "3"], true));
    assert_eq!(step_three["step"], 3);
    assert_eq!(step_three["summary"]["sampled_frames"], 200);
}

#[test]
fn m39_qa_max_issues_truncation_and_options_errors_read_only() {
    let session = TestSession::new("m39-qa-options");
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    for index in 0..5u64 {
        project
            .scene
            .add_node(rect_node(
                &format!("off_{index}"),
                (400.0 + index as f32 * 20.0, 300.0),
                (10.0, 10.0),
                Color::WHITE,
            ))
            .unwrap();
    }
    let path = project_file(&session, "many.json", &project);
    let malformed = session.root.join("malformed.json");
    std::fs::write(&malformed, "{ not valid json").unwrap();
    let before = snapshot_dir(&session.root);

    let all = ok_data(&qa_command(&session, &path, &[], true));
    let issues = all["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 5);
    assert_eq!(all["summary"]["issues_total"], 5);
    assert_eq!(all["summary"]["issues_returned"], 5);
    assert_eq!(all["summary"]["issues_omitted"], 0);
    assert_eq!(all["summary"]["errors"], 5);
    assert_eq!(all["summary"]["by_code"]["offscreen"], 5);
    assert_eq!(all["summary"]["truncated"], false);
    for (index, issue) in issues.iter().enumerate() {
        assert_eq!(issue["index"], index);
        assert_eq!(issue["node"], format!("off_{index}"));
    }

    let limited_output = qa_command(&session, &path, &["--max-issues", "2"], true);
    let limited = ok_data(&limited_output);
    let limited_issues = limited["issues"].as_array().unwrap();
    assert_eq!(limited_issues.len(), 2);
    assert_eq!(limited_issues[0]["node"], "off_0");
    assert_eq!(limited_issues[1]["node"], "off_1");
    assert_eq!(limited["summary"]["issues_total"], 5);
    assert_eq!(limited["summary"]["issues_returned"], 2);
    assert_eq!(limited["summary"]["issues_omitted"], 3);
    assert_eq!(limited["summary"]["errors"], 5);
    assert_eq!(limited["summary"]["by_code"]["offscreen"], 5);
    assert_eq!(limited["summary"]["truncated"], true);
    assert_eq!(limited["limits"]["max_issues"], 2);
    let limited_repeat = qa_command(&session, &path, &["--max-issues", "2"], true);
    assert_eq!(limited_output.stdout, limited_repeat.stdout);
    ninocut_schemas::validate_document("motion-qa", &limited).expect("schema truncated");

    let one = ok_data(&qa_command(&session, &path, &["--max-issues", "1"], true));
    assert_eq!(one["issues"].as_array().unwrap().len(), 1);
    assert_eq!(one["summary"]["issues_omitted"], 4);
    let max = ok_data(&qa_command(&session, &path, &["--max-issues", "1000"], true));
    assert_eq!(max["summary"]["issues_returned"], 5);
    assert_eq!(max["summary"]["truncated"], false);

    for extra in [
        vec!["--max-issues", "0"],
        vec!["--max-issues", "1001"],
        vec!["--step", "0"],
        vec!["--min-text-hold-frames", "0"],
        vec!["--crowd-threshold", "0"],
        vec!["--frame-range", "0:2"],
    ] {
        let output = qa_command(&session, &path, &extra, true);
        error_envelope(&output, "invalid_argument");
    }

    let human = qa_command(&session, &path, &["--max-issues", "2"], false);
    assert!(human.status.success());
    assert!(human.stderr.is_empty());
    let human_text = String::from_utf8_lossy(&human.stdout);
    assert!(human_text.contains("motion QA"));
    assert!(human_text.contains("omitted"));

    let missing = session.root.join("missing.json");
    let missing_output = qa_command(&session, &missing, &[], true);
    error_envelope(&missing_output, "not_found");

    let malformed_output = qa_command(&session, &malformed, &[], true);
    error_envelope(&malformed_output, "invalid_argument");

    // Invalid options on a malformed/missing project still fail typed before writes.
    let invalid_frame = qa_command(&session, &path, &["--frame-range", "bad"], true);
    error_envelope(&invalid_frame, "invalid_argument");

    let after = snapshot_dir(&session.root);
    assert_eq!(before, after, "project qa must be read-only and write no files");
}

#[test]
fn m39_qa_scene_evaluation_matches_node_evaluation() {
    let mut project = base_project(320.0, 180.0, Color::BLACK);
    let fps = project.fps;
    let root_id = NodeId::new("root").expect("root id");
    let mut root = Node::group(root_id.clone());
    root.transform.position = Vec3::new(10.0, 10.0, 0.0);
    project.scene.add_node(root).unwrap();
    let mut box_node = rect_node("box", (20.0, 20.0), (30.0, 20.0), Color::WHITE);
    box_node.parent = Some(root_id.clone());
    project.scene.add_node(box_node).unwrap();
    let mut label = text_node("label", "Hi", (40.0, 10.0), 14.0, Color::WHITE);
    label.parent = Some(root_id);
    project.scene.add_node(label).unwrap();
    attach_clip(
        &mut project.scene,
        fps,
        "root",
        10,
        vec![position_channel(
            fps,
            &[(0, (10.0, 10.0)), (9, (30.0, 20.0))],
        )],
    );
    attach_clip(
        &mut project.scene,
        fps,
        "box",
        10,
        vec![opacity_channel(fps, &[(0, 1.0), (9, 0.5)])],
    );
    attach_clip(
        &mut project.scene,
        fps,
        "label",
        10,
        vec![position_channel(fps, &[(0, (40.0, 10.0)), (9, (60.0, 10.0))])],
    );

    let renderer = SceneRenderer::new(Backend::Cpu).expect("renderer");
    for frame in [None, Some((0, fps)), Some((4, fps)), Some((7, fps))] {
        let scene_eval = renderer
            .evaluate_scene_at_frame(&project.scene, frame)
            .expect("scene evaluation");
        assert_eq!(scene_eval.len(), project.scene.node_count());
        for id in project.scene.preorder() {
            let single = renderer
                .evaluate_node_at_frame(&project.scene, &id, frame)
                .expect("node evaluation")
                .expect("node exists");
            assert_eq!(
                single,
                scene_eval.get(&id).expect("scene entry").clone(),
                "mismatch at {frame:?} for {id}"
            );
        }
        let missing = NodeId::new("missing").expect("missing id");
        assert!(renderer
            .evaluate_node_at_frame(&project.scene, &missing, frame)
            .expect("missing evaluation")
            .is_none());
    }
    let invalid_rate = FrameRate {
        numerator: 0,
        denominator: 1,
    };
    assert!(renderer
        .evaluate_scene_at_frame(&project.scene, Some((0, invalid_rate)))
        .is_err());
}