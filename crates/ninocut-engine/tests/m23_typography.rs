//! M23 typography, pivot rendering, animation paths, and evaluated bounds tests.

use ninocut_anim::{
    AnimValue, AnimationChannel, AnimationClip, AnimationSample, ClipId, Keyframe, PropertyPath,
};
use ninocut_core::{AssetId, Color, FrameRate, NodeId, Time, Vec2, Vec3};
use ninocut_engine::{
    apply_animation_sample, AssetMap, HtmlFrameExportOptions, HtmlStates, RenderOptions,
    SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{
    AnchorMode, CornerRadii, Effect, Gradient, GradientStop, ImageFit, Mask, MaskId, MaskShape,
    Node, NodeKind, PathCommand, PathFillRule, Scene, Stroke, StrokeGradient, TextBoxSize,
    TextStyle,
};
use ninocut_text::{FontBook, MAX_FONT_SIZE};
use serde_json::Value;

fn node_id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn asset_id(value: &str) -> AssetId {
    AssetId::new(value).expect("asset id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("frame rate")
}

fn renderer() -> SceneRenderer {
    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    SceneRenderer::with_font_book(Backend::Cpu, fonts).expect("renderer")
}

fn black() -> Color {
    Color::BLACK
}

fn red() -> Color {
    Color::from_srgba8(255, 0, 0, 255)
}

fn parse_comments(html: &str) -> (Value, Vec<Value>) {
    const MARKER: &str = "<!-- ninocut:";
    let mut frame = None;
    let mut nodes = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find(MARKER) {
        let after = &rest[start + MARKER.len()..];
        let end = after.find("-->").expect("comment closes");
        let payload = after[..end].trim();
        let (kind, json) = payload.split_once(' ').expect("typed comment payload");
        let value: Value = serde_json::from_str(json).expect("comment JSON parses");
        match kind {
            "frame" => frame = Some(value),
            "node" => nodes.push(value),
            other => panic!("unexpected metadata comment kind {other}"),
        }
        rest = &after[end + 3..];
    }
    (frame.expect("frame comment"), nodes)
}

fn node_meta<'a>(nodes: &'a [Value], id: &str) -> &'a Value {
    nodes
        .iter()
        .find(|node| node["id"] == id)
        .unwrap_or_else(|| panic!("missing node metadata for {id}"))
}

fn approx(value: &Value, expected: f64) {
    let actual = value.as_f64().unwrap_or_else(|| panic!("expected number, got {value}"));
    assert!(
        (actual - expected).abs() < 1.0e-4,
        "expected {expected}, got {actual}"
    );
}

fn lit_pixels(frame: &Frame, background: [u8; 4]) -> usize {
    frame
        .pixels()
        .chunks_exact(4)
        .filter(|pixel| *pixel != background)
        .count()
}

fn channel(path: PropertyPath, from: AnimValue, to: AnimValue) -> AnimationChannel {
    AnimationChannel::new(
        path,
        vec![
            Keyframe::new(Time::ZERO, from),
            Keyframe::new(Time::new(1, 1).expect("time"), to),
        ],
    )
    .expect("channel")
}

fn clip_with(channels: Vec<AnimationChannel>) -> AnimationClip {
    let mut clip = AnimationClip::new(
        ClipId::new("anim").expect("clip id"),
        "Anim",
        Time::new(1, 1).expect("duration"),
    )
    .expect("clip");
    for channel in channels {
        clip.add_channel(channel).expect("channel add");
    }
    clip
}

