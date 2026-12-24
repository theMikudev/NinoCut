//! M40 HTML CSS borders v1: per-side solid/dashed/dotted borders,
//! deterministic patterns, segment cap, radius clipping, forced states,
//! materialization, and HTML frame semantic export.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::TextRenderer;

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("rate")
}

fn scene_with_html(name: &str, markup: &str, size: Vec2) -> (Scene, NodeId) {
    let mut scene = Scene::new(size.x, size.y, Color::BLACK).expect("scene");
    let host = id(name);
    scene
        .add_node(Node::new(host.clone(), NodeKind::html(markup, size)))
        .expect("html node");
    (scene, host)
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

fn assert_gpu_parity(scene: &Scene, cpu: &Frame, label: &str) {
    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let rendered = gpu
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("GPU render");
    assert_eq!(rendered.backend, Backend::Gpu, "{label}: {:?}", rendered.warnings);
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "gpu_cpu_fallback"),
        "{label}: GPU fell back to CPU: {:?}",
        rendered.warnings
    );
    assert_eq!(cpu.width(), rendered.frame.width(), "{label}: width");
    assert_eq!(cpu.height(), rendered.frame.height(), "{label}: height");
    for (index, (actual, expected)) in rendered
        .frame
        .pixels()
        .chunks_exact(4)
        .zip(cpu.pixels().chunks_exact(4))
        .enumerate()
    {
        for channel in 0..4 {
            let diff = actual[channel].abs_diff(expected[channel]);
            assert!(
                diff <= 8,
                "{label}: channel {channel} differs by {diff} at pixel {index} ({actual:?} vs {expected:?})"
            );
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

fn border_warnings(rendered: &RenderedFrame) -> Vec<&str> {
    rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "html_border")
        .map(|warning| warning.message.as_str())
        .collect()
}

#[test]
fn per_side_solid_borders_render_widths_colors_and_joins_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:80px;height:60px;background:#000000;border-top:6px solid #ff0000;border-right:4px solid #00ff00;border-bottom:2px solid #0000ff;border-left:8px solid #ffff00"></div></body>"#;
    let (scene, _) = scene_with_html("borders-sides", markup, Vec2::new(100.0, 80.0));
    let rendered = render_cpu(&scene);
    assert!(
        border_warnings(&rendered).is_empty(),
        "supported per-side borders must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Border box is 92x68: top/bottom own full width, left/right span between.
    assert_pixel_near(frame, 46, 3, [255, 0, 0, 255], 2, "top red");
    assert_pixel_near(frame, 2, 2, [255, 0, 0, 255], 2, "top-left join owned by top");
    assert_pixel_near(frame, 4, 30, [255, 255, 0, 255], 2, "left yellow");
    assert_pixel_near(frame, 90, 30, [0, 255, 0, 255], 2, "right green");
    assert_pixel_near(frame, 46, 67, [0, 0, 255, 255], 2, "bottom blue");
    assert_pixel_near(frame, 46, 7, [0, 0, 0, 255], 2, "content black");
    assert_pixel_near(frame, 46, 34, [0, 0, 0, 255], 2, "center black");
    assert_gpu_parity(&scene, frame, "per-side solid borders");
}

#[test]
fn dashed_and_dotted_borders_use_deterministic_patterns_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:80px;height:40px;background:#000000;border-top:4px dashed #ff0000;border-bottom:4px dotted #00ff00;border-left:2px dashed #0000ff"></div></body>"#;
    let (scene, _) = scene_with_html("borders-pattern", markup, Vec2::new(96.0, 64.0));
    let first = render_cpu(&scene);
    assert!(
        border_warnings(&first).is_empty(),
        "supported patterns must not warn: {:?}",
        first.warnings
    );
    let frame = &first.frame;
    // Top dashed w=4: dash=12, gap=4, period=16 starting at x=0.
    assert_pixel_near(frame, 5, 2, [255, 0, 0, 255], 2, "top dash");
    assert_pixel_near(frame, 14, 2, [0, 0, 0, 255], 2, "top gap");
    assert_pixel_near(frame, 20, 2, [255, 0, 0, 255], 2, "top second dash");
    assert_pixel_near(frame, 46, 2, [0, 0, 0, 255], 2, "top third gap");
    // Bottom dotted w=4: square dots 4x4, gap=4, period=8 starting at x=0.
    assert_pixel_near(frame, 1, 46, [0, 255, 0, 255], 2, "bottom dot");
    assert_pixel_near(frame, 5, 46, [0, 0, 0, 255], 2, "bottom gap");
    assert_pixel_near(frame, 10, 46, [0, 255, 0, 255], 2, "bottom second dot");
    assert_pixel_near(frame, 13, 46, [0, 0, 0, 255], 2, "bottom second gap");
    // Left dashed w=2 spans y=4..44: dash=6, gap=2, period=8 starting at y=4.
    assert_pixel_near(frame, 1, 5, [0, 0, 255, 255], 2, "left dash");
    assert_pixel_near(frame, 1, 10, [0, 0, 0, 255], 2, "left gap");
    assert_gpu_parity(&scene, frame, "dashed/dotted patterns");
    let second = render_cpu(&scene);
    assert_eq!(first.frame.pixels(), second.frame.pixels(), "patterns must be deterministic");
}

