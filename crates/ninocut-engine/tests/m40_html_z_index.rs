//! M40 CSS z-index v1 engine integration: static paint ordering for
//! positioned and flex/grid items (negative below flow, then flow, then
//! zero/positive ascending with stable ties), auto not creating a stacking
//! context, nested stacking-context atomicity, unpositioned no-op,
//! opacity/transform/visibility interactions, forced states, materialization
//! direct-child ordering and documented nested limit, semantic HTML frame
//! export without a z-index parity feature, and CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlStates,
    InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::{FontBook, TextRenderer};

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("rate")
}

fn font_book() -> FontBook {
    let mut fonts = FontBook::empty();
    fonts
        .load_bytes(
            "NotoSans-Regular.ttf",
            include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf").to_vec(),
        )
        .expect("bundled font loads");
    fonts
}

fn renderer() -> SceneRenderer {
    SceneRenderer::with_font_book(Backend::Cpu, font_book()).expect("CPU renderer")
}

fn gpu_renderer() -> Option<SceneRenderer> {
    match SceneRenderer::with_font_book(Backend::Gpu, font_book()) {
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

fn scene_with_html(name: &str, markup: &str, size: Vec2) -> (Scene, NodeId) {
    let mut scene = Scene::new(size.x, size.y, Color::BLACK).expect("scene");
    let host = id(name);
    scene
        .add_node(Node::new(host.clone(), NodeKind::html(markup, size)))
        .expect("html node");
    (scene, host)
}

fn render_cpu(renderer: &SceneRenderer, scene: &Scene) -> RenderedFrame {
    renderer
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
}

fn render_forced(
    renderer: &SceneRenderer,
    scene: &Scene,
    host: &NodeId,
    forced: ForcedStates,
) -> RenderedFrame {
    let mut states = HtmlStates::new();
    states.insert(host.clone(), forced);
    renderer
        .render_with_states(
            scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("forced render")
}

fn assert_no_z_index_warnings(rendered: &RenderedFrame) {
    for warning in &rendered.warnings {
        assert!(
            !matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_unsupported_property"
                    | "html_layout_fallback"
            ),
            "supported z-index must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_z_index_warnings(export: &ninocut_engine::HtmlFrameExport) {
    for warning in &export.report.warnings {
        assert!(
            !matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_unsupported_property"
                    | "html_layout_fallback"
            ),
            "supported z-index export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            assert!(
                !feature.feature.contains("z-index") && !feature.feature.contains("z_index"),
                "z-index must not report a parity feature: {feature:?}"
            );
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

fn render_markup(
    renderer: &SceneRenderer,
    name: &str,
    markup: &str,
    size: Vec2,
) -> (Scene, NodeId, RenderedFrame) {
    let (scene, host) = scene_with_html(name, markup, size);
    let frame = render_cpu(renderer, &scene);
    assert_no_z_index_warnings(&frame);
    (scene, host, frame)
}

fn element_style(html: &str, scene_id: &str) -> String {
    let marker = format!("data-ninocut-id=\"{scene_id}\"");
    let start = html
        .find(&marker)
        .unwrap_or_else(|| panic!("missing element marker {marker} in {html}"));
    let rest = &html[start..];
    let style_marker = "style=\"";
    let style_start = rest
        .find(style_marker)
        .unwrap_or_else(|| panic!("missing style on {scene_id} in {html}"))
        + style_marker.len();
    let rest = &rest[style_start..];
    let end = rest.find('"').expect("style attribute end");
    rest[..end].to_string()
}

fn child_ids(scene: &Scene, parent: &str) -> Vec<String> {
    scene
        .children(&id(parent))
        .unwrap_or_else(|| panic!("missing scene node {parent}"))
        .iter()
        .map(|child| child.as_str().to_string())
        .collect()
}

#[test]
fn z_index_orders_positioned_siblings_negative_flow_zero_positive_and_ties() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 140.0);
    let base = "<style>html, body { margin: 0; } .box { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; }</style>";

    let markup = format!(
        "{base}<body>
            <div id=\"a\" class=\"box\" style=\"background:#ff0000; z-index:5\"></div>
            <div id=\"b\" class=\"box\" style=\"background:#00ff00; z-index:-1\"></div>
            <div id=\"c\" class=\"box\" style=\"background:#0000ff; z-index:0\"></div>
            <div id=\"d\" class=\"box\" style=\"background:#ffff00; z-index:4\"></div>
        </body>"
    );
    let (scene, _, frame) = render_markup(&cpu, "z-order-positive", &markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [255, 0, 0, 255], 2, "z=5 outranks z=4/0/-1");
    assert_gpu_parity(&scene, &frame.frame, "z-order-positive");

    let markup = format!(
        "{base}<body>
            <div id=\"a\" class=\"box\" style=\"background:#ff0000; z-index:5\"></div>
            <div id=\"b\" class=\"box\" style=\"background:#00ff00; z-index:-1\"></div>
            <div id=\"d\" class=\"box\" style=\"background:#ffff00; z-index:5\"></div>
        </body>"
    );
    let (_, _, frame) = render_markup(&cpu, "z-tie-positive", &markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [255, 255, 0, 255], 2, "equal positive z keeps later doc order on top");

    let markup = format!(
        "{base}<body>
            <div id=\"a\" class=\"box\" style=\"background:#ff0000; z-index:-5\"></div>
            <div id=\"b\" class=\"box\" style=\"background:#0000ff; z-index:-1\"></div>
            <div id=\"c\" class=\"box\" style=\"background:#00ff00; z-index:-10\"></div>
        </body>"
    );
    let (_, _, frame) = render_markup(&cpu, "z-order-negative", &markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [0, 0, 255, 255], 2, "negative z ascending (-10,-5,-1) puts -1 on top");

    let markup = format!(
        "{base}<body>
            <div id=\"a\" class=\"box\" style=\"background:#ff0000; z-index:-1\"></div>
            <div id=\"b\" class=\"box\" style=\"background:#00ff00; z-index:-2\"></div>
            <div id=\"c\" class=\"box\" style=\"background:#0000ff; z-index:-1\"></div>
        </body>"
    );
    let (_, _, frame) = render_markup(&cpu, "z-tie-negative", &markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [0, 0, 255, 255], 2, "equal negative z keeps later doc order on top");

    for (label, z, expected) in [
        ("z-negative-below-flow", "-1", [255, 0, 0, 255]),
        ("z-zero-above-flow", "0", [0, 0, 255, 255]),
        ("z-positive-above-flow", "1", [0, 0, 255, 255]),
        ("z-auto-legacy-flow", "auto", [0, 0, 255, 255]),
    ] {
        let markup = format!(
            "<style>html, body {{ margin: 0; }}</style><body>
                <div id=\"flow\" style=\"width:80px;height:80px;background:#ff0000\"></div>
                <div id=\"over\" style=\"position:absolute;left:0;top:0;width:80px;height:80px;background:#0000ff;z-index:{z}\"></div>
            </body>"
        );
        let (_, _, frame) = render_markup(&cpu, label, &markup, Vec2::new(120.0, 100.0));
        assert_pixel_near(&frame.frame, 40, 40, expected, 2, label);
    }

    let markup = format!(
        "{base}<body>
            <div id=\"over\" class=\"box\" style=\"background:#0000ff; z-index:-1\"></div>
            <div id=\"flow\" style=\"width:80px;height:80px;background:#ff0000\"></div>
        </body>"
    );
    let (_, _, frame) = render_markup(&cpu, "z-negative-before-flow", &markup, size);
    assert_pixel_near(&frame.frame, 40, 40, [255, 0, 0, 255], 2, "negative z paints below later flow content");
}

#[test]
fn z_index_auto_does_not_create_stacking_context_and_ties_keep_document_order() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #parent { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: auto; }
        #child { position: absolute; left: 0; top: 0; width: 100px; height: 80px; background: #00ff00; z-index: 10; }
        #sibling { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 5; }
    </style><body><div id="parent"><div id="child"></div></div><div id="sibling"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-auto-no-context", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 255, 0, 255],
        2,
        "auto parent does not trap child z=10 below sibling z=5",
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        .box { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; }
    </style><body>
        <div id="a" class="box" style="background:#ff0000"></div>
        <div id="b" class="box" style="background:#0000ff"></div>
    </body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-auto-order", markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [0, 0, 255, 255], 2, "auto boxes keep legacy document order");
}

#[test]
fn z_index_default_and_all_auto_are_pixel_identical_and_static_integer_is_noop() {
    let cpu = renderer();
    let size = Vec2::new(160.0, 100.0);
    let plain = r#"<style>
        html, body { margin: 0; }
        .box { position: absolute; left: 20px; top: 20px; width: 90px; height: 60px; }
    </style><body>
        <div class="box" style="background:#ff0000"></div>
        <div class="box" style="background:#0000ff"></div>
    </body>"#;
    let all_auto = r#"<style>
        html, body { margin: 0; }
        .box { position: absolute; left: 20px; top: 20px; width: 90px; height: 60px; z-index: auto; }
    </style><body>
        <div class="box" style="background:#ff0000"></div>
        <div class="box" style="background:#0000ff"></div>
    </body>"#;
    let (plain_scene, _, plain_frame) = render_markup(&cpu, "z-default-plain", plain, size);
    let (auto_scene, _, auto_frame) = render_markup(&cpu, "z-default-auto", all_auto, size);
    assert_eq!(
        plain_frame.frame.pixels(),
        auto_frame.frame.pixels(),
        "absent z-index and all z-index:auto must render pixel-identically"
    );
    assert_gpu_parity(&plain_scene, &plain_frame.frame, "z-default-plain");
    assert_gpu_parity(&auto_scene, &auto_frame.frame, "z-default-auto");

    let plain_static = r#"<style>html, body { margin: 0; }</style><body>
        <div id="a" style="width:80px;height:60px;background:#ff0000"></div>
        <div id="b" style="width:80px;height:60px;margin-top:-30px;background:#0000ff"></div>
    </body>"#;
    let static_integer = r#"<style>html, body { margin: 0; }</style><body>
        <div id="a" style="width:80px;height:60px;background:#ff0000;z-index:99"></div>
        <div id="b" style="width:80px;height:60px;margin-top:-30px;background:#0000ff"></div>
    </body>"#;
    let (_, _, plain_static_frame) = render_markup(&cpu, "z-static-plain", plain_static, size);
    let (_, _, static_integer_frame) =
        render_markup(&cpu, "z-static-integer", static_integer, size);
    assert_eq!(
        plain_static_frame.frame.pixels(),
        static_integer_frame.frame.pixels(),
        "unpositioned non-flex/grid integer z-index must be a paint-order no-op"
    );
}

#[test]
fn z_index_nested_stacking_contexts_paint_atomically() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 140.0);

    let markup = r#"<style>
        html, body { margin: 0; }
        #outer { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 5; }
        #inner { position: absolute; left: 0; top: 0; width: 100px; height: 80px; background: #00ff00; z-index: 100; }
        #above { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 10; }
    </style><body><div id="outer"><div id="inner"></div></div><div id="above"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-atomic-above", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 0, 255, 255],
        2,
        "child z=100 inside parent z=5 cannot escape above sibling z=10",
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        #outer { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 5; }
        #inner { position: absolute; left: 0; top: 0; width: 100px; height: 80px; background: #00ff00; z-index: -100; }
        #below { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 2; }
    </style><body><div id="outer"><div id="inner"></div></div><div id="below"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-atomic-below", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 255, 0, 255],
        2,
        "child z=-100 inside parent z=5 stays in parent context above sibling z=2",
    );
}

