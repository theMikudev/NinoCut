//! CLI coverage for current-frame HTML export.

mod common;

use std::path::{Path, PathBuf};

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, ClipId, ClipKind, Keyframe, PropertyPath, Timeline,
    TimelineClip, Track, TrackId, TrackKind, Transition, TransitionKind,
};
use ninocut_core::{AssetId, Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::Project;
use ninocut_render::Frame;
use ninocut_scene::{
    Effect, Gradient, GradientStop, Mask, MaskId, MaskShape, Node, NodeKind, PathCommand,
    PathFillRule, Scene,
};



fn animated_scene() -> Scene {
    let mut scene = Scene::new(32.0, 32.0, Color::from_srgba8(0, 0, 0, 255)).expect("scene");
    let id = NodeId::new("box").expect("node id");
    let mut node = Node::rect(id.clone(), Vec2::new(8.0, 8.0));
    node.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    scene.add_node(node).expect("add node");
    let duration = Time::new(1, 1).expect("duration");
    let channel = AnimationChannel::new(
        PropertyPath::Position,
        vec![
            Keyframe::new(Time::ZERO, AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0))),
            Keyframe::new(
                duration,
                AnimValue::vec3(Vec3::new(16.0, 8.0, 0.0)),
            ),
        ],
    )
    .expect("channel");
    let mut clip = AnimationClip::new(ClipId::new("move").expect("clip id"), "move", duration)
        .expect("clip");
    clip.add_channel(channel).expect("add channel");
    scene.attach_animation(&id, clip).expect("attach");
    scene
}

fn write_scene(root: &Path) -> PathBuf {
    let path = root.join("scene.json");
    std::fs::write(
        &path,
        animated_scene().to_json_pretty().expect("serialize scene"),
    )
    .expect("write scene");
    path
}