#[test]
fn text_warnings_are_distinct_detailed_and_deduplicated() {
    let renderer = renderer();

    let mut missing_scene = Scene::new(220.0, 80.0, black()).expect("scene");
    let missing_id = node_id("missing-font");
    let mut missing = Node::new(
        missing_id.clone(),
        NodeKind::Text {
            content: "Hello".to_owned(),
            style: TextStyle {
                font_family: "NinoCut Missing Family 12345".to_owned(),
                font_size: 20.0,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(200.0, 40.0))),
        },
    );
    missing.transform.position = Vec3::new(10.0, 10.0, 0.0);
    missing_scene.add_node(missing).expect("text node");
    let rendered = renderer
        .render(&missing_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let warning = rendered
        .warnings
        .iter()
        .find(|warning| warning.node.as_ref() == Some(&missing_id) && warning.code == "missing_font")
        .unwrap_or_else(|| panic!("missing_font warning expected, got {:?}", rendered.warnings));
    assert!(warning.message.contains("NinoCut Missing Family 12345"));
    assert!(warning.message.contains("fallback"));
    assert!(!rendered.warnings.iter().any(|warning| warning.code == "text_warning"));

    let mut glyph_scene = Scene::new(160.0, 60.0, black()).expect("scene");
    let glyph_id = node_id("missing-glyph");
    let mut glyph = Node::new(
        glyph_id.clone(),
        NodeKind::Text {
            content: "A\u{0378}B".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 20.0,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(140.0, 40.0))),
        },
    );
    glyph.transform.position = Vec3::new(10.0, 10.0, 0.0);
    glyph_scene.add_node(glyph).expect("text node");
    let rendered = renderer
        .render(&glyph_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let warning = rendered
        .warnings
        .iter()
        .find(|warning| warning.node.as_ref() == Some(&glyph_id) && warning.code == "missing_glyph")
        .unwrap_or_else(|| panic!("missing_glyph warning expected, got {:?}", rendered.warnings));
    assert!(warning.message.contains("U+0378"));
    assert!(warning.message.contains("paragraph 0"));
    assert!(warning.message.contains("Noto Sans"));

    let mut clip_scene = Scene::new(220.0, 80.0, black()).expect("scene");
    let clip_id = node_id("clipped");
    let mut clipped = Node::new(
        clip_id.clone(),
        NodeKind::Text {
            content: "one\ntwo\nthree".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 20.0,
                line_height: 1.2,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(200.0, 30.0))),
        },
    );
    clipped.transform.position = Vec3::new(10.0, 10.0, 0.0);
    clip_scene.add_node(clipped).expect("text node");
    let rendered = renderer
        .render(&clip_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    let warning = rendered
        .warnings
        .iter()
        .find(|warning| warning.node.as_ref() == Some(&clip_id) && warning.code == "text_truncated")
        .unwrap_or_else(|| panic!("text_truncated warning expected, got {:?}", rendered.warnings));
    assert!(warning.message.contains("clipped"));
    assert!(warning.message.contains('2'));

    let export = renderer
        .export_html_frame(
            &missing_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let missing_font_warnings = export
        .report
        .warnings
        .iter()
        .filter(|warning| warning.node.as_ref() == Some(&missing_id) && warning.code == "missing_font")
        .count();
    assert_eq!(missing_font_warnings, 1, "warnings must be deduplicated: {:?}", export.report.warnings);
    let (_, nodes) = parse_comments(&export.html);
    let meta = node_meta(&nodes, "missing-font");
    let meta_warnings = meta["warnings"].as_array().expect("node warnings");
    assert_eq!(
        meta_warnings
            .iter()
            .filter(|warning| warning["code"] == "missing_font")
            .count(),
        1,
        "node metadata warnings must be deduplicated: {meta_warnings:?}"
    );

}

#[test]
fn text_stroke_is_skipped_with_explicit_cpu_and_gpu_warning() {
    let build_scene = |gradient: bool| {
        let mut scene = Scene::new(140.0, 60.0, black()).expect("scene");
        let id = node_id("outlined-text");
        let mut text = Node::new(
            id.clone(),
            NodeKind::Text {
                content: "Outlined".to_owned(),
                style: TextStyle {
                    font_family: "Noto Sans".to_owned(),
                    font_size: 24.0,
                    color: Color::WHITE,
                    ..TextStyle::default()
                },
                box_size: Some(TextBoxSize::Fixed(Vec2::new(130.0, 40.0))),
            },
        );
        text.transform.position = Vec3::new(5.0, 10.0, 0.0);
        if gradient {
            text.material.stroke_gradient = Some(StrokeGradient {
                width: 3.0,
                gradient: Gradient::linear(
                    0.0,
                    vec![
                        GradientStop {
                            color: red(),
                            position: Some(0.0),
                        },
                        GradientStop {
                            color: Color::from_srgba8(0, 0, 255, 255),
                            position: Some(1.0),
                        },
                    ],
                ),
            });
        } else {
            text.material.stroke = Some(Stroke {
                color: red(),
                width: 3.0,
            });
        }
        scene.add_node(text).expect("text node");
        (scene, id)
    };
    let cpu = renderer();
    for gradient in [false, true] {
        let (scene, id) = build_scene(gradient);
        let rendered = cpu
            .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
            .expect("cpu render");
        let warning = rendered
            .warnings
            .iter()
            .find(|warning| {
                warning.node.as_ref() == Some(&id) && warning.code == "unsupported_stroke_on_text"
            })
            .unwrap_or_else(|| {
                panic!("expected unsupported_stroke_on_text warning, got {:?}", rendered.warnings)
            });
        assert!(warning.message.contains("text"));
        assert!(warning.message.contains("stroke"));
        assert!(!rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "unsupported_stroke"));
    }

    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    let gpu = match SceneRenderer::with_font_book(Backend::Gpu, fonts) {
        Ok(renderer) => renderer,
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU text stroke warning test: {error}");
            return;
        }
    };
    let (scene, id) = build_scene(false);
    let rendered = gpu
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("gpu render");
    assert_eq!(rendered.backend, Backend::Gpu, "{:?}", rendered.warnings);
    assert!(rendered.warnings.iter().any(|warning| {
        warning.node.as_ref() == Some(&id) && warning.code == "unsupported_stroke_on_text"
    }));
}