#[test]
fn z_index_applies_to_flex_and_grid_items_but_not_unpositioned_flow_boxes() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 120.0);

    let markup = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 200px; height: 80px; }
        #a { width: 80px; height: 80px; background: #ff0000; z-index: 2; }
        #b { width: 80px; height: 80px; margin-left: -40px; background: #0000ff; z-index: 1; }
    </style><body><div id="flex"><div id="a"></div><div id="b"></div></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-flex-items", markup, size);
    assert_pixel_near(&frame.frame, 60, 40, [255, 0, 0, 255], 2, "flex item z=2 paints above later z=1 item");

    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; height: 80px; grid-template-columns: 100px; grid-template-rows: 80px; }
        #a { grid-column: 1 / 2; grid-row: 1 / 2; background: #ff0000; z-index: 2; }
        #b { grid-column: 1 / 2; grid-row: 1 / 2; background: #0000ff; z-index: 1; }
    </style><body><div id="grid"><div id="a"></div><div id="b"></div></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-grid-items", markup, size);
    assert_pixel_near(&frame.frame, 50, 40, [255, 0, 0, 255], 2, "grid item z=2 paints above later z=1 item");

    let markup = r#"<style>
        html, body { margin: 0; }
        #static { width: 80px; height: 80px; background: #ff0000; z-index: 5; }
        #later { position: absolute; left: 0; top: 0; width: 80px; height: 80px; background: #0000ff; }
    </style><body><div id="static"></div><div id="later"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-static-noop", markup, size);
    assert_pixel_near(
        &frame.frame,
        40,
        40,
        [0, 0, 255, 255],
        2,
        "unpositioned non-flex/grid integer z-index must not reorder above later positioned box",
    );
}

