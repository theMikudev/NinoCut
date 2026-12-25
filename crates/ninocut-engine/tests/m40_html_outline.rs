//! M40 HTML CSS outline v1: longhand/shorthand parsing, non-layout
//! outline painting (solid/dashed/dotted, offset, border-radius, clipping and
//! paint order), forced states, materialization, and semantic export.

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

fn outline_warnings(rendered: &RenderedFrame) -> Vec<&str> {
    rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "html_outline")
        .map(|warning| warning.message.as_str())
        .collect()
}

#[test]
fn solid_outline_paints_outside_border_box_with_offset_without_warnings_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:20px;top:20px;width:40px;height:30px;background:#000000;border:2px solid #00ff00;outline:4px solid #ff0000;outline-offset:3px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-solid", markup, Vec2::new(100.0, 90.0));
    let rendered = render_cpu(&scene);
    assert!(
        outline_warnings(&rendered).is_empty(),
        "solid outline must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Border box is (20,20,44,34); outline offset 3 and width 4 place the
    // 4px band at (13,13,58,48) expanding inward from the outer edge.
    assert_pixel_near(frame, 40, 15, [255, 0, 0, 255], 2, "top outline");
    assert_pixel_near(frame, 15, 37, [255, 0, 0, 255], 2, "left outline");
    assert_pixel_near(frame, 40, 59, [255, 0, 0, 255], 2, "bottom outline");
    assert_pixel_near(frame, 69, 37, [255, 0, 0, 255], 2, "right outline");
    assert_pixel_near(frame, 14, 14, [255, 0, 0, 255], 2, "square outline corner");
    assert_pixel_near(frame, 18, 37, [0, 0, 0, 255], 2, "offset gap");
    assert_pixel_near(frame, 40, 21, [0, 255, 0, 255], 2, "border remains");
    assert_pixel_near(frame, 42, 37, [0, 0, 0, 255], 2, "background center");
    assert_pixel_near(frame, 12, 37, [0, 0, 0, 255], 2, "outside outline");
    assert_gpu_parity(&scene, frame, "solid outline");
}

#[test]
fn negative_outline_offset_layers_outline_above_border_inset_shadow_and_child_content_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:30px;top:30px;width:60px;height:40px;background:#0000ff;border:8px solid #00ff00;box-shadow:inset 0 0 0 12px #ffff00;outline:6px solid #ff0000;outline-offset:-8px"><div style="position:absolute;left:-12px;top:-12px;width:40px;height:40px;background:#ff00ff"></div></div></body>"#;
    let (scene, _) = scene_with_html("outline-order", markup, Vec2::new(140.0, 120.0));
    let rendered = render_cpu(&scene);
    assert!(
        outline_warnings(&rendered).is_empty(),
        "solid inset outline must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Border box (30,30,76,56); outer rect inset by 8 - 6 = 2 is
    // (32,32,72,52), and the 6px band covers y/x 32..38.
    assert_pixel_near(frame, 70, 35, [255, 0, 0, 255], 2, "outline above top border");
    assert_pixel_near(frame, 50, 35, [255, 0, 0, 255], 2, "outline above child content");
    assert_pixel_near(frame, 70, 31, [0, 255, 0, 255], 2, "border outside outline");
    assert_pixel_near(frame, 70, 85, [0, 255, 0, 255], 2, "bottom border outside outline");
    assert_pixel_near(frame, 70, 40, [255, 255, 0, 255], 2, "inset shadow above background");
    assert_pixel_near(frame, 70, 45, [0, 0, 255, 255], 2, "background inside hole");
    assert_pixel_near(frame, 55, 50, [255, 0, 255, 255], 2, "child content below outline");
    assert_pixel_near(frame, 102, 58, [255, 0, 0, 255], 2, "right outline above border");
    assert_gpu_parity(&scene, frame, "outline layering");
}