#[test]
fn dashed_pattern_cap_scales_huge_sides_and_warns() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:4096px;height:10px;background:#000000;border-top:1px dotted #ff0000"></div></body>"#;
    let (scene, _) = scene_with_html("borders-cap", markup, Vec2::new(4096.0, 12.0));
    let rendered = render_cpu(&scene);
    let warnings = border_warnings(&rendered);
    assert!(
        warnings.iter().any(|message| message.contains("256")),
        "segment cap must warn with 256 limit: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Nominal period 2 would need 2048 dots; scaled period = 4096/256 = 16
    // with square dots of length 8 and gaps of 8.
    assert_pixel_near(frame, 7, 0, [255, 0, 0, 255], 2, "scaled dot");
    assert_pixel_near(frame, 8, 0, [0, 0, 0, 255], 2, "scaled gap");
    assert_pixel_near(frame, 16, 0, [255, 0, 0, 255], 2, "scaled second dot");
    assert_pixel_near(frame, 24, 0, [0, 0, 0, 255], 2, "scaled second gap");
    assert_gpu_parity(&scene, frame, "capped dotted border");
}

#[test]
fn rounded_mixed_borders_clip_to_rounded_rect_and_warn() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:40px;height:40px;background:#000000;border-left:8px solid #ff0000;border-right:8px solid #0000ff;border-radius:20px"></div></body>"#;
    let (scene, _) = scene_with_html("borders-rounded-mixed", markup, Vec2::new(64.0, 48.0));
    let rendered = render_cpu(&scene);
    let warnings = border_warnings(&rendered);
    assert!(
        warnings.iter().any(|message| message.contains("border-radius")),
        "rounded per-side approximation must warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Outer rounded rect is 56x40 with radius 20; the (0,0) corner is clipped.
    assert_pixel_near(frame, 0, 0, [0, 0, 0, 255], 2, "clipped rounded corner");
    assert_pixel_near(frame, 2, 2, [0, 0, 0, 255], 2, "clipped corner inside band");
    assert_pixel_near(frame, 4, 20, [255, 0, 0, 255], 2, "rounded left band");
    assert_pixel_near(frame, 51, 20, [0, 0, 255, 255], 2, "rounded right band");
    assert_gpu_parity(&scene, frame, "rounded mixed border mask");
}

#[test]
fn uniform_solid_rounded_border_has_no_warning_or_approximation() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:40px;height:40px;border:6px solid #ffffff;border-radius:12px"></div></body>"#;
    let (scene, _) = scene_with_html("borders-rounded-solid", markup, Vec2::new(64.0, 64.0));
    let rendered = render_cpu(&scene);
    assert!(
        border_warnings(&rendered).is_empty(),
        "uniform solid rounded borders must stay exact: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 26, 2, [255, 255, 255, 255], 2, "rounded ring top");
    assert_pixel_near(frame, 26, 26, [0, 0, 0, 255], 2, "rounded ring center");
    assert_pixel_near(frame, 1, 1, [0, 0, 0, 255], 2, "rounded ring corner clipped");
    assert_gpu_parity(&scene, frame, "uniform solid rounded border");
}

#[test]
fn none_hidden_and_zero_width_borders_paint_nothing_without_warnings() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:20px;height:20px;background:#000000;border:0px solid #ff0000"></div><div style="position:absolute;left:30px;top:0;width:20px;height:20px;background:#000000;border:6px solid #ff0000;border-style:hidden"></div><div style="position:absolute;left:60px;top:0;width:20px;height:20px;background:#000000;border-width:6px;border-style:none"></div></body>"#;
    let (scene, _) = scene_with_html("borders-none", markup, Vec2::new(100.0, 32.0));
    let rendered = render_cpu(&scene);
    assert!(
        rendered.warnings.is_empty(),
        "none/hidden/zero borders must not warn: {:?}",
        rendered.warnings
    );
    for (x, label) in [(10, "zero"), (40, "hidden"), (70, "none")] {
        assert_pixel_near(&rendered.frame, x, 10, [0, 0, 0, 255], 2, label);
    }
    assert_gpu_parity(&scene, &rendered.frame, "none/hidden borders");
}