#[test]
fn z_index_composes_with_opacity_transform_visibility_and_forced_states() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 140.0);

    let markup = r#"<style>
        html, body { margin: 0; }
        #under { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 1; }
        #top { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 2; opacity: 0.5; }
    </style><body><div id="under"></div><div id="top"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-opacity-top", markup, size);
    let blended = frame.frame.pixel(60, 50).expect("pixel");
    assert!(
        blended[0] > 40 && blended[0] < 250 && blended[2] > 40 && blended[2] < 250 && blended[1] < 20,
        "z-index top box with opacity 0.5 must blend over lower z box: {blended:?}"
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        #parent { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; opacity: 0.5; z-index: 5; }
        #child { position: absolute; left: 0; top: 0; width: 100px; height: 80px; background: #00ff00; z-index: 100; }
        #sibling { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 10; }
    </style><body><div id="parent"><div id="child"></div></div><div id="sibling"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-opacity-context", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 0, 255, 255],
        2,
        "opacity parent at z=5 keeps child z=100 below sibling z=10",
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        #parent { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; opacity: 0.5; }
        #child { position: absolute; left: 0; top: 0; width: 100px; height: 80px; background: #00ff00; z-index: 100; }
        #sibling { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 10; }
    </style><body><div id="parent"><div id="child"></div></div><div id="sibling"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-opacity-auto-context", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 0, 255, 255],
        2,
        "auto opacity parent is a local ordering boundary below sibling z=10",
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        #a { position: absolute; left: 20px; top: 20px; width: 60px; height: 60px; background: #ff0000; z-index: 2; transform: translateX(30px); }
        #b { position: absolute; left: 50px; top: 20px; width: 60px; height: 60px; background: #0000ff; z-index: 1; }
    </style><body><div id="a"></div><div id="b"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-transform", markup, size);
    assert_pixel_near(&frame.frame, 70, 50, [255, 0, 0, 255], 2, "transformed z=2 box paints above z=1 box");
    assert_pixel_near(&frame.frame, 30, 50, [0, 0, 0, 255], 2, "transform translation moves the box right");

    let markup = r#"<style>
        html, body { margin: 0; }
        #hidden { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 5; visibility: hidden; }
        #child { position: absolute; left: 10px; top: 10px; width: 60px; height: 40px; background: #00ff00; visibility: visible; }
        #sibling { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 2; }
    </style><body><div id="hidden"><div id="child"></div></div><div id="sibling"></div></body>"#;
    let (_, _, frame) = render_markup(&cpu, "z-visibility", markup, size);
    assert_pixel_near(
        &frame.frame,
        60,
        50,
        [0, 255, 0, 255],
        2,
        "visible descendant inside hidden z=5 context paints above sibling z=2",
    );
    assert_pixel_near(
        &frame.frame,
        100,
        80,
        [0, 0, 255, 255],
        2,
        "hidden z=5 own background is skipped leaving sibling visible",
    );

    let markup = r#"<style>
        html, body { margin: 0; }
        #a { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 5; }
        #b { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 1; }
        #a:hover { z-index: -1; }
    </style><body><div id="a"></div><div id="b"></div></body>"#;
    let (scene, host, frame) = render_markup(&cpu, "z-forced", markup, size);
    assert_pixel_near(&frame.frame, 60, 50, [255, 0, 0, 255], 2, "default z-index:5 paints a above b");
    let mut forced = ForcedStates::new();
    forced.insert_state("a", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, forced);
    assert_no_z_index_warnings(&hovered);
    assert_pixel_near(
        &hovered.frame,
        60,
        50,
        [0, 0, 255, 255],
        2,
        "forced hover z-index:-1 moves a below b",
    );
}