#[test]
fn rounded_outline_follows_border_radius_and_zero_radius_outline_stays_square_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:20px;top:20px;width:40px;height:40px;background:#000000;border-radius:12px;outline:4px solid #ff0000"></div><div style="position:absolute;left:90px;top:20px;width:40px;height:40px;background:#000000;outline:4px solid #ff0000;outline-offset:4px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-rounded", markup, Vec2::new(160.0, 80.0));
    let rendered = render_cpu(&scene);
    assert!(
        outline_warnings(&rendered).is_empty(),
        "solid rounded/square outlines must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Rounded box: outer rect (16,16,48,48), outer radius 12 + 4 = 16.
    assert_pixel_near(frame, 40, 17, [255, 0, 0, 255], 2, "rounded outline top");
    assert_pixel_near(frame, 17, 40, [255, 0, 0, 255], 2, "rounded outline left");
    assert_pixel_near(frame, 40, 40, [0, 0, 0, 255], 2, "rounded outline center");
    assert_pixel_near(frame, 18, 18, [0, 0, 0, 255], 2, "rounded outline corner clipped");
    assert_pixel_near(frame, 21, 21, [255, 0, 0, 255], 2, "rounded outline ring corner");
    // Square box: border box (90,20,40,40), outer rect (82,12,56,56) radius 0.
    assert_pixel_near(frame, 83, 13, [255, 0, 0, 255], 2, "square outline sharp corner");
    assert_pixel_near(frame, 90, 13, [255, 0, 0, 255], 2, "square outline top");
    assert_pixel_near(frame, 110, 40, [0, 0, 0, 255], 2, "square outline center");
    assert_gpu_parity(&scene, frame, "rounded and square outlines");
}

#[test]
fn dashed_and_dotted_outlines_match_border_patterns_and_are_deterministic_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:10px;top:10px;width:60px;height:30px;background:#000000;outline:4px dashed #ff0000;outline-offset:2px"></div><div style="position:absolute;left:100px;top:10px;width:60px;height:30px;background:#000000;outline:4px dotted #00ff00;outline-offset:2px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-pattern", markup, Vec2::new(180.0, 64.0));
    let first = render_cpu(&scene);
    assert!(
        outline_warnings(&first).is_empty(),
        "supported outline patterns must not warn: {:?}",
        first.warnings
    );
    let frame = &first.frame;
    // Dashed box outer rect (4,4,72,42), width 4: dash=12, gap=4,
    // period=16 starting at x=4 on the top side.
    assert_pixel_near(frame, 6, 5, [255, 0, 0, 255], 2, "top dash");
    assert_pixel_near(frame, 18, 5, [0, 0, 0, 255], 2, "top gap");
    assert_pixel_near(frame, 22, 5, [255, 0, 0, 255], 2, "second top dash");
    // Left side spans y=8..42 with the same phase from y=8.
    assert_pixel_near(frame, 5, 10, [255, 0, 0, 255], 2, "left dash");
    assert_pixel_near(frame, 5, 22, [0, 0, 0, 255], 2, "left gap");
    // Dotted box outer rect (94,4,72,42), width 4: 4x4 dots, gap=4,
    // period=8 starting at x=94.
    assert_pixel_near(frame, 95, 5, [0, 255, 0, 255], 2, "top dot");
    assert_pixel_near(frame, 99, 5, [0, 0, 0, 255], 2, "top dot gap");
    assert_pixel_near(frame, 103, 5, [0, 255, 0, 255], 2, "second top dot");
    assert_gpu_parity(&scene, frame, "outline patterns");
    let second = render_cpu(&scene);
    assert_eq!(first.frame.pixels(), second.frame.pixels(), "outline patterns must be deterministic");
}

#[test]
fn long_dashed_or_dotted_outline_scales_to_256_segments_and_warns() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:8px;width:1024px;height:10px;background:#000000;outline:1px dotted #ff0000;outline-offset:1px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-cap", markup, Vec2::new(1024.0, 24.0));
    let rendered = render_cpu(&scene);
    let warnings = outline_warnings(&rendered);
    assert!(
        warnings.iter().any(|message| message.contains("256")),
        "outline segment cap must warn with 256 limit: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Outer top side is 1028px at x=-2; scaled period 1028/256 ~= 4.0156
    // with dot length ~= 2.0078. Check deterministic scaled dots and gaps.
    assert_pixel_near(frame, 3, 6, [255, 0, 0, 255], 2, "scaled dot");
    assert_pixel_near(frame, 5, 6, [0, 0, 0, 255], 2, "scaled gap");
    assert_pixel_near(frame, 7, 6, [255, 0, 0, 255], 2, "second scaled dot");
    assert_gpu_parity(&scene, frame, "capped outline pattern");
}

#[test]
fn rounded_dashed_outline_clips_to_rounded_outer_rect_and_warns() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:20px;top:20px;width:40px;height:40px;background:#000000;border-radius:20px;outline:4px dashed #ff0000;outline-offset:0px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-rounded-dash", markup, Vec2::new(96.0, 96.0));
    let rendered = render_cpu(&scene);
    let warnings = outline_warnings(&rendered);
    assert!(
        warnings.iter().any(|message| message.contains("border-radius")),
        "rounded dashed outline approximation must warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    // Outer rect (16,16,48,48) radius 20 (clamped to 24); top band starts at
    // x=16 with dash 12/gap4, clipped to the rounded outer rect.
    assert_pixel_near(frame, 40, 17, [255, 0, 0, 255], 2, "clipped dashed outline top dash");
    assert_pixel_near(frame, 18, 18, [0, 0, 0, 255], 2, "rounded corner clipped");
    assert_gpu_parity(&scene, frame, "rounded dashed outline");
}