#[test]
fn auto_size_bounds_match_measured_layout_and_html_metadata() {
    let renderer = renderer();
    let mut scene = Scene::new(260.0, 160.0, black()).expect("scene");
    let auto_id = node_id("auto-text");
    let mut auto = Node::new(
        auto_id.clone(),
        NodeKind::Text {
            content: "NinoCut".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 24.0,
                line_height: 1.2,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: None,
        },
    );
    auto.transform.position = Vec3::new(10.0, 10.0, 0.0);
    scene.add_node(auto).expect("auto text");

    let fixed_id = node_id("fixed-text");
    let mut fixed = Node::new(
        fixed_id.clone(),
        NodeKind::Text {
            content: "NinoCut".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 24.0,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Fixed(Vec2::new(200.0, 80.0))),
        },
    );
    fixed.transform.position = Vec3::new(10.0, 70.0, 0.0);
    scene.add_node(fixed).expect("fixed text");

    let auto_eval = renderer
        .evaluate_node_at_frame(&scene, &auto_id, None)
        .expect("evaluate")
        .expect("node");
    assert!(auto_eval.text_metrics.is_some());
    let metrics = auto_eval.text_metrics.as_ref().expect("metrics");
    assert!(metrics.auto_size);
    assert_eq!(metrics.lines, 1);
    assert!((metrics.measured_height - 28.8).abs() < 0.1, "{metrics:?}");
    assert!(metrics.width > 0.0 && metrics.width < 200.0);
    assert_eq!(metrics.width, auto_eval.local_bounds.width);
    assert_eq!(metrics.height, auto_eval.local_bounds.height);
    assert!((auto_eval.local_bounds.height - 29.0).abs() < 0.01);

    let fixed_eval = renderer
        .evaluate_node_at_frame(&scene, &fixed_id, None)
        .expect("evaluate")
        .expect("node");
    assert_eq!(fixed_eval.local_bounds.width, 200.0);
    assert_eq!(fixed_eval.local_bounds.height, 80.0);
    let fixed_metrics = fixed_eval.text_metrics.as_ref().expect("metrics");
    assert!(!fixed_metrics.auto_size);
    assert_eq!(fixed_metrics.width, 200.0);

    let render_scene = {
        let mut scene = Scene::new(240.0, 80.0, black()).expect("scene");
        let mut node = Node::new(
            auto_id.clone(),
            NodeKind::Text {
                content: "NinoCut".to_owned(),
                style: TextStyle {
                    font_family: "Noto Sans".to_owned(),
                    font_size: 24.0,
                    color: Color::WHITE,
                    ..TextStyle::default()
                },
                box_size: Some(TextBoxSize::Auto),
            },
        );
        node.transform.position = Vec3::new(10.0, 10.0, 0.0);
        scene.add_node(node).expect("node");
        scene
    };
    let rendered = renderer
        .render(&render_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    assert!(rendered.warnings.is_empty(), "{:?}", rendered.warnings);
    let bounds = renderer
        .evaluate_node_at_frame(&render_scene, &auto_id, None)
        .expect("evaluate")
        .expect("node")
        .local_bounds;
    let background = rendered.frame.pixel(0, 0).expect("pixel");
    let mut visible = 0usize;
    for y in 0..rendered.frame.height() {
        for x in 0..rendered.frame.width() {
            if rendered.frame.pixel(x, y) != Some(background) {
                visible += 1;
                let fx = x as f32 + 0.5;
                let fy = y as f32 + 0.5;
                assert!(
                    fx >= bounds.x + 10.0 - 1.0
                        && fx <= bounds.x + 10.0 + bounds.width + 1.0
                        && fy >= bounds.y + 10.0 - 1.0
                        && fy <= bounds.y + 10.0 + bounds.height + 1.0,
                    "pixel {x},{y} outside measured bounds {bounds:?}"
                );
            }
        }
    }
    assert!(visible > 0, "auto text produced no pixels");

    let export = renderer
        .export_html_frame(
            &render_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_comments(&export.html);
    let meta = node_meta(&nodes, "auto-text");
    assert_eq!(meta["text"]["box_size"], "auto");
    approx(&meta["local_bounds"][2], bounds.width as f64);
    approx(&meta["local_bounds"][3], bounds.height as f64);
    assert_eq!(meta["text"]["metrics"]["auto_size"], true);
    assert_eq!(meta["text"]["metrics"]["lines"], 1);

    let empty_scene = {
        let mut scene = Scene::new(80.0, 40.0, black()).expect("scene");
        let mut node = Node::new(
            node_id("empty"),
            NodeKind::text(""),
        );
        node.kind = NodeKind::Text {
            content: String::new(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                ..TextStyle::default()
            },
            box_size: None,
        };
        scene.add_node(node).expect("node");
        scene
    };
    let empty_eval = renderer
        .evaluate_node_at_frame(&empty_scene, &node_id("empty"), None)
        .expect("evaluate")
        .expect("node");
    assert_eq!(empty_eval.local_bounds.width, 0.0);
    assert_eq!(empty_eval.local_bounds.height, 0.0);
    assert_eq!(empty_eval.world_bounds, None);
    let rendered = renderer
        .render(&empty_scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    assert_eq!(lit_pixels(&rendered.frame, [0, 0, 0, 255]), 0);

    let mut wrap_scene = Scene::new(160.0, 200.0, black()).expect("scene");
    let mut wrap = Node::new(
        node_id("wrapped"),
        NodeKind::Text {
            content: "The quick brown fox jumps over the lazy dog".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 18.0,
                max_width: Some(60.0),
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: Some(TextBoxSize::Auto),
        },
    );
    wrap.transform.position = Vec3::new(10.0, 10.0, 0.0);
    wrap_scene.add_node(wrap).expect("wrapped node");
    let wrapped = renderer
        .evaluate_node_at_frame(&wrap_scene, &node_id("wrapped"), None)
        .expect("evaluate")
        .expect("node");
    let metrics = wrapped.text_metrics.as_ref().expect("metrics");
    assert_eq!(wrapped.local_bounds.width, 60.0);
    assert!(metrics.lines > 1, "expected wrapping: {metrics:?}");
    assert!(wrapped.local_bounds.height >= metrics.measured_height);
}

#[test]
fn pivot_bounds_rendering_and_html_matrices_agree() {
    let renderer = renderer();
    let mut scene = Scene::new(140.0, 160.0, black()).expect("scene");
    let rect_id = node_id("pivot-rect");
    let mut rect = Node::rect(rect_id.clone(), Vec2::new(100.0, 40.0));
    rect.anchor_mode = AnchorMode::Pivot;
    rect.transform.anchor = Vec2::new(0.5, 0.5);
    rect.transform.position = Vec3::new(60.0, 50.0, 0.0);
    rect.material.fill = Some(red());
    scene.add_node(rect).expect("pivot rect");

    let legacy_id = node_id("legacy-rect");
    let mut legacy = Node::rect(legacy_id.clone(), Vec2::new(100.0, 40.0));
    legacy.transform.anchor = Vec2::new(0.5, 0.5);
    legacy.transform.position = Vec3::new(60.0, 130.0, 0.0);
    legacy.material.fill = Some(red());
    scene.add_node(legacy).expect("legacy rect");

    let group_id = node_id("pivot-group");
    let child_id = node_id("pivot-child");
    let mut group = Node::group(group_id.clone());
    group.anchor_mode = AnchorMode::Pivot;
    group.transform.anchor = Vec2::new(0.5, 0.5);
    group.transform.position = Vec3::new(120.0, 120.0, 0.0);
    group.transform.rotation = Vec3::new(0.0, 0.0, 90.0);
    scene.add_node(group).expect("group");
    let mut child = Node::rect(child_id.clone(), Vec2::new(20.0, 10.0));
    child.anchor_mode = AnchorMode::Pivot;
    child.transform.anchor = Vec2::new(0.5, 0.5);
    child.transform.position = Vec3::new(10.0, 0.0, 0.0);
    child.material.fill = Some(Color::from_srgba8(0, 255, 0, 255));
    child.parent = Some(group_id.clone());
    scene.add_node(child).expect("child");

    let eval = renderer
        .evaluate_node_at_frame(&scene, &rect_id, None)
        .expect("evaluate")
        .expect("rect");
    assert_eq!(eval.local_bounds, ninocut_core::Rect::new(-50.0, -20.0, 100.0, 40.0));
    let world = eval.world_bounds.expect("world bounds");
    assert!((world.x - 10.0).abs() < 1.0e-4);
    assert!((world.y - 30.0).abs() < 1.0e-4);
    assert!((world.width - 100.0).abs() < 1.0e-4);
    assert!((world.height - 40.0).abs() < 1.0e-4);
    assert_eq!(eval.visible_world_bounds, eval.world_bounds);
    assert_eq!(eval.anchor_mode, AnchorMode::Pivot);

    let child_eval = renderer
        .evaluate_node_at_frame(&scene, &child_id, None)
        .expect("evaluate")
        .expect("child");
    let child_world = child_eval.world_bounds.expect("child world");
    assert!((child_world.width - 10.0).abs() < 1.0e-4, "{child_world:?}");
    assert!((child_world.height - 20.0).abs() < 1.0e-4, "{child_world:?}");
    let scene_world = scene.world_bounds(&child_id).expect("scene bounds").expect("some");
    assert!((scene_world.x - child_world.x).abs() < 1.0e-4);
    assert!((scene_world.y - child_world.y).abs() < 1.0e-4);
    assert!((scene_world.width - child_world.width).abs() < 1.0e-4);
    assert!((scene_world.height - child_world.height).abs() < 1.0e-4);

    let rendered = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render");
    assert_eq!(rendered.frame.pixel(60, 50), Some([255, 0, 0, 255]));
    assert_eq!(rendered.frame.pixel(11, 31), Some([255, 0, 0, 255]));
    assert_eq!(rendered.frame.pixel(9, 30), Some([0, 0, 0, 255]));
    // Legacy double-anchor remains unchanged: its box spans x=-40..60, y=90..130.
    assert_eq!(rendered.frame.pixel(80, 50), Some([255, 0, 0, 255]));
    assert_eq!(rendered.frame.pixel(20, 120), Some([255, 0, 0, 255]));
    assert_eq!(rendered.frame.pixel(80, 120), Some([0, 0, 0, 255]));
    let green = rendered.frame.pixel(120, 130).expect("green pixel");
    assert!(green[1] > 200 && green[0] < 40 && green[2] < 40, "{green:?}");

    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_comments(&export.html);
    let meta = node_meta(&nodes, "pivot-rect");
    assert_eq!(meta["anchor_mode"], "pivot");
    approx(&meta["local_bounds"][0], -50.0);
    approx(&meta["local_bounds"][1], -20.0);
    approx(&meta["local_bounds"][2], 100.0);
    approx(&meta["local_bounds"][3], 40.0);
    approx(&meta["local_matrix"][4], 60.0);
    approx(&meta["local_matrix"][5], 50.0);
    approx(&meta["world_matrix"][4], 60.0);
    approx(&meta["world_matrix"][5], 50.0);
    assert!(
        export.html.contains("matrix(1,0,0,1,10,30)"),
        "pivot CSS matrix must place the box top-left at 10,30"
    );
}

#[test]
fn animated_typography_and_shape_paths_render_and_export() {
    let renderer = renderer();
    let mut scene = Scene::new(240.0, 120.0, black()).expect("scene");

    let rect_id = node_id("animated-rect");
    let mut rect = Node::rect(rect_id.clone(), Vec2::new(20.0, 20.0));
    rect.transform.position = Vec3::new(10.0, 10.0, 0.0);
    rect.material.fill = Some(red());
    rect.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 2.0,
    });
    scene.add_node(rect).expect("rect");
    scene
        .attach_animation(
            &rect_id,
            clip_with(vec![
                channel(
                    PropertyPath::Size,
                    AnimValue::vec2(Vec2::new(20.0, 20.0)),
                    AnimValue::vec2(Vec2::new(60.0, 40.0)),
                ),
                channel(
                    PropertyPath::CornerRadius,
                    AnimValue::scalar(0.0),
                    AnimValue::scalar(12.0),
                ),
                channel(
                    PropertyPath::StrokeWidth,
                    AnimValue::scalar(2.0),
                    AnimValue::scalar(8.0),
                ),
                channel(
                    PropertyPath::StrokeColor,
                    AnimValue::color(Color::WHITE),
                    AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
                ),
                channel(
                    PropertyPath::FillColor,
                    AnimValue::color(red()),
                    AnimValue::color(Color::from_srgba8(0, 0, 255, 255)),
                ),
            ]),
        )
        .expect("attach rect animation");

    let text_id = node_id("animated-text");
    let mut text = Node::new(
        text_id.clone(),
        NodeKind::Text {
            content: "Hi".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 20.0,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: None,
        },
    );
    text.transform.position = Vec3::new(120.0, 20.0, 0.0);
    scene.add_node(text).expect("text");
    scene
        .attach_animation(
            &text_id,
            clip_with(vec![
                channel(
                    PropertyPath::FontSize,
                    AnimValue::scalar(20.0),
                    AnimValue::scalar(40.0),
                ),
                channel(
                    PropertyPath::LetterSpacing,
                    AnimValue::scalar(0.0),
                    AnimValue::scalar(4.0),
                ),
                channel(
                    PropertyPath::StyleColor,
                    AnimValue::color(Color::WHITE),
                    AnimValue::color(Color::from_srgba8(0, 255, 255, 255)),
                ),
            ]),
        )
        .expect("attach text animation");

    let first_frame = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("render frame 0");
    let last_frame = renderer
        .render(&scene, &AssetMap::new(), 30, rate(), RenderOptions::default())
        .expect("render frame 30");
    assert_ne!(first_frame.frame.pixels(), last_frame.frame.pixels());

    let rect_eval = renderer
        .evaluate_node_at_frame(&scene, &rect_id, Some((30, rate())))
        .expect("evaluate")
        .expect("rect");
    assert_eq!(rect_eval.local_bounds.width, 60.0);
    assert_eq!(rect_eval.local_bounds.height, 40.0);
    let NodeKind::Rect { corner_radii, .. } = &rect_eval.node.kind else {
        panic!("rect kind changed");
    };
    assert_eq!(*corner_radii, CornerRadii::uniform(12.0));
    let stroke = rect_eval.node.material.stroke.expect("stroke");
    assert!((stroke.width - 8.0).abs() < 1.0e-4);
    let fill = rect_eval.node.material.fill.expect("fill");
    let fill_srgb = fill.to_srgba8();
    assert!(fill_srgb[2] > 240 && fill_srgb[0] < 15, "{fill_srgb:?}");
    let stroke_srgb = stroke.color.to_srgba8();
    assert!(stroke_srgb[1] > 240 && stroke_srgb[0] < 15, "{stroke_srgb:?}");

    assert_eq!(last_frame.frame.pixel(40, 30), Some([0, 0, 255, 255]));
    assert_eq!(last_frame.frame.pixel(10, 10), Some([0, 0, 0, 255]));
    let border = last_frame.frame.pixel(13, 30).expect("border pixel");
    assert!(border[1] > 240 && border[0] < 15, "{border:?}");
    assert!(
        last_frame
            .frame
            .pixels()
            .chunks_exact(4)
            .any(|pixel| pixel[1] > 220 && pixel[2] > 220 && pixel[0] < 40),
        "animated text color must be visible"
    );
    assert_eq!(last_frame.warnings, Vec::new(), "{:?}", last_frame.warnings);

    let text_eval = renderer
        .evaluate_node_at_frame(&scene, &text_id, Some((30, rate())))
        .expect("evaluate")
        .expect("text");
    let NodeKind::Text { style, .. } = &text_eval.node.kind else {
        panic!("text kind changed");
    };
    assert!((style.font_size - 40.0).abs() < 1.0e-4);
    assert!((style.letter_spacing - 4.0).abs() < 1.0e-4);
    let style_srgb = style.color.to_srgba8();
    assert!(style_srgb[1] > 240 && style_srgb[2] > 240 && style_srgb[0] < 15);
    let metrics = text_eval.text_metrics.as_ref().expect("metrics");
    assert!(metrics.auto_size);
    assert_eq!(text_eval.local_bounds.width, metrics.width);
    assert!((text_eval.local_bounds.height - 48.0).abs() < 0.01);

    let static_eval = renderer
        .evaluate_node_at_frame(&scene, &text_id, None)
        .expect("evaluate")
        .expect("text");
    assert!(static_eval.local_bounds.width < text_eval.local_bounds.width);
    let NodeKind::Text { style, .. } = &static_eval.node.kind else {
        panic!("text kind changed");
    };
    assert!((style.font_size - 20.0).abs() < 1.0e-4);

    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(30, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_comments(&export.html);
    let rect_meta = node_meta(&nodes, "animated-rect");
    approx(&rect_meta["local_bounds"][2], 60.0);
    approx(&rect_meta["local_bounds"][3], 40.0);
    assert_eq!(rect_meta["material"]["stroke"]["width"], 8.0);
    assert_eq!(rect_meta["material"]["stroke"]["color"]["srgb8"][1], 255);
    assert_eq!(rect_meta["material"]["fill"]["srgb8"][2], 255);
    assert!(export.html.contains("border-radius:12px"));
    let sampled = rect_meta["animation"]["sampled"]
        .as_array()
        .expect("sampled channels");
    assert!(sampled.iter().any(|entry| entry["property"] == "size"));
    let text_meta = node_meta(&nodes, "animated-text");
    approx(&text_meta["text"]["style"]["font_size"], 40.0);
    approx(&text_meta["text"]["style"]["letter_spacing"], 4.0);
    assert_eq!(text_meta["text"]["box_size"], "auto");
    approx(
        &text_meta["local_bounds"][2],
        text_eval.local_bounds.width as f64,
    );
    approx(
        &text_meta["local_bounds"][3],
        text_eval.local_bounds.height as f64,
    );
    let text_sampled = text_meta["animation"]["sampled"]
        .as_array()
        .expect("sampled channels");
    assert!(text_sampled
        .iter()
        .any(|entry| entry["property"] == "style.font_size"));
    assert!(text_sampled
        .iter()
        .any(|entry| entry["property"] == "style.color"));
}

#[test]
fn apply_animation_sample_covers_typed_paths_and_generic_compatibility() {
    let mut sample = AnimationSample::default();
    sample.insert(
        PropertyPath::Size,
        AnimValue::vec2(Vec2::new(80.0, 60.0)),
    );
    sample.insert(
        PropertyPath::CornerRadius,
        AnimValue::scalar(7.0),
    );
    sample.insert(
        PropertyPath::StrokeWidth,
        AnimValue::scalar(5.0),
    );
    sample.insert(
        PropertyPath::StrokeColor,
        AnimValue::color(red()),
    );

    let mut rect = Node::rect(node_id("rect"), Vec2::new(10.0, 10.0));
    rect.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 1.0,
    });
    apply_animation_sample(&mut rect, &sample);
    let NodeKind::Rect { size, corner_radii } = rect.kind else {
        panic!("rect kind");
    };
    assert_eq!(size, Vec2::new(80.0, 60.0));
    assert_eq!(corner_radii, CornerRadii::uniform(7.0));
    let stroke = rect.material.stroke.expect("stroke");
    assert_eq!(stroke.width, 5.0);
    assert_eq!(stroke.color, red());

    let mut ellipse = Node::new(node_id("ellipse"), NodeKind::ellipse(Vec2::new(5.0, 5.0)));
    apply_animation_sample(&mut ellipse, &sample);
    let NodeKind::Ellipse { radii } = ellipse.kind else {
        panic!("ellipse kind");
    };
    assert_eq!(radii, Vec2::new(40.0, 30.0));

    let mut image = Node::new(
        node_id("image"),
        NodeKind::Image {
            asset: asset_id("a.png"),
            size: Vec2::ONE,
            fit: ImageFit::Cover,
            corner_radii: CornerRadii::uniform(0.0),
        },
    );
    let mut video = Node::new(node_id("video"), NodeKind::video(asset_id("v.mp4"), Vec2::ONE));
    let mut html = Node::new(node_id("html"), NodeKind::html("<p>x</p>", Vec2::ONE));
    for node in [&mut image, &mut video, &mut html] {
        apply_animation_sample(node, &sample);
    }
    let NodeKind::Image { size, .. } = image.kind else { panic!() };
    assert_eq!(size, Vec2::new(80.0, 60.0));
    let NodeKind::Video { size, .. } = video.kind else { panic!() };
    assert_eq!(size, Vec2::new(80.0, 60.0));
    let NodeKind::Html { size, .. } = html.kind else { panic!() };
    assert_eq!(size, Vec2::new(80.0, 60.0));

    let mut fixed_text = Node::new(
        node_id("fixed-text"),
        NodeKind::Text {
            content: "x".to_owned(),
            style: TextStyle::default(),
            box_size: Some(TextBoxSize::Fixed(Vec2::new(20.0, 10.0))),
        },
    );
    let mut auto_text = Node::new(
        node_id("auto-text"),
        NodeKind::Text {
            content: "x".to_owned(),
            style: TextStyle::default(),
            box_size: Some(TextBoxSize::Auto),
        },
    );
    apply_animation_sample(&mut fixed_text, &sample);
    apply_animation_sample(&mut auto_text, &sample);
    let NodeKind::Text { box_size, .. } = fixed_text.kind else { panic!() };
    assert_eq!(box_size, Some(TextBoxSize::Fixed(Vec2::new(80.0, 60.0))));
    let NodeKind::Text { box_size, .. } = auto_text.kind else { panic!() };
    assert_eq!(box_size, Some(TextBoxSize::Auto));

    let mut path = Node::new(
        node_id("path"),
        NodeKind::Path {
            commands: vec![PathCommand::MoveTo { to: Vec2::ZERO }],
            closed: false,
            fill_rule: PathFillRule::NonZero,
        },
    );
    let before = path.kind.clone();
    apply_animation_sample(&mut path, &sample);
    assert_eq!(path.kind, before);

    // Clamping and sanitization.
    let mut negative = AnimationSample::default();
    negative.insert(
        PropertyPath::Size,
        AnimValue::vec2(Vec2::new(-10.0, -20.0)),
    );
    negative.insert(PropertyPath::StrokeWidth, AnimValue::scalar(-4.0));
    negative.insert(PropertyPath::FontSize, AnimValue::scalar(-3.0));
    negative.insert(PropertyPath::LetterSpacing, AnimValue::scalar(f32::NAN));
    let mut clamped = Node::rect(node_id("clamped"), Vec2::new(10.0, 10.0));
    clamped.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 3.0,
    });
    let mut clamped_text = Node::new(
        node_id("clamped-text"),
        NodeKind::Text {
            content: "x".to_owned(),
            style: TextStyle {
                font_size: 18.0,
                letter_spacing: 1.0,
                ..TextStyle::default()
            },
            box_size: None,
        },
    );
    apply_animation_sample(&mut clamped, &negative);
    apply_animation_sample(&mut clamped_text, &negative);
    let NodeKind::Rect { size, .. } = clamped.kind else { panic!() };
    assert_eq!(size, Vec2::new(0.0, 0.0));
    assert_eq!(clamped.material.stroke.expect("stroke").width, 0.0);
    let NodeKind::Text { style, .. } = clamped_text.kind else { panic!() };
    assert!(style.font_size > 0.0 && style.font_size <= MAX_FONT_SIZE);
    assert_eq!(style.letter_spacing, 1.0);

    let mut huge = AnimationSample::default();
    huge.insert(PropertyPath::FontSize, AnimValue::scalar(1.0e9));
    let mut huge_text = Node::new(node_id("huge"), NodeKind::text("x"));
    apply_animation_sample(&mut huge_text, &huge);
    let NodeKind::Text { style, .. } = huge_text.kind else { panic!() };
    assert_eq!(style.font_size, MAX_FONT_SIZE);

    // Text style and fill color behavior, including fill_gradient precedence.
    let mut color_sample = AnimationSample::default();
    color_sample.insert(
        PropertyPath::StyleColor,
        AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
    );
    color_sample.insert(
        PropertyPath::FillColor,
        AnimValue::color(red()),
    );
    let mut text = Node::new(node_id("text"), NodeKind::text("x"));
    apply_animation_sample(&mut text, &color_sample);
    let NodeKind::Text { style, .. } = &text.kind else { panic!() };
    assert_eq!(style.color, Color::from_srgba8(0, 255, 0, 255));
    assert_eq!(text.material.fill, Some(red()));

    let mut fill_only = AnimationSample::default();
    fill_only.insert(PropertyPath::FillColor, AnimValue::color(red()));
    let mut fill_text = Node::new(node_id("fill-text"), NodeKind::text("x"));
    apply_animation_sample(&mut fill_text, &fill_only);
    let NodeKind::Text { style, .. } = &fill_text.kind else { panic!() };
    assert_eq!(style.color, red());

    let mut gradient_text = Node::new(node_id("gradient-text"), NodeKind::text("x"));
    gradient_text.material.fill_gradient = Some(Gradient::linear(
        90.0,
        vec![GradientStop {
            color: red(),
            position: Some(0.0),
        }],
    ));
    apply_animation_sample(&mut gradient_text, &fill_only);
    let NodeKind::Text { style, .. } = &gradient_text.kind else { panic!() };
    assert_eq!(style.color, red());
    assert!(gradient_text.material.fill.is_none());

    // Gradient stroke width and solid stroke color behavior.
    let mut stroked = Node::rect(node_id("stroked"), Vec2::ONE);
    stroked.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 1.0,
    });
    stroked.material.stroke_gradient = Some(StrokeGradient {
        width: 2.0,
        gradient: Gradient::linear(0.0, Vec::new()),
    });
    stroked.material.stroke = None;
    apply_animation_sample(&mut stroked, &sample);
    assert!((stroked.material.stroke_gradient.expect("gradient").width - 5.0).abs() < 1.0e-4);

    // Generic channel compatibility.
    let mut generic = AnimationSample::default();
    generic.insert(
        PropertyPath::GenericScalar("stroke.width".to_owned()),
        AnimValue::scalar(6.0),
    );
    generic.insert(
        PropertyPath::GenericColor("stroke.color".to_owned()),
        AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
    );
    generic.insert(
        PropertyPath::GenericScalar("mask.focus.invert".to_owned()),
        AnimValue::scalar(0.75),
    );
    generic.insert(
        PropertyPath::GenericScalar("mask.focus.enabled".to_owned()),
        AnimValue::scalar(0.49),
    );
    let mut generic_rect = Node::rect(node_id("generic"), Vec2::ONE);
    generic_rect.material.stroke = Some(Stroke {
        color: Color::WHITE,
        width: 1.0,
    });
    generic_rect.masks.push(Mask::new(
        MaskId::new("focus").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            corner_radius: 0.0,
        },
    ));
    let mut generic_text = Node::new(node_id("generic-text"), NodeKind::text("x"));
    apply_animation_sample(&mut generic_rect, &generic);
    apply_animation_sample(&mut generic_text, &generic);
    assert_eq!(generic_rect.material.stroke.expect("stroke").width, 6.0);
    let stroke_srgb = generic_rect.material.stroke.expect("stroke").color.to_srgba8();
    assert!(stroke_srgb[1] > 240);
    assert!(generic_rect.masks[0].invert);
    assert!(!generic_rect.masks[0].enabled);
    assert_eq!(generic_text.kind, NodeKind::text("x"));

    let mut generic_style = AnimationSample::default();
    generic_style.insert(
        PropertyPath::GenericColor("style.color".to_owned()),
        AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
    );
    generic_style.insert(
        PropertyPath::GenericScalar("stroke_width".to_owned()),
        AnimValue::scalar(3.0),
    );
    generic_style.insert(
        PropertyPath::GenericScalar("mask.focus.enabled".to_owned()),
        AnimValue::scalar(0.5),
    );
    apply_animation_sample(&mut generic_rect, &generic_style);
    apply_animation_sample(&mut generic_text, &generic_style);
    assert_eq!(generic_rect.material.stroke.expect("stroke").width, 3.0);
    assert!(generic_rect.masks[0].enabled);
    let NodeKind::Text { style, .. } = generic_text.kind else { panic!() };
    assert!(style.color.to_srgba8()[1] > 240);

    // Existing generic gradient/effect/mask channels still apply.
    let mut existing = AnimationSample::default();
    existing.insert(
        PropertyPath::GenericColor("gradient.stop.0.color".to_owned()),
        AnimValue::color(Color::from_srgba8(0, 255, 0, 255)),
    );
    existing.insert(
        PropertyPath::GenericScalar("mask.focus.opacity".to_owned()),
        AnimValue::scalar(0.5),
    );
    let mut existing_node = Node::rect(node_id("existing"), Vec2::ONE);
    existing_node.material.fill_gradient = Some(Gradient::linear(
        0.0,
        vec![GradientStop {
            color: red(),
            position: Some(0.0),
        }],
    ));
    existing_node.masks.push(Mask::new(
        MaskId::new("focus").expect("mask id"),
        MaskShape::Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
            corner_radius: 0.0,
        },
    ));
    apply_animation_sample(&mut existing_node, &existing);
    let stop_color = existing_node
        .material
        .fill_gradient
        .expect("gradient")
        .stops[0]
        .color
        .to_srgba8();
    assert!(stop_color[1] > 240);
    assert_eq!(existing_node.masks[0].opacity, 0.5);
}

