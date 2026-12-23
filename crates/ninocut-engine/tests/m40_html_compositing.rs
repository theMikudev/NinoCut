//! M40 HTML/group compositing fidelity: isolated composite groups for
//! opacity and blend modes, CSS element opacity grouping, materialized HTML
//! subtrees, and CPU/GPU renderer flatten isolation.

use ninocut_core::{BlendMode, Color, FrameRate, NodeId, Vec2, Vec3};
use ninocut_engine::{
    materialize_html_system, AssetMap, HtmlFrameExportOptions, HtmlParity, HtmlStates,
    RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene};

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("rate")
}

fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Color {
    Color::from_srgba8(red, green, blue, alpha)
}

fn black() -> Color {
    rgba(0, 0, 0, 255)
}

fn rect(name: &str, x: f32, y: f32, width: f32, height: f32, fill: Color) -> Node {
    let mut node = Node::rect(id(name), Vec2::new(width, height));
    node.transform.position = Vec3::new(x, y, 0.0);
    node.material.fill = Some(fill);
    node
}

fn render_cpu(scene: &Scene) -> RenderedFrame {
    SceneRenderer::new(Backend::Cpu)
        .expect("CPU renderer")
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
}

fn gpu_renderer() -> Option<SceneRenderer> {
    match SceneRenderer::new(Backend::Gpu) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            if std::env::var("NINOCUT_REQUIRE_GPU").as_deref() == Ok("1") {
                panic!("NINOCUT_REQUIRE_GPU=1 requires a 2D GPU adapter: {error}");
            }
            eprintln!("GPU unavailable, skipping GPU parity: {error}");
            None
        }
    }
}

fn assert_pixel_near(frame: &Frame, x: u32, y: u32, expected: [u8; 4], tolerance: u8, label: &str) {
    let actual = frame.pixel(x, y).expect("pixel inside frame");
    for channel in 0..4 {
        let diff = actual[channel].abs_diff(expected[channel]);
        assert!(
            diff <= tolerance,
            "{label}: pixel ({x},{y}) expected {expected:?}, got {actual:?}"
        );
    }
}

fn assert_frames_close(left: &Frame, right: &Frame, tolerance: u8, label: &str) {
    assert_eq!(left.width(), right.width(), "{label}: width");
    assert_eq!(left.height(), right.height(), "{label}: height");
    for (index, (actual, expected)) in left
        .pixels()
        .chunks_exact(4)
        .zip(right.pixels().chunks_exact(4))
        .enumerate()
    {
        for channel in 0..4 {
            let diff = actual[channel].abs_diff(expected[channel]);
            assert!(
                diff <= tolerance,
                "{label}: channel {channel} differs by {diff} at pixel {index} ({actual:?} vs {expected:?})"
            );
        }
    }
}

/// Render the scene on CPU and, when available, verify GPU parity within the
/// documented rounding tolerance. Returns the CPU frame for pixel assertions.
fn render_with_parity(scene: &Scene, label: &str) -> Frame {
    let cpu = render_cpu(scene);
    assert!(
        !cpu.warnings.iter().any(|warning| warning.code == "gpu_cpu_fallback"),
        "{label}: unexpected CPU fallback warning: {:?}",
        cpu.warnings
    );
    let Some(gpu) = gpu_renderer() else {
        return cpu.frame;
    };
    let gpu = gpu
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("GPU render");
    assert_eq!(gpu.backend, Backend::Gpu, "{label}: {:?}", gpu.warnings);
    assert!(
        !gpu.warnings.iter().any(|warning| warning.code == "gpu_cpu_fallback"),
        "{label}: GPU fell back to CPU: {:?}",
        gpu.warnings
    );
    assert_frames_close(&cpu.frame, &gpu.frame, 8, label);
    cpu.frame
}

fn group_opacity_scene() -> Scene {
    let mut scene = Scene::new(32.0, 32.0, black()).expect("scene");
    let group_id = id("group");
    let mut group = Node::group(group_id.clone());
    group.opacity = 0.5;
    scene.add_node(group).expect("group");
    for index in 0..2 {
        let mut child = rect(&format!("child-{index}"), 0.0, 0.0, 20.0, 20.0, rgba(255, 0, 0, 255));
        child.parent = Some(group_id.clone());
        scene.add_node(child).expect("child");
    }
    scene
}

#[test]
fn group_opacity_flattens_overlapping_children_cpu_gpu() {
    let scene = group_opacity_scene();
    let frame = render_with_parity(&scene, "group opacity");
    // Two opaque overlapping children flattened into one isolated group at
    // opacity 0.5 over black give sRGB ~188, not distributed per-layer ~225.
    assert_pixel_near(&frame, 10, 10, [188, 0, 0, 255], 8, "group opacity overlap");
}