#[test]
fn forced_hover_outline_state_changes_pixels() {
    let markup = r#"<style>#card{position:absolute;left:20px;top:20px;width:60px;height:30px;background:#000000}#card:hover{outline:4px solid #ff0000;outline-offset:2px}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("outline-hover", markup, Vec2::new(120.0, 90.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("default render");
    assert!(
        outline_warnings(&default).is_empty(),
        "default hover-only outline must not warn: {:?}",
        default.warnings
    );
    assert_pixel_near(&default.frame, 16, 35, [0, 0, 0, 255], 2, "no default outline");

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
        outline_warnings(&hovered).is_empty(),
        "hovered solid outline must not warn: {:?}",
        hovered.warnings
    );
    assert_pixel_near(&hovered.frame, 16, 35, [255, 0, 0, 255], 2, "hovered outline left");
    assert_pixel_near(&hovered.frame, 50, 16, [255, 0, 0, 255], 2, "hovered outline top");
    assert_pixel_near(&hovered.frame, 19, 35, [0, 0, 0, 255], 2, "hovered outline offset gap");
    assert_pixel_near(&hovered.frame, 50, 35, [0, 0, 0, 255], 2, "hovered background");
}

#[test]
fn outline_clips_to_canvas_and_zero_or_transparent_outlines_paint_nothing() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:2px;top:2px;width:30px;height:20px;background:#000000;outline:5px solid #ff0000"></div><div style="position:absolute;left:50px;top:2px;width:20px;height:20px;background:#000000;outline:5px solid transparent"></div><div style="position:absolute;left:80px;top:2px;width:20px;height:20px;background:#000000;outline:5px solid #ff0000;outline-width:0px"></div></body>"#;
    let (scene, _) = scene_with_html("outline-clip", markup, Vec2::new(120.0, 40.0));
    let rendered = render_cpu(&scene);
    assert!(
        outline_warnings(&rendered).is_empty(),
        "clipped/transparent/zero outlines must not warn: {:?}",
        rendered.warnings
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 0, 10, [255, 0, 0, 255], 2, "left outline visible at canvas edge");
    assert_pixel_near(frame, 10, 0, [255, 0, 0, 255], 2, "top outline visible at canvas edge");
    assert_pixel_near(frame, 34, 10, [255, 0, 0, 255], 2, "right outline inside canvas");
    assert_pixel_near(frame, 20, 24, [255, 0, 0, 255], 2, "bottom outline inside canvas");
    assert_pixel_near(frame, 17, 12, [0, 0, 0, 255], 2, "box background");
    assert_pixel_near(frame, 47, 12, [0, 0, 0, 255], 2, "transparent outline does not paint");
    assert_pixel_near(frame, 77, 12, [0, 0, 0, 255], 2, "zero width outline does not paint");
    assert_gpu_parity(&scene, frame, "clipped outline");
}