#[test]
fn export_html_exports_requested_frame_with_animation_metadata() {
    let session = common::TestSession::new("html-frame");
    let root = session.root.clone();
    let scene = write_scene(&root);
    let output = root.join("frame-15.html");
    let result = session.run_session_json(&[
        "project",
        "export-html",
        "--project",
        scene.to_str().expect("scene path"),
        "--output",
        output.to_str().expect("output path"),
        "--frame",
        "15",
        "--fps",
        "30",
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    let data = &result["data"];
    assert_eq!(data["schema"], "ninocut.htmlframe/v1");
    assert_eq!(data["frame"], 15);
    assert_eq!(data["fps"], "30/1");
    assert_eq!(data["time"]["numerator"], 1);
    assert_eq!(data["time"]["denominator"], 2);
    assert_eq!(data["width"], 32);
    assert_eq!(data["height"], 32);
    assert_eq!(data["backend"], "cpu");
    assert_eq!(data["nodes"], 1);
    assert_eq!(data["overlays"], 0);
    assert_eq!(data["scene_hash"], animated_scene().content_hash_hex().expect("hash"));
    assert!(data["bytes"].as_u64().expect("bytes") > 0);
    assert_eq!(data["parity"]["exact"], 1);
    assert_eq!(data["parity"]["raster_fallback"], 0);
    assert!(data["warnings"].is_array());
    let html = std::fs::read_to_string(&output).expect("export file");
    assert!(html.contains("data-node-id=\"box\""));
    assert!(html.contains("data-frame=\"15\""));
    assert!(!html.contains("<script"));
    assert!(html.contains("\"property\":\"transform.position\""));
    assert!(html.contains("\"linear_progress\":0.5"));
    assert!(html.contains("\"frame\":30"));
    assert_eq!(data["bytes"].as_u64().expect("bytes"), html.len() as u64);
}

#[test]
fn export_html_defaults_to_frame_zero_and_default_frame_rate() {
    let session = common::TestSession::new("html-frame-default");
    let root = session.root.clone();
    let scene = write_scene(&root);
    let output = root.join("frame-0.html");
    let result = session.run_session_json(&[
        "project",
        "export-html",
        "--project",
        scene.to_str().expect("scene path"),
        "--output",
        output.to_str().expect("output path"),
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    assert_eq!(result["data"]["frame"], 0);
    assert_eq!(result["data"]["fps"], "30/1");
    assert_eq!(result["data"]["time"]["numerator"], 0);
    assert_eq!(result["data"]["time"]["denominator"], 1);
    assert!(output.is_file());
}

#[test]
fn export_html_integrates_m19_paths_gradients_masks_effects_and_timeline_metadata() {
    let session = common::TestSession::new("html-frame-m19");
    let root = session.root.clone();
    let mut project = Project::new("M19 HTML", 100.0, 60.0).expect("project");
    let frame_asset = AssetId::new("frame").expect("asset id");
    Frame::filled(80, 40, Color::from_srgba8(0, 0, 255, 255))
        .expect("frame")
        .save_png(&root.join("frame.png"))
        .expect("save asset");
    project.assets.insert(frame_asset.clone(), "frame.png".to_owned());

    let stops = vec![
        GradientStop {
            color: Color::from_srgba8(255, 0, 0, 255),
            position: Some(0.0),
        },
        GradientStop {
            color: Color::from_srgba8(0, 255, 0, 255),
            position: Some(1.0),
        },
    ];

    let vector_id = NodeId::new("vector").expect("node id");
    let mut vector = Node::new(
        vector_id,
        NodeKind::Path {
            commands: vec![
                PathCommand::MoveTo { to: Vec2::new(0.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(30.0, 0.0) },
                PathCommand::LineTo { to: Vec2::new(15.0, 20.0) },
                PathCommand::Close,
            ],
            closed: true,
            fill_rule: PathFillRule::NonZero,
        },
    );
    vector.transform.position = Vec3::new(40.0, 35.0, 0.0);
    vector.material.fill_gradient = Some(Gradient::linear(90.0, stops.clone()));
    project.scene.add_node(vector).expect("path node");

    let mut gradient_rect = Node::rect(NodeId::new("gradient-rect").expect("node id"), Vec2::new(20.0, 20.0));
    gradient_rect.transform.position = Vec3::new(35.0, 5.0, 0.0);
    gradient_rect.material.fill_gradient = Some(Gradient::linear(90.0, stops));
    project.scene.add_node(gradient_rect).expect("gradient rect");

    let mut effect_rect = Node::rect(NodeId::new("effect-rect").expect("node id"), Vec2::new(20.0, 20.0));
    effect_rect.transform.position = Vec3::new(65.0, 5.0, 0.0);
    effect_rect.material.fill = Some(Color::WHITE);
    effect_rect.effects = vec![
        Effect::ColorAdjust {
            brightness: 1.1,
            contrast: 0.9,
            saturation: 0.7,
        },
        Effect::Glow {
            color: Color::new(1.0, 0.8, 0.2, 0.8),
            radius: 3.0,
            intensity: 0.6,
        },
    ];
    project.scene.add_node(effect_rect).expect("effect rect");

    let mut masked_rect = Node::rect(NodeId::new("masked-rect").expect("node id"), Vec2::new(20.0, 20.0));
    masked_rect.transform.position = Vec3::new(5.0, 5.0, 0.0);
    masked_rect.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    masked_rect.masks.push(Mask::new(
        MaskId::new("half").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 20.0,
            corner_radius: 0.0,
        },
    ));
    project.scene.add_node(masked_rect).expect("masked rect");

    let fps = FrameRate::new(30, 1).expect("fps");
    project.fps = fps;
    let mut timeline =
        Timeline::new(fps, Time::new(3, 1).expect("duration")).expect("timeline");
    let v1 = TrackId::new("v1").expect("track id");
    let mut track = Track::new(v1.clone(), "Video", TrackKind::Video);
    track.gain = 0.5;
    track.pan = 0.25;
    track.solo = true;
    timeline.add_track(track).expect("track");
    let mut clip = TimelineClip::new(
        ClipId::new("img").expect("clip id"),
        "Image Clip",
        ClipKind::Image,
        Time::ZERO,
        Time::new(3, 1).expect("clip duration"),
    );
    clip.asset = Some(frame_asset);
    clip.gain = 0.8;
    clip.fade_in = Time::new(1, 2).expect("fade");
    clip.fade_out = Time::new(1, 2).expect("fade");
    clip.transition_in = Some(
        Transition::new(TransitionKind::Slide, Time::new(1, 1).expect("transition")).expect("transition"),
    );
    timeline.add_clip(&v1, clip).expect("clip");
    project.timeline = Some(timeline);
    let project_path = root.join("project.json");
    project.save(&project_path).expect("save project");

    let output = root.join("m19.html");
    let result = session.run_session_json(&[
        "project",
        "export-html",
        "--project",
        project_path.to_str().expect("project path"),
        "--output",
        output.to_str().expect("output path"),
        "--frame",
        "15",
        "--fps",
        "30",
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    let data = &result["data"];
    assert_eq!(data["frame"], 15);
    assert_eq!(data["time"]["numerator"], 1);
    assert_eq!(data["time"]["denominator"], 2);
    assert_eq!(data["parity"]["raster_fallback"], 4);
    assert_eq!(data["parity"]["approximate"], 1);
    assert_eq!(data["timeline"]["tracks"][0]["id"], "v1");
    assert_eq!(data["timeline"]["tracks"][0]["solo"], true);
    assert_eq!(data["timeline"]["active_video_clips"][0]["clip"], "img");
    assert_eq!(data["timeline"]["active_video_clips"][0]["transition"], "slide");
    assert_eq!(data["timeline"]["active_video_clips"][0]["transition_progress"], 0.5);
    assert_eq!(data["timeline"]["active_video_clips"][0]["fade_in"], serde_json::json!({"numerator": 1, "denominator": 2}));
    assert_eq!(data["timeline"]["active_video_clips"][0]["sampled_opacity"], 1.0);

    let html = std::fs::read_to_string(&output).expect("export file");
    assert!(html.contains("<svg data-part=\"paint\" data-kind=\"path\""));
    assert!(html.contains("url(#ng0f)"));
    assert!(html.contains("data-node-id=\"gradient-rect\""));
    assert!(html.contains("data-node-ref=\"gradient-rect\""));
    assert!(html.contains("data-node-ref=\"effect-rect\""));
    assert!(html.contains("data-node-ref=\"masked-rect\""));
    assert!(html.contains("data-timeline-clip=\"img\""));
    assert!(html.contains("\"kind\":\"slide\""));
    assert!(html.contains("\"fade_in\":{\"denominator\":2,\"numerator\":1}"));
    assert!(html.contains("data-timeline=\"true\""));
    assert!(html.contains("\"tracks\":["));
    assert!(!html.contains("<script"));
    assert!(!html.contains("http://") && !html.contains("https://"));
}


#[test]
fn export_html_reports_adjustment_scope_raster_fallback() {
    let session = common::TestSession::new("html-frame-adjustment");
    let root = session.root.clone();
    let mut project = Project::new("Adjustment HTML", 32.0, 16.0).expect("project");
    let lower_id = NodeId::new("lower").expect("node id");
    let mut lower = Node::rect(lower_id, Vec2::new(32.0, 16.0));
    lower.material.fill = Some(Color::from_srgba8(255, 0, 0, 255));
    project.scene.add_node(lower).expect("lower rect");
    let grade_id = NodeId::new("grade").expect("node id");
    let mut grade = Node::adjustment_group(grade_id);
    grade.effects.push(Effect::ColorAdjust {
        brightness: 0.5,
        contrast: 1.0,
        saturation: 1.0,
    });
    project.scene.add_node(grade).expect("adjustment");
    let project_path = root.join("adjustment-project.json");
    project.save(&project_path).expect("save project");
    let output = root.join("adjustment.html");

    let result = session.run_session_json(&[
        "project",
        "export-html",
        "--project",
        project_path.to_str().expect("project path"),
        "--output",
        output.to_str().expect("output path"),
        "--frame",
        "0",
        "--fps",
        "30",
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    let data = &result["data"];
    assert_eq!(data["schema"], "ninocut.htmlframe/v1");
    assert_eq!(data["frame"], 0);
    assert_eq!(data["nodes"], 2);
    assert_eq!(data["parity"]["raster_fallback"], 2);
    assert_eq!(data["parity"]["unsupported"], 0);
    assert_eq!(data["parity"]["exact"], 0);
    let warnings = data["warnings"].as_array().expect("warnings");
    assert!(
        warnings
            .iter()
            .all(|warning| warning["code"] != "adjustment_html_export_unsupported"),
        "stale adjustment warning: {warnings:?}"
    );

    let html = std::fs::read_to_string(&output).expect("export file");
    assert!(html.contains("data-node-id=\"lower\""));
    assert!(html.contains("data-node-id=\"grade\""));
    assert!(html.contains("data-adjustment-scope=\"true\""));
    assert!(html.contains("data-node-ref=\"grade\""));
    assert!(html.contains("src=\"data:image/png;base64,"));
    assert!(html.contains("\"adjustment\":true"));
    assert!(!html.contains("<script"));
    assert!(!html.contains("http://") && !html.contains("https://"));
}

fn create_file_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

#[test]
fn export_html_does_not_follow_precreated_temp_symlinks() {
    let session = common::TestSession::new("html-frame-symlink");
    let root = session.root.clone();
    let scene = write_scene(&root);
    let output = root.join("frame-safe.html");
    let victim = root.join("victim.txt");
    std::fs::write(&victim, b"victim untouched").unwrap();
    let legacy_temp = output.with_extension("html.tmp");
    if !create_file_symlink(&victim, &legacy_temp) {
        return;
    }
    let result = session.run_session_json(&[
        "project",
        "export-html",
        "--project",
        scene.to_str().expect("scene path"),
        "--output",
        output.to_str().expect("output path"),
        "--frame",
        "0",
        "--fps",
        "30",
        "--backend",
        "cpu",
        "--json",
    ]);
    assert_eq!(result["ok"], true, "export failed: {result}");
    assert_eq!(std::fs::read(&victim).unwrap(), b"victim untouched");
    assert!(std::fs::symlink_metadata(&legacy_temp)
        .unwrap()
        .file_type()
        .is_symlink());
    let html = std::fs::read_to_string(&output).expect("export file");
    assert!(html.contains("data-node-id=\"box\""));
}