#[test]
fn group_multiply_blend_applies_once_to_flattened_result_cpu_gpu() {
    let mut scene = Scene::new(32.0, 32.0, rgba(128, 128, 128, 255)).expect("scene");
    let group_id = id("group");
    let mut group = Node::group(group_id.clone());
    group.blend_mode = BlendMode::Multiply;
    scene.add_node(group).expect("group");
    let mut child = rect("child", 0.0, 0.0, 20.0, 20.0, rgba(188, 188, 188, 255));
    child.parent = Some(group_id);
    scene.add_node(child).expect("child");
    let frame = render_with_parity(&scene, "group multiply");
    // Multiply once over the mid-gray backdrop gives sRGB ~93; ignoring the
    // group blend would leave ~188 and double-applying it would give ~66.
    assert_pixel_near(&frame, 10, 10, [93, 93, 93, 255], 8, "group multiply once");
}

#[test]
fn leaf_html_node_blend_mode_applies_over_backdrop_cpu_gpu() {
    let mut scene = Scene::new(64.0, 32.0, rgba(128, 128, 128, 255)).expect("scene");
    let html_id = id("html-blend");
    let markup = r#"<body style="margin:0"><div style="width:32px;height:32px;background-color:#bcbcbc"></div></body>"#;
    let mut node = Node::new(
        html_id,
        NodeKind::html(markup, Vec2::new(64.0, 32.0)),
    );
    node.blend_mode = BlendMode::Screen;
    scene.add_node(node).expect("html node");
    let frame = render_with_parity(&scene, "leaf HTML screen");
    // Screen once over the mid-gray backdrop gives sRGB ~205; ignoring blend
    // gives ~188 and double-applying gives ~231.
    assert_pixel_near(&frame, 10, 10, [205, 205, 205, 255], 8, "leaf HTML screen once");
}

#[test]
fn css_element_opacity_flattens_overlapping_children_cpu_gpu() {
    let mut scene = Scene::new(64.0, 64.0, black()).expect("scene");
    let html_id = id("html-css-opacity");
    let markup = r#"<body style="margin:0"><div style="width:32px;height:32px;opacity:0.5;background-color:#ff0000"><div style="width:32px;height:32px;background-color:#ff0000"></div></div></body>"#;
    let node = Node::new(
        html_id,
        NodeKind::html(markup, Vec2::new(64.0, 64.0)),
    );
    scene.add_node(node).expect("html node");
    let frame = render_with_parity(&scene, "CSS element opacity");
    // Parent background plus overlapping child flatten to alpha 1 before the
    // element's 0.5 opacity: sRGB ~188 over black, not ~225.
    assert_pixel_near(&frame, 10, 10, [188, 0, 0, 255], 8, "CSS opacity overlap");
}

#[test]
fn leaf_html_node_opacity_stays_unchanged_for_single_box_and_flattens_overlap_cpu_gpu() {
    let mut single_scene = Scene::new(64.0, 64.0, black()).expect("single scene");
    let mut single = Node::new(
        id("html-single"),
        NodeKind::html(
            r#"<body style="margin:0"><div style="width:32px;height:32px;background-color:#ff0000"></div></body>"#,
            Vec2::new(64.0, 64.0),
        ),
    );
    single.opacity = 0.5;
    single_scene.add_node(single).expect("single html node");
    let single_frame = render_with_parity(&single_scene, "leaf HTML single opacity");
    assert_pixel_near(&single_frame, 10, 10, [188, 0, 0, 255], 8, "leaf single opacity");

    let mut overlap_scene = Scene::new(64.0, 64.0, black()).expect("overlap scene");
    let mut overlap = Node::new(
        id("html-overlap"),
        NodeKind::html(
            r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:32px;height:32px;background-color:#ff0000"></div><div style="position:absolute;left:0;top:0;width:32px;height:32px;background-color:#ff0000"></div></body>"#,
            Vec2::new(64.0, 64.0),
        ),
    );
    overlap.opacity = 0.5;
    overlap_scene.add_node(overlap).expect("overlap html node");
    let overlap_frame = render_with_parity(&overlap_scene, "leaf HTML overlap opacity");
    assert_pixel_near(&overlap_frame, 10, 10, [188, 0, 0, 255], 8, "leaf overlap opacity");
}