#[test]
fn html_frame_semantic_export_emits_outline_css_offsets_and_parity() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:60px;height:40px;background:#000000;border-radius:8px;outline-color:rgb(255,0,0);outline-style:dashed;outline-width:4px;outline-offset:3px}#card:hover{outline-style:solid;outline-color:#0000ff;outline-offset:1px}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("outline-export", markup, Vec2::new(120.0, 80.0));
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
    assert!(html.contains("outline-color:rgba(255, 0, 0, 1);"), "{html}");
    assert!(html.contains("outline-style:dashed;"), "{html}");
    assert!(html.contains("outline-width:4px;"), "{html}");
    assert!(html.contains("outline-offset:3px;"), "{html}");
    assert!(html.contains("border-radius:8px;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "outline-export")
        .expect("host parity");
    let outline_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.outline")
        .expect("html.outline feature");
    assert_eq!(outline_feature.parity, HtmlParity::Approximate);
    assert!(outline_feature.detail.contains("outline"), "{}", outline_feature.detail);
    assert!(outline_feature.detail.contains("border-radius"), "{}", outline_feature.detail);
    let pattern_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.outline_pattern")
        .expect("html.outline_pattern feature");
    assert_eq!(pattern_feature.parity, HtmlParity::Approximate);
    assert!(pattern_feature.detail.contains("deterministic"), "{}", pattern_feature.detail);
    assert!(pattern_feature.detail.contains("rounded outer rect"), "{}", pattern_feature.detail);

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
    assert!(hovered.html.contains("outline-style:solid;"), "{}", hovered.html);
    assert!(hovered.html.contains("outline-color:rgba(0, 0, 255, 1);"), "{}", hovered.html);
    assert!(hovered.html.contains("outline-offset:1px;"), "{}", hovered.html);
    assert!(!hovered.html.contains("outline-style:dashed;"), "{}", hovered.html);
}

#[test]
fn materialized_html_paints_solid_and_pattern_outlines_as_scene_nodes_cpu_gpu() {
    let markup = r#"<body style="margin:0"><div id="ring" style="position:absolute;left:10px;top:10px;width:40px;height:30px;background:#000000;border:4px solid #00ff00;border-radius:6px;outline:5px solid #ff0000;outline-offset:2px"></div><div id="dash" style="position:absolute;left:90px;top:10px;width:50px;height:30px;background:#000000;outline:4px dashed #0000ff;outline-offset:2px"></div></body>"#;
    let size = Vec2::new(160.0, 80.0);
    let (mut scene, host) = scene_with_html("outline-materialize", markup, size);
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "supported outlines must materialize without warnings: {warnings:?}"
    );
    assert!(created.iter().any(|node| node.as_str() == "html:ring:outline"));
    assert!(created.iter().any(|node| node.as_str() == "html:dash:outline-0"));

    let outline = scene.node(&id("html:ring:outline")).expect("ring outline node");
    let NodeKind::Rect { size: outline_size, corner_radii } = &outline.kind else {
        panic!("expected rect outline node");
    };
    assert_eq!((outline_size.x, outline_size.y), (62.0, 52.0));
    assert_eq!(outline.transform.position.x, -7.0);
    assert_eq!(outline.transform.position.y, -7.0);
    assert_eq!(corner_radii.top_left, 13.0);
    assert_eq!(outline.material.fill, None);
    let stroke = outline.material.stroke.expect("native outline stroke");
    assert_eq!(stroke.width, 5.0);
    assert_eq!(stroke.color, Color::from_srgba8(255, 0, 0, 255));

    let dash = scene.node(&id("html:dash:outline-0")).expect("dash outline piece");
    let NodeKind::Rect { size: dash_size, .. } = &dash.kind else {
        panic!("expected rect outline dash node");
    };
    assert_eq!((dash_size.x, dash_size.y), (12.0, 4.0));
    assert_eq!(dash.transform.position.x, -6.0);
    assert_eq!(dash.transform.position.y, -6.0);
    assert_eq!(dash.material.fill, Some(Color::from_srgba8(0, 0, 255, 255)));

    let rendered = render_cpu(&scene);
    let frame = &rendered.frame;
    assert_pixel_near(frame, 25, 5, [255, 0, 0, 255], 2, "materialized rounded outline top");
    assert_pixel_near(frame, 4, 4, [0, 0, 0, 255], 2, "materialized outline rounded corner clipped");
    assert_pixel_near(frame, 25, 12, [0, 255, 0, 255], 2, "materialized border remains");
    assert_pixel_near(frame, 34, 29, [0, 0, 0, 255], 2, "materialized background center");
    assert_pixel_near(frame, 86, 5, [0, 0, 255, 255], 2, "materialized dashed outline dash");
    assert_pixel_near(frame, 99, 5, [0, 0, 0, 255], 2, "materialized dashed outline gap");
    assert_pixel_near(frame, 102, 5, [0, 0, 255, 255], 2, "materialized second dash");
    assert_gpu_parity(&scene, frame, "materialized outlines");
}

#[test]
fn materialized_rounded_dashed_outline_is_skipped_with_warning() {
    let markup = r#"<body style="margin:0"><div id="bad" style="position:absolute;left:10px;top:10px;width:30px;height:20px;border-radius:8px;outline:3px dashed #ff0000"></div></body>"#;
    let size = Vec2::new(64.0, 48.0);
    let (mut scene, host) = scene_with_html("outline-materialize-bad", markup, size);
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    let warning = warnings
        .iter()
        .find(|warning| warning.code == "html_materialized_outline_unsupported")
        .expect("rounded dashed outline materialization must warn");
    assert!(warning.message.contains("border-radius"), "{warning:?}");
    assert!(
        !created
            .iter()
            .any(|node| node.as_str().starts_with("html:bad:outline")),
        "unsupported rounded dashed outline must not create partial outline nodes: {created:?}"
    );
}