#[test]
fn materialization_orders_direct_siblings_and_keeps_nested_descendants() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #wrap { position: relative; width: 200px; height: 120px; }
        #neg2 { position: absolute; left: 0; top: 0; width: 20px; height: 20px; background: #010101; z-index: -3; }
        #flow1 { position: absolute; left: 20px; top: 0; width: 20px; height: 20px; background: #020202; }
        #pos1 { position: absolute; left: 40px; top: 0; width: 20px; height: 20px; background: #030303; z-index: 2; }
        #pos2 { position: absolute; left: 60px; top: 0; width: 20px; height: 20px; background: #040404; z-index: 2; }
        #neg1 { position: absolute; left: 80px; top: 0; width: 20px; height: 20px; background: #050505; z-index: -2; }
        #zero { position: absolute; left: 100px; top: 0; width: 20px; height: 20px; background: #060606; z-index: 0; }
    </style><body><div id="wrap">
        <div id="neg2"></div><div id="flow1"></div><div id="pos1"></div>
        <div id="pos2"></div><div id="neg1"></div><div id="zero"></div>
    </div></body>"#;
    let size = Vec2::new(200.0, 120.0);
    let (mut scene, host) = scene_with_html("z-materialize-order", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("z_index")),
        "{warnings:?}"
    );
    assert!(created.iter().any(|node| node.as_str() == "html:neg2"));
    assert_eq!(
        child_ids(&scene, "html:wrap"),
        vec![
            "html:neg2".to_string(),
            "html:neg1".to_string(),
            "html:flow1".to_string(),
            "html:zero".to_string(),
            "html:pos1".to_string(),
            "html:pos2".to_string(),
        ],
        "materialized direct children must follow negative/flow/non-negative z order with stable ties"
    );

    let nested_markup = r#"<style>
        html, body { margin: 0; }
        #wrap2 { position: relative; width: 160px; height: 80px; }
        #outer { width: 80px; height: 60px; }
        #nested { position: absolute; left: 0; top: 0; width: 60px; height: 40px; background: #00ff00; z-index: 100; }
        #sibling { position: absolute; left: 0; top: 0; width: 60px; height: 40px; background: #0000ff; z-index: 5; }
    </style><body><div id="wrap2"><div id="outer"><div id="nested"></div></div><div id="sibling"></div></div></body>"#;
    let (mut nested_scene, nested_host) =
        scene_with_html("z-materialize-nested", nested_markup, size);
    materialize_html_report(&mut nested_scene, &nested_host, &text).expect("materialize nested");
    assert_eq!(
        child_ids(&nested_scene, "html:wrap2"),
        vec!["html:outer".to_string(), "html:sibling".to_string()],
        "materialization only reorders direct child boxes; nested z-index descendants stay inside their parent group"
    );
    assert!(
        child_ids(&nested_scene, "html:outer").contains(&"html:nested".to_string()),
        "nested participant remains materialized under its direct parent"
    );
}

