//! M40 CSS inset box-shadow v1: parsing-adjacent paint behavior, offsets,
//! spread, blur, alpha/order, clipping, rounded approximation warning, forced
//! states, materialization warning, and HTML frame semantic export.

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

fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
    frame.pixel(x, y).expect("pixel inside frame")
}

fn inset_warnings(rendered: &RenderedFrame) -> Vec<&str> {
    rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "html_box_shadow_inset")
        .map(|warning| warning.message.as_str())
        .collect()
}

#[test]
fn inset_box_shadow_paints_inside_border_box_only_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 8px #ff0000"></div></body>"#;
    let (scene, _) = scene_with_html("inset-basic", markup, Vec2::new(80.0, 64.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "rectangular inset box-shadow must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 5, 30, [0, 0, 0, 255], 2, "outside left unaffected");
    assert_pixel_near(frame, 55, 30, [0, 0, 0, 255], 2, "outside right unaffected");
    assert_pixel_near(frame, 13, 30, [255, 0, 0, 255], 2, "left inset band");
    assert_pixel_near(frame, 30, 13, [255, 0, 0, 255], 2, "top inset band");
    assert_pixel_near(frame, 47, 30, [255, 0, 0, 255], 2, "right inset band");
    assert_pixel_near(frame, 30, 47, [255, 0, 0, 255], 2, "bottom inset band");
    assert_pixel_near(frame, 19, 30, [255, 255, 255, 255], 2, "hole center-left");
    assert_pixel_near(frame, 30, 30, [255, 255, 255, 255], 2, "hole center");
    let second = render_cpu(&scene);
    assert_eq!(rendered.frame.pixels(), second.frame.pixels(), "inset rendering must be deterministic");
    assert_gpu_parity(&scene, frame, "inset box-shadow basic");
}

#[test]
fn inset_box_shadow_honors_offset_spread_and_negative_spread_cpu_gpu() {
    let markup = r#"<body style="margin:0">
        <div style="position:absolute;left:0;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 6px 0 0 #ff0000"></div>
        <div style="position:absolute;left:48px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 6px #ff0000"></div>
        <div style="position:absolute;left:96px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 -6px #ff0000"></div>
        <div style="position:absolute;left:144px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 12px #ff0000"></div>
        <div style="position:absolute;left:0;top:72px;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 6px 0 #ff0000"></div>
    </body>"#;
    let (scene, _) = scene_with_html("inset-geometry", markup, Vec2::new(200.0, 128.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "rectangular inset shadows must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // left: 6px 0 shifts the hole right, leaving a left band.
    assert_pixel_near(frame, 2, 20, [255, 0, 0, 255], 2, "x offset left band");
    assert_pixel_near(frame, 10, 20, [255, 255, 255, 255], 2, "x offset hole");
    assert_pixel_near(frame, 38, 20, [255, 255, 255, 255], 2, "x offset right is uncovered");
    // spread 6: 6px band on every side.
    assert_pixel_near(frame, 50, 20, [255, 0, 0, 255], 2, "spread 6 left band");
    assert_pixel_near(frame, 57, 20, [255, 255, 255, 255], 2, "spread 6 hole starts at 6px");
    assert_pixel_near(frame, 87, 20, [255, 0, 0, 255], 2, "spread 6 right band");
    assert_pixel_near(frame, 68, 2, [255, 0, 0, 255], 2, "spread 6 top band");
    // negative spread expands the hole past the border box: no shadow.
    assert_pixel_near(frame, 100, 20, [255, 255, 255, 255], 2, "negative spread left");
    assert_pixel_near(frame, 116, 20, [255, 255, 255, 255], 2, "negative spread center");
    assert_pixel_near(frame, 132, 20, [255, 255, 255, 255], 2, "negative spread right");
    // spread 12 produces a thicker band than spread 6.
    assert_pixel_near(frame, 153, 20, [255, 0, 0, 255], 2, "spread 12 band thicker");
    assert_pixel_near(frame, 164, 20, [255, 255, 255, 255], 2, "spread 12 hole");
    // y offset shifts the hole down, leaving a top band.
    assert_pixel_near(frame, 20, 74, [255, 0, 0, 255], 2, "y offset top band");
    assert_pixel_near(frame, 20, 90, [255, 255, 255, 255], 2, "y offset hole");
    assert_pixel_near(frame, 20, 110, [255, 255, 255, 255], 2, "y offset bottom uncovered");
    assert_pixel_near(frame, 45, 90, [0, 0, 0, 255], 2, "outside offset box");
    assert_gpu_parity(&scene, frame, "inset box-shadow geometry");
}

#[test]
fn inset_box_shadow_blur_softens_inside_edges_deterministically_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 8px #ff0000"></div></body>"#;
    let (scene, _) = scene_with_html("inset-blur", markup, Vec2::new(80.0, 64.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "blurred rectangular inset shadow must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 5, 30, [0, 0, 0, 255], 2, "outside blur box");
    let edge = pixel(frame, 10, 30);
    assert!(
        edge[0] > 240 && edge[1] > 20 && edge[1] < 245 && edge[2] > 20 && edge[2] < 245,
        "blur should produce a soft red-tinted edge inside the box: {edge:?}"
    );
    let top_edge = pixel(frame, 30, 10);
    assert!(
        top_edge[0] > 240 && top_edge[1] < 245 && top_edge[2] < 245,
        "blur should soften the top edge too: {top_edge:?}"
    );
    assert_pixel_near(frame, 30, 30, [255, 255, 255, 255], 2, "blur does not reach center");
    let second = render_cpu(&scene);
    assert_eq!(rendered.frame.pixels(), second.frame.pixels(), "inset blur must be deterministic");
    assert_gpu_parity(&scene, frame, "inset box-shadow blur");

    let clamped_markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:30px;height:30px;background:#ffffff;box-shadow:inset 0 0 300px #ff0000"></div></body>"#;
    let (clamped_scene, _) =
        scene_with_html("inset-blur-clamped", clamped_markup, Vec2::new(80.0, 64.0));
    let clamped = render_cpu(&clamped_scene);
    assert!(
        clamped
            .warnings
            .iter()
            .any(|warning| warning.code == "html_blur_clamped"),
        "oversized inset blur must report html_blur_clamped: {:?}",
        clamped.warnings
    );
    let blurred = pixel(&clamped.frame, 25, 25);
    assert!(
        blurred[0] > 240 && blurred[1] < 245,
        "clamped inset blur should still tint the box interior: {blurred:?}"
    );
    assert_gpu_parity(&clamped_scene, &clamped.frame, "inset box-shadow blur clamp");
}

#[test]
fn inset_box_shadow_multiple_shadows_paint_first_on_top_and_compose_alpha_cpu_gpu() {
    let markup = r#"<body style="margin:0">
        <div style="position:absolute;left:0;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 10px #ff0000, inset 0 0 0 10px #0000ff"></div>
        <div style="position:absolute;left:48px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 10px #0000ff, inset 0 0 0 10px #ff0000"></div>
        <div style="position:absolute;left:96px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 10px rgba(255, 0, 0, 0.5)"></div>
        <div style="position:absolute;left:144px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 10px rgba(255, 0, 0, 0.5), inset 0 0 0 10px rgba(0, 0, 255, 0.5)"></div>
        <div style="position:absolute;left:192px;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 10px rgba(0, 0, 255, 0.5), inset 0 0 0 10px rgba(255, 0, 0, 0.5)"></div>
    </body>"#;
    let (scene, _) = scene_with_html("inset-multiple", markup, Vec2::new(240.0, 64.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "rectangular inset shadows must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 4, 20, [255, 0, 0, 255], 2, "first red shadow on top");
    assert_pixel_near(frame, 20, 20, [255, 255, 255, 255], 2, "first box hole");
    assert_pixel_near(frame, 52, 20, [0, 0, 255, 255], 2, "first blue shadow on top");
    assert_pixel_near(frame, 68, 20, [255, 255, 255, 255], 2, "second box hole");
    assert_pixel_near(
        frame,
        100,
        20,
        [255, 188, 188, 255],
        4,
        "half-alpha red over white in linear light",
    );
    assert_pixel_near(frame, 116, 20, [255, 255, 255, 255], 2, "alpha shadow hole");
    let red_top = pixel(frame, 149, 20);
    let blue_top = pixel(frame, 197, 20);
    assert!(
        red_top[0] > red_top[2] + 15,
        "red-first translucent shadows must composite red above blue: {red_top:?}"
    );
    assert!(
        blue_top[2] > blue_top[0] + 15,
        "blue-first translucent shadows must composite blue above red: {blue_top:?}"
    );
    assert_gpu_parity(&scene, frame, "inset box-shadow multiple/alpha");
}

#[test]
fn inset_box_shadow_is_clipped_to_border_box_and_border_paints_over_it_cpu_gpu() {
    let markup = r#"<body style="margin:0">
        <div style="position:absolute;left:0;top:0;width:40px;height:40px;box-sizing:border-box;background:#ffffff;border:4px solid #00ff00;box-shadow:inset 0 0 0 10px #ff0000"></div>
        <div style="position:absolute;left:56px;top:0;width:24px;height:24px;background:#ffffff;box-shadow:inset 0 0 8px #ff0000"></div>
    </body>"#;
    let (scene, _) = scene_with_html("inset-clip", markup, Vec2::new(100.0, 64.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "rectangular inset shadows must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 2, 20, [0, 255, 0, 255], 2, "border covers inset shadow at edge");
    assert_pixel_near(frame, 6, 20, [255, 0, 0, 255], 2, "inset shadow visible inside border");
    assert_pixel_near(frame, 20, 20, [255, 255, 255, 255], 2, "content hole stays white");
    assert_pixel_near(frame, 20, 2, [0, 255, 0, 255], 2, "top border");
    assert_pixel_near(frame, 42, 20, [0, 0, 0, 255], 2, "outside border box");
    let blurred_edge = pixel(frame, 57, 12);
    assert!(
        blurred_edge[0] > 240 && blurred_edge[1] < 245,
        "blurred inset shadow tints inside the border box: {blurred_edge:?}"
    );
    assert_pixel_near(frame, 53, 12, [0, 0, 0, 255], 2, "blurred shadow clipped left");
    assert_pixel_near(frame, 84, 12, [0, 0, 0, 255], 2, "blurred shadow clipped right");
    assert_pixel_near(frame, 68, 12, [255, 255, 255, 255], 2, "blurred box center");
    assert_gpu_parity(&scene, frame, "inset box-shadow clipping/border");
}

#[test]
fn inset_box_shadow_rounded_corners_clip_and_warn_approximation_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:40px;height:40px;background:#ffffff;border-radius:12px;box-shadow:inset 0 0 0 12px #ff0000"></div></body>"#;
    let (scene, _) = scene_with_html("inset-rounded", markup, Vec2::new(80.0, 64.0));
    let rendered = render_cpu(&scene);
    let warnings = inset_warnings(&rendered);
    assert_eq!(
        warnings.len(),
        1,
        "rounded inset shadow must emit one html_box_shadow_inset approximation warning: {:?}",
        rendered.warnings
    );
    assert!(
        warnings[0].contains("inset") && warnings[0].contains("border-radius"),
        "rounded inset warning must name the approximation: {:?}",
        warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 11, 11, [0, 0, 0, 255], 2, "rounded corner clipped");
    assert_pixel_near(frame, 30, 12, [255, 0, 0, 255], 2, "rounded top inset band");
    assert_pixel_near(frame, 30, 30, [255, 255, 255, 255], 2, "rounded hole");
    assert_pixel_near(frame, 55, 30, [0, 0, 0, 255], 2, "outside rounded box");
    assert_gpu_parity(&scene, frame, "rounded inset box-shadow");
}

#[test]
fn outer_and_inset_box_shadows_paint_in_separate_layers_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:24px;height:24px;background:#ffffff;box-shadow:20px 0 0 #ff0000, inset 0 0 0 4px #0000ff"></div></body>"#;
    let (scene, _) = scene_with_html("inset-outer-mixed", markup, Vec2::new(100.0, 60.0));
    let rendered = render_cpu(&scene);
    assert!(
        inset_warnings(&rendered).is_empty(),
        "rectangular mixed shadows must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 11, 20, [0, 0, 255, 255], 2, "inset shadow over background");
    assert_pixel_near(frame, 22, 20, [255, 255, 255, 255], 2, "background hole");
    assert_pixel_near(frame, 45, 20, [255, 0, 0, 255], 2, "outer shadow behind box");
    assert_pixel_near(frame, 5, 20, [0, 0, 0, 255], 2, "outside unaffected");
    assert_gpu_parity(&scene, frame, "mixed outer/inset box-shadow");
}

#[test]
fn forced_hover_states_change_inset_box_shadow_pixels() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 0 #ff0000}#card:hover{box-shadow:inset 0 0 0 8px #0000ff}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("inset-hover", markup, Vec2::new(80.0, 64.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("default render");
    assert!(
        inset_warnings(&default).is_empty(),
        "default rectangular inset shadow must not warn: {:?}",
        default.warnings
    );
    assert_pixel_near(&default.frame, 2, 20, [255, 255, 255, 255], 2, "default no shadow band");
    assert_pixel_near(&default.frame, 20, 20, [255, 255, 255, 255], 2, "default center");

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
        inset_warnings(&hovered).is_empty(),
        "hovered rectangular inset shadow must not warn: {:?}",
        hovered.warnings
    );
    assert_pixel_near(&hovered.frame, 2, 20, [0, 0, 255, 255], 2, "hovered inset band");
    assert_pixel_near(&hovered.frame, 20, 20, [255, 255, 255, 255], 2, "hovered center");
}

#[test]
fn html_frame_semantic_export_emits_inset_box_shadow_and_parity() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:60px;height:40px;background:#ffffff;border-radius:8px;box-shadow:0 2px 4px #000000, inset 0 1px 0 #00ff00}#card:hover{box-shadow:inset 0 0 0 6px #0000ff}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("inset-export", markup, Vec2::new(120.0, 80.0));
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
    assert!(
        default.html.contains(
            "box-shadow:0px 2px 4px 0px rgba(0, 0, 0, 1), inset 0px 1px 0px 0px rgba(0, 255, 0, 1);"
        ),
        "semantic export must emit outer and inset shadows in source order: {}",
        default.html
    );
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "inset-export")
        .expect("host parity");
    let inset_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.box_shadow_inset")
        .expect("html.box_shadow_inset feature");
    assert_eq!(inset_feature.parity, HtmlParity::Approximate);
    assert!(inset_feature.detail.contains("inset"), "{}", inset_feature.detail);
    assert!(inset_feature.detail.contains("border box"), "{}", inset_feature.detail);
    assert!(inset_feature.detail.contains("128"), "{}", inset_feature.detail);
    let outer_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.box_shadow")
        .expect("html.box_shadow feature");
    assert_eq!(outer_feature.parity, HtmlParity::Approximate);
    assert!(
        host_parity
            .features
            .iter()
            .any(|feature| feature.feature == "html.border_radius"),
        "rounded border radius parity should still be reported"
    );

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
            .contains("box-shadow:inset 0px 0px 0px 6px rgba(0, 0, 255, 1);"),
        "hovered semantic export must emit the inset shadow: {}",
        hovered.html
    );
    assert!(
        !hovered.html.contains("box-shadow:0px 2px 4px 0px rgba(0, 0, 0, 1)"),
        "hovered semantic export must replace the default shadow: {}",
        hovered.html
    );
    let hovered_parity = hovered
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "inset-export")
        .expect("hovered host parity");
    assert!(
        hovered_parity
            .features
            .iter()
            .any(|feature| feature.feature == "html.box_shadow_inset"),
        "hovered export must keep inset parity feature"
    );
    assert!(
        !hovered_parity
            .features
            .iter()
            .any(|feature| feature.feature == "html.box_shadow"),
        "hovered export has no outer shadow anymore"
    );
}

#[test]
fn materialized_html_reports_inset_box_shadow_unsupported() {
    let markup = r#"<div id="inset-card" style="width:40px;height:40px;background:#ffffff;box-shadow:inset 0 0 0 8px #ff0000"></div>"#;
    let (mut scene, host) = scene_with_html("inset-materialize", markup, Vec2::new(100.0, 100.0));
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(created.iter().any(|node| node.as_str() == "html:inset-card"));
    let warning = warnings
        .iter()
        .find(|warning| warning.code == "html_materialized_box_shadow_unsupported")
        .expect("inset box-shadow materialization must warn");
    assert!(
        warning.message.contains("box-shadow") && warning.message.contains("inset"),
        "materialization warning must name box-shadow/inset: {warning:?}"
    );
    assert!(
        !created
            .iter()
            .any(|node| node.as_str().contains("shadow")),
        "materialized inset shadow must not emit partial shadow nodes: {created:?}"
    );
}