#[test]
fn materialized_html_subtree_opacity_and_blend_cpu_gpu() {
    let mut opacity_scene = Scene::new(64.0, 64.0, black()).expect("opacity scene");
    let html_id = id("materialized-opacity");
    let node = Node::new(
        html_id.clone(),
        NodeKind::html(
            r#"<body style="margin:0"><div style="width:32px;height:32px;opacity:0.5;background-color:#ff0000"><div style="width:32px;height:32px;background-color:#ff0000"></div></div></body>"#,
            Vec2::new(64.0, 64.0),
        ),
    );
    opacity_scene.add_node(node).expect("html node");
    let children = materialize_html_system(&mut opacity_scene, &html_id).expect("materialize");
    assert!(!children.is_empty(), "materialize must create scene children");
    let opacity_frame = render_with_parity(&opacity_scene, "materialized opacity");
    assert_pixel_near(&opacity_frame, 10, 10, [188, 0, 0, 255], 8, "materialized opacity overlap");

    let mut blend_scene = Scene::new(64.0, 32.0, rgba(128, 128, 128, 255)).expect("blend scene");
    let blend_html_id = id("materialized-blend");
    let mut blend_node = Node::new(
        blend_html_id.clone(),
        NodeKind::html(
            r#"<body style="margin:0"><div style="width:32px;height:32px;background-color:#bcbcbc"></div></body>"#,
            Vec2::new(64.0, 32.0),
        ),
    );
    blend_node.blend_mode = BlendMode::Multiply;
    blend_scene.add_node(blend_node).expect("html blend node");
    let blend_children =
        materialize_html_system(&mut blend_scene, &blend_html_id).expect("materialize blend");
    assert!(!blend_children.is_empty(), "materialize must create scene children");
    let blend_frame = render_with_parity(&blend_scene, "materialized multiply");
    assert_pixel_near(&blend_frame, 10, 10, [93, 93, 93, 255], 8, "materialized multiply once");
}

#[test]
fn group_flatten_isolation_keeps_descendant_multiply_inside_group_cpu_gpu() {
    let mut scene = Scene::new(32.0, 32.0, rgba(0, 0, 255, 255)).expect("scene");
    let outer_id = id("outer");
    scene.add_node(Node::group(outer_id.clone())).expect("outer group");
    let inner_id = id("inner");
    let mut inner = Node::group(inner_id.clone());
    inner.parent = Some(outer_id.clone());
    scene.add_node(inner).expect("inner group");
    let mut child = rect("multiply-child", 0.0, 0.0, 20.0, 20.0, rgba(255, 0, 0, 255));
    child.blend_mode = BlendMode::Multiply;
    child.parent = Some(inner_id);
    scene.add_node(child).expect("multiply child");
    let frame = render_with_parity(&scene, "group flatten isolation");
    // If either Normal group flattened, the Multiply child would blend against
    // the blue scene backdrop and turn black. Isolated, it blends against the
    // group's transparent buffer (multiply over transparent keeps source red)
    // and the Normal group composites red over blue.
    assert_pixel_near(&frame, 10, 10, [255, 0, 0, 255], 8, "descendant multiply isolation");
}

#[test]
fn html_frame_export_marks_composite_group_blend_and_opacity_parity() {
    let mut blend_scene = Scene::new(32.0, 32.0, rgba(128, 128, 128, 255)).expect("scene");
    let group_id = id("blend-group");
    let mut group = Node::group(group_id.clone());
    group.blend_mode = BlendMode::Multiply;
    blend_scene.add_node(group).expect("group");
    let mut child = rect("child", 0.0, 0.0, 20.0, 20.0, rgba(188, 188, 188, 255));
    child.parent = Some(group_id);
    blend_scene.add_node(child).expect("child");

    let renderer = SceneRenderer::new(Backend::Cpu).expect("renderer");
    let export = renderer
        .export_html_frame(
            &blend_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export");
    let group_parity = export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "blend-group")
        .expect("group parity");
    assert_eq!(group_parity.parity, HtmlParity::RasterFallback);
    assert!(group_parity
        .features
        .iter()
        .any(|feature| feature.feature == "hierarchy" && feature.parity == HtmlParity::RasterFallback));
    assert!(group_parity
        .features
        .iter()
        .any(|feature| feature.feature == "blend_mode" && feature.parity == HtmlParity::Approximate));

    let mut opacity_scene = Scene::new(32.0, 32.0, black()).expect("scene");
    let opacity_id = id("opacity-group");
    let mut opacity_group = Node::group(opacity_id.clone());
    opacity_group.opacity = 0.5;
    opacity_scene.add_node(opacity_group).expect("group");
    let mut opacity_child = rect("opacity-child", 0.0, 0.0, 20.0, 20.0, rgba(255, 0, 0, 255));
    opacity_child.parent = Some(opacity_id);
    opacity_scene.add_node(opacity_child).expect("child");
    let export = renderer
        .export_html_frame(
            &opacity_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("export opacity");
    let opacity_parity = export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "opacity-group")
        .expect("opacity parity");
    assert_eq!(opacity_parity.parity, HtmlParity::Approximate);
    assert!(opacity_parity
        .features
        .iter()
        .any(|feature| feature.feature == "opacity" && feature.parity == HtmlParity::Approximate));
}