#[test]
fn forced_hover_states_change_border_styles_and_pixels() {
    let markup = r#"<style>#card{width:60px;height:20px;background:#000000;border-top:4px dashed #ff0000;border-left:4px solid #00ff00}#card:hover{border-top-style:solid;border-top-color:#0000ff;border-left-color:#ffff00}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("borders-hover", markup, Vec2::new(80.0, 40.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("default render");
    assert!(
        border_warnings(&default).is_empty(),
        "default dashed border must not warn: {:?}",
        default.warnings
    );
    assert_pixel_near(&default.frame, 5, 1, [255, 0, 0, 255], 2, "default dash");
    assert_pixel_near(&default.frame, 14, 1, [0, 0, 0, 255], 2, "default gap");
    assert_pixel_near(&default.frame, 1, 10, [0, 255, 0, 255], 2, "default left solid");

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("hovered render");
    assert!(
        border_warnings(&hovered).is_empty(),
        "hovered solid border must not warn: {:?}",
        hovered.warnings
    );
    assert_pixel_near(&hovered.frame, 5, 1, [0, 0, 255, 255], 2, "hovered top solid");
    assert_pixel_near(&hovered.frame, 14, 1, [0, 0, 255, 255], 2, "hovered filled gap");
    assert_pixel_near(&hovered.frame, 1, 10, [255, 255, 0, 255], 2, "hovered left color");
}

#[test]
fn html_frame_semantic_export_emits_per_side_borders_and_parity() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:60px;height:40px;background:#000000;border-top:4px dashed #ff0000;border-right:2px solid #00ff00;border-bottom:3px dotted #0000ff;border-left:1px solid #ffff00;border-radius:8px}#card:hover{border-top-style:solid;border-top-color:#0000ff}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("borders-export", markup, Vec2::new(120.0, 80.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    let html = &default.html;
    assert!(html.contains("border-top:4px dashed rgba(255, 0, 0, 1);"), "{html}");
    assert!(html.contains("border-right:2px solid rgba(0, 255, 0, 1);"), "{html}");
    assert!(html.contains("border-bottom:3px dotted rgba(0, 0, 255, 1);"), "{html}");
    assert!(html.contains("border-left:1px solid rgba(255, 255, 0, 1);"), "{html}");
    assert!(html.contains("border-radius:8px;"), "{html}");
    assert!(!html.contains("border:4px"), "must emit per-side values: {html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "borders-export")
        .expect("host parity");
    let border_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.border")
        .expect("html.border feature");
    assert_eq!(border_feature.parity, HtmlParity::Approximate);
    assert!(border_feature.detail.contains("pattern"), "{}", border_feature.detail);
    assert!(border_feature.detail.contains("border-radius"), "{}", border_feature.detail);
    let pattern_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.border_pattern")
        .expect("html.border_pattern feature");
    assert_eq!(pattern_feature.parity, HtmlParity::Approximate);
    assert!(pattern_feature.detail.contains("deterministic"), "{}", pattern_feature.detail);

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(
        hovered
            .html
            .contains("border-top:4px solid rgba(0, 0, 255, 1);"),
        "{}",
        hovered.html
    );
    assert!(
        !hovered.html.contains("border-top:4px dashed rgba(255, 0, 0, 1);"),
        "{}",
        hovered.html
    );
}