#[test]
fn materialized_z_index_overlap_renders_like_appended_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #a { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #ff0000; z-index: 2; }
        #b { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #0000ff; z-index: 1; }
        #c { position: absolute; left: 20px; top: 20px; width: 100px; height: 80px; background: #00ff00; z-index: -1; }
    </style><body><div id="a"></div><div id="b"></div><div id="c"></div></body>"#;
    let size = Vec2::new(180.0, 120.0);
    let cpu = renderer();
    let (appended_scene, _) = scene_with_html("z-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_z_index_warnings(&appended);
    assert_pixel_near(
        &appended.frame,
        60,
        50,
        [255, 0, 0, 255],
        2,
        "appended z-index overlap top is red z=2",
    );

    let (mut scene, host) = scene_with_html("z-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(!created.is_empty());
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("z_index")),
        "{warnings:?}"
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_z_index_warnings(&materialized);
    assert_pixel_near(
        &materialized.frame,
        60,
        50,
        [255, 0, 0, 255],
        2,
        "materialized direct-child z-index overlap top is red z=2",
    );
    assert_gpu_parity(&appended_scene, &appended.frame, "z-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "z-materialize scene");
}

#[test]
fn html_frame_semantic_export_emits_z_index_and_forced_states_without_parity_feature() {
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #neg { position: absolute; left: 10px; top: 10px; width: 60px; height: 40px; background: #ff0000; z-index: -3; }
        #zero { position: absolute; left: 20px; top: 10px; width: 60px; height: 40px; background: #00ff00; z-index: 0; }
        #pos { position: absolute; left: 30px; top: 10px; width: 60px; height: 40px; background: #0000ff; z-index: 5; }
        #auto { position: absolute; left: 40px; top: 10px; width: 60px; height: 40px; background: #ffff00; z-index: auto; }
        #flex { display: flex; width: 100px; height: 30px; }
        #item { width: 40px; height: 30px; background: #ff00ff; z-index: 7; }
        #target { position: absolute; left: 10px; top: 80px; width: 80px; height: 40px; background: #00ffff; z-index: 3; }
        #target:hover { z-index: -2; }
    </style><body>
        <div id="neg"></div><div id="zero"></div><div id="pos"></div><div id="auto"></div>
        <div id="flex"><div id="item"></div></div><div id="target"></div>
    </body>"#;
    let (scene, host) = scene_with_html("z-export", markup, size);
    let cpu = renderer();
    let export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert_no_export_z_index_warnings(&export);
    assert!(export.html.contains("data-ninocut-id=\"html:neg\""), "{}", export.html);
    assert!(
        element_style(&export.html, "html:neg").contains("z-index:-3;"),
        "{}",
        export.html
    );
    assert!(element_style(&export.html, "html:zero").contains("z-index:0;"));
    assert!(element_style(&export.html, "html:pos").contains("z-index:5;"));
    assert!(
        !element_style(&export.html, "html:auto").contains("z-index:"),
        "auto z-index must not emit a z-index declaration"
    );
    assert!(element_style(&export.html, "html:item").contains("z-index:7;"));
    assert!(element_style(&export.html, "html:target").contains("z-index:3;"));

    let mut hover = ForcedStates::new();
    hover.insert_state("target", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host.clone(), hover);
    let hovered = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hover export");
    assert_no_export_z_index_warnings(&hovered);
    assert!(
        element_style(&hovered.html, "html:target").contains("z-index:-2;"),
        "forced hover z-index must be emitted: {}",
        hovered.html
    );
}