#[test]
fn evaluate_node_at_frame_handles_static_animated_groups_and_visibility() {
    let renderer = renderer();
    let mut scene = Scene::new(200.0, 140.0, black()).expect("scene");

    let anim_id = node_id("animated");
    let mut anim = Node::rect(anim_id.clone(), Vec2::new(20.0, 20.0));
    anim.transform.position = Vec3::new(10.0, 10.0, 0.0);
    anim.material.fill = Some(red());
    scene.add_node(anim).expect("anim");
    scene
        .attach_animation(
            &anim_id,
            clip_with(vec![
                channel(
                    PropertyPath::Position,
                    AnimValue::vec3(Vec3::new(0.0, 0.0, 0.0)),
                    AnimValue::vec3(Vec3::new(30.0, 20.0, 0.0)),
                ),
                channel(
                    PropertyPath::Size,
                    AnimValue::vec2(Vec2::new(20.0, 20.0)),
                    AnimValue::vec2(Vec2::new(40.0, 30.0)),
                ),
            ]),
        )
        .expect("attach");

    let fade_id = node_id("fade");
    let mut fade = Node::rect(fade_id.clone(), Vec2::new(10.0, 10.0));
    fade.transform.position = Vec3::new(100.0, 10.0, 0.0);
    scene.add_node(fade).expect("fade");
    scene
        .attach_animation(
            &fade_id,
            clip_with(vec![channel(
                PropertyPath::Opacity,
                AnimValue::scalar(1.0),
                AnimValue::scalar(0.0),
            )]),
        )
        .expect("attach fade");

    let group_id = node_id("group");
    let mut group = Node::group(group_id.clone());
    group.anchor_mode = AnchorMode::Pivot;
    group.transform.anchor = Vec2::new(0.5, 0.5);
    group.transform.position = Vec3::new(120.0, 90.0, 0.0);
    group.opacity = 0.5;
    scene.add_node(group).expect("group");
    let child_id = node_id("child");
    let mut child = Node::rect(child_id.clone(), Vec2::new(40.0, 20.0));
    child.anchor_mode = AnchorMode::Pivot;
    child.transform.anchor = Vec2::new(0.5, 0.5);
    child.transform.position = Vec3::new(0.0, 0.0, 0.0);
    child.parent = Some(group_id.clone());
    scene.add_node(child).expect("child");

    let text_id = node_id("label");
    let mut label = Node::new(
        text_id.clone(),
        NodeKind::Text {
            content: "Hi".to_owned(),
            style: TextStyle {
                font_family: "Noto Sans".to_owned(),
                font_size: 20.0,
                color: Color::WHITE,
                ..TextStyle::default()
            },
            box_size: None,
        },
    );
    label.transform.position = Vec3::new(10.0, 100.0, 0.0);
    scene.add_node(label).expect("label");
    scene
        .attach_animation(
            &text_id,
            clip_with(vec![channel(
                PropertyPath::FontSize,
                AnimValue::scalar(20.0),
                AnimValue::scalar(30.0),
            )]),
        )
        .expect("attach text");

    let static_anim = renderer
        .evaluate_node_at_frame(&scene, &anim_id, None)
        .expect("evaluate")
        .expect("node");
    assert!(static_anim.animated);
    assert_eq!(static_anim.local_bounds.width, 20.0);
    assert_eq!(static_anim.local_bounds.height, 20.0);
    assert_eq!(static_anim.world_bounds, Some(ninocut_core::Rect::new(10.0, 10.0, 20.0, 20.0)));

    let animated = renderer
        .evaluate_node_at_frame(&scene, &anim_id, Some((30, rate())))
        .expect("evaluate")
        .expect("node");
    assert_eq!(animated.node.transform.position, Vec3::new(30.0, 20.0, 0.0));
    assert_eq!(animated.local_bounds.width, 40.0);
    assert_eq!(animated.local_bounds.height, 30.0);
    let world = animated.world_bounds.expect("world");
    assert!((world.x - 30.0).abs() < 1.0e-4);
    assert!((world.y - 20.0).abs() < 1.0e-4);
    assert!((world.width - 40.0).abs() < 1.0e-4);
    assert!((world.height - 30.0).abs() < 1.0e-4);
    assert_eq!(animated.visible_world_bounds, animated.world_bounds);
    assert!(animated.effective_visible);
    assert!((animated.effective_opacity - 1.0).abs() < 1.0e-4);

    let faded = renderer
        .evaluate_node_at_frame(&scene, &fade_id, Some((30, rate())))
        .expect("evaluate")
        .expect("node");
    assert!(!faded.effective_visible);
    assert_eq!(faded.effective_opacity, 0.0);
    assert!(faded.world_bounds.is_some());
    assert_eq!(faded.visible_world_bounds, None);

    let group_eval = renderer
        .evaluate_node_at_frame(&scene, &group_id, None)
        .expect("evaluate")
        .expect("group");
    assert_eq!(group_eval.local_bounds.width, 0.0);
    let group_world = group_eval.world_bounds.expect("group world");
    assert!((group_world.x - 100.0).abs() < 1.0e-4);
    assert!((group_world.y - 80.0).abs() < 1.0e-4);
    assert!((group_world.width - 40.0).abs() < 1.0e-4);
    assert!((group_world.height - 20.0).abs() < 1.0e-4);
    assert!((group_eval.effective_opacity - 0.5).abs() < 1.0e-4);

    let child_eval = renderer
        .evaluate_node_at_frame(&scene, &child_id, None)
        .expect("evaluate")
        .expect("child");
    assert!((child_eval.effective_opacity - 0.5).abs() < 1.0e-4);
    assert!(child_eval.effective_visible);

    let text_static = renderer
        .evaluate_node_at_frame(&scene, &text_id, None)
        .expect("evaluate")
        .expect("text");
    let text_animated = renderer
        .evaluate_node_at_frame(&scene, &text_id, Some((30, rate())))
        .expect("evaluate")
        .expect("text");
    assert!(text_animated.local_bounds.width > text_static.local_bounds.width);
    assert!(text_animated.local_bounds.height > text_static.local_bounds.height);
    assert_eq!(
        text_animated.text_metrics.as_ref().expect("metrics").width,
        text_animated.local_bounds.width
    );

    assert!(renderer
        .evaluate_node_at_frame(&scene, &node_id("does-not-exist"), None)
        .expect("evaluate")
        .is_none());
}