#[test]
fn materialized_html_paints_per_side_and_pattern_borders_as_scene_nodes_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div id="card" style="width:60px;height:40px;background:#000000;border-top:6px solid #ff0000;border-right:4px dashed #00ff00;border-bottom:2px dotted #0000ff;border-left:8px solid #ffff00"></div></body>"#;
    let (mut scene, host) = scene_with_html("borders-materialize", markup, Vec2::new(96.0, 64.0));
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "supported bordered box must materialize without warnings: {warnings:?}"
    );
    assert!(created.iter().any(|node| node.as_str() == "html:card:border-0"));
    let top = scene.node(&id("html:card:border-0")).expect("top border node");
    let NodeKind::Rect { size, .. } = &top.kind else {
        panic!("expected rect border node");
    };
    assert_eq!((size.x, size.y), (72.0, 6.0));
    assert_eq!(top.material.fill, Some(Color::from_srgba8(255, 0, 0, 255)));
    let right = scene.node(&id("html:card:border-1")).expect("right dash node");
    let NodeKind::Rect { size, .. } = &right.kind else {
        panic!("expected rect border node");
    };
    assert_eq!((size.x, size.y), (4.0, 12.0));
    assert_eq!(right.transform.position.x, 68.0);
    assert_eq!(right.transform.position.y, 6.0);
    assert_eq!(right.material.fill, Some(Color::from_srgba8(0, 255, 0, 255)));
    // 1 top + 3 right dashes + 18 bottom dots + 1 left solid = 23 pieces.
    let left = scene
        .node(&id("html:card:border-22"))
        .expect("left border node");
    let NodeKind::Rect { size, .. } = &left.kind else {
        panic!("expected rect border node");
    };
    assert_eq!((size.x, size.y), (8.0, 40.0));
    assert_eq!(left.transform.position.x, 0.0);
    assert_eq!(left.transform.position.y, 6.0);
    assert_eq!(left.material.fill, Some(Color::from_srgba8(255, 255, 0, 255)));

    let rendered = render_cpu(&scene);
    assert_pixel_near(&rendered.frame, 10, 2, [255, 0, 0, 255], 2, "materialized top");
    assert_pixel_near(&rendered.frame, 70, 10, [0, 255, 0, 255], 2, "materialized right dash");
    assert_pixel_near(&rendered.frame, 70, 19, [0, 0, 0, 255], 2, "materialized right gap");
    assert_pixel_near(&rendered.frame, 3, 20, [255, 255, 0, 255], 2, "materialized left");
    assert_pixel_near(&rendered.frame, 1, 47, [0, 0, 255, 255], 2, "materialized bottom dot");
    assert_pixel_near(&rendered.frame, 3, 47, [0, 0, 0, 255], 2, "materialized bottom gap");
    assert_gpu_parity(&scene, &rendered.frame, "materialized borders");
}

#[test]
fn materialized_uniform_solid_rounded_border_uses_native_stroke_and_rounded_mixed_warns() {
    let rounded = r#"<body style="margin:0"><div id="ring" style="width:40px;height:40px;border:6px solid #ff0000;border-radius:12px"></div></body>"#;
    let (mut scene, host) = scene_with_html("borders-materialize-ring", rounded, Vec2::new(64.0, 64.0));
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (_, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize ring");
    assert!(warnings.is_empty(), "uniform rounded solid must materialize: {warnings:?}");
    let ring = scene.node(&id("html:ring:border")).expect("ring border node");
    assert_eq!(ring.material.fill, None);
    let stroke = ring.material.stroke.expect("native border stroke");
    assert_eq!(stroke.width, 6.0);
    assert_eq!(stroke.color, Color::from_srgba8(255, 0, 0, 255));
    let NodeKind::Rect { size, corner_radii } = &ring.kind else {
        panic!("expected rect ring node");
    };
    assert_eq!((size.x, size.y), (52.0, 52.0));
    assert_eq!(corner_radii.top_left, 12.0);
    let rendered = render_cpu(&scene);
    assert_pixel_near(&rendered.frame, 26, 2, [255, 0, 0, 255], 2, "materialized ring top");
    assert_pixel_near(&rendered.frame, 26, 26, [0, 0, 0, 255], 2, "materialized ring center");
    assert_pixel_near(&rendered.frame, 1, 1, [0, 0, 0, 255], 2, "materialized ring corner");
    assert_gpu_parity(&scene, &rendered.frame, "materialized rounded border stroke");

    let mixed = r#"<body style="margin:0"><div id="mixed" style="width:30px;height:30px;border-left:4px solid #ff0000;border-radius:6px"></div></body>"#;
    let (mut mixed_scene, mixed_host) =
        scene_with_html("borders-materialize-mixed", mixed, Vec2::new(48.0, 48.0));
    let (created, warnings) = materialize_html_report(&mut mixed_scene, &mixed_host, &text)
        .expect("materialize mixed");
    let warning = warnings
        .iter()
        .find(|warning| warning.code == "html_materialized_border_unsupported")
        .expect("rounded per-side materialization must warn");
    assert!(warning.message.contains("border-radius"), "{warning:?}");
    assert!(
        !created
            .iter()
            .any(|node| node.as_str().starts_with("html:mixed:border")),
        "unsupported rounded border must not create partial border nodes: {created:?}"
    );
}