#[test]
fn html_pivot_fallback_tile_is_positioned_at_the_pivot_box() {
    let renderer = renderer();
    let mut scene = Scene::new(120.0, 100.0, black()).expect("scene");
    let id = node_id("pivot-tile");
    let mut rect = Node::rect(id.clone(), Vec2::new(40.0, 20.0));
    rect.anchor_mode = AnchorMode::Pivot;
    rect.transform.anchor = Vec2::new(0.5, 0.5);
    rect.transform.position = Vec3::new(60.0, 50.0, 0.0);
    rect.material.fill = Some(red());
    rect.effects.push(Effect::Blur { radius: 0.0 });
    scene.add_node(rect).expect("rect");

    let export = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let (_, nodes) = parse_comments(&export.html);
    let meta = node_meta(&nodes, "pivot-tile");
    assert_eq!(meta["representation"], "raster_fallback");
    approx(&meta["local_bounds"][0], -20.0);
    approx(&meta["local_bounds"][1], -10.0);
    approx(&meta["local_bounds"][2], 40.0);
    approx(&meta["local_bounds"][3], 20.0);
    let marker = "data-node-ref=\"pivot-tile\"";
    let start = export.html.find(marker).expect("tile marker");
    let around = &export.html[start..];
    assert!(
        around.contains("left:40px;top:40px;width:40px;height:20px;"),
        "pivot fallback tile must be placed at the pivot box: {}",
        &around[..around.len().min(300)]
    );
}
