//! M40 CSS `order` v1 engine integration: flex/grid layout and paint
//! order-modified sequences, flex row-reverse/wrap and grid auto/explicit
//! placement, z-index precedence with order-modified ties, nested containers,
//! forced states, non-flex/grid and default no-ops, direct-child
//! materialization parity, semantic HTML frame export without an order parity
//! feature, and CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExport, HtmlFrameExportOptions,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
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

fn assert_no_order_warnings(rendered: &RenderedFrame) {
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
            "supported order must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_order_warnings(export: &HtmlFrameExport) {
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
            "supported order export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                name != "html.order"
                    && !name.starts_with("html.order.")
                    && !name.ends_with(".order"),
                "order must not report a parity feature: {feature:?}"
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
    assert_no_order_warnings(&frame);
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
fn order_reorders_flex_and_grid_positions_reverse_and_wrap_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 120.0);

    let row = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 180px; height: 60px; }
        .item { width: 60px; height: 60px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; }
        #c { background: #0000ff; order: 0; }
    </style><body><div id="flex"><div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-flex-row", row, size);
    assert_pixel_near(&frame.frame, 30, 30, [0, 255, 0, 255], 2, "flex row order -1 at x0");
    assert_pixel_near(&frame.frame, 90, 30, [0, 0, 255, 255], 2, "flex row order 0 at x60");
    assert_pixel_near(&frame.frame, 150, 30, [255, 0, 0, 255], 2, "flex row order 2 at x120");
    assert_gpu_parity(&scene, &frame.frame, "order-flex-row");

    let reverse = row.replace(
        "display: flex; width: 180px; height: 60px;",
        "display: flex; flex-direction: row-reverse; width: 180px; height: 60px;",
    );
    let (scene, _, frame) = render_markup(&cpu, "order-flex-reverse", &reverse, size);
    assert_pixel_near(&frame.frame, 30, 30, [255, 0, 0, 255], 2, "row-reverse order 2 at x0");
    assert_pixel_near(&frame.frame, 90, 30, [0, 0, 255, 255], 2, "row-reverse order 0 at x60");
    assert_pixel_near(&frame.frame, 150, 30, [0, 255, 0, 255], 2, "row-reverse order -1 at x120");
    assert_gpu_parity(&scene, &frame.frame, "order-flex-reverse");

    let wrapped = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; flex-wrap: wrap; width: 120px; column-gap: 10px; row-gap: 5px; }
        .item { width: 50px; height: 20px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; }
        #c { background: #0000ff; order: 0; }
        #d { background: #ffff00; order: -1; }
    </style><body><div id="flex"><div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div><div id="d" class="item"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-flex-wrap", wrapped, size);
    // Sorted order-modified sequence b,d,c,a wraps into lines [b,d] and [c,a].
    assert_pixel_near(&frame.frame, 25, 10, [0, 255, 0, 255], 2, "wrapped line 1 item 1");
    assert_pixel_near(&frame.frame, 85, 10, [255, 255, 0, 255], 2, "wrapped line 1 item 2");
    assert_pixel_near(&frame.frame, 25, 35, [0, 0, 255, 255], 2, "wrapped line 2 item 1");
    assert_pixel_near(&frame.frame, 85, 35, [255, 0, 0, 255], 2, "wrapped line 2 item 2");
    assert_gpu_parity(&scene, &frame.frame, "order-flex-wrap");

    let grid = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 180px; height: 60px; grid-template-columns: 60px 60px 60px; grid-template-rows: 60px; }
        .item { width: 60px; height: 60px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; }
        #c { background: #0000ff; order: 0; }
    </style><body><div id="grid"><div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-grid-auto", grid, size);
    assert_pixel_near(&frame.frame, 30, 30, [0, 255, 0, 255], 2, "grid auto order -1 at col0");
    assert_pixel_near(&frame.frame, 90, 30, [0, 0, 255, 255], 2, "grid auto order 0 at col1");
    assert_pixel_near(&frame.frame, 150, 30, [255, 0, 0, 255], 2, "grid auto order 2 at col2");
    assert_gpu_parity(&scene, &frame.frame, "order-grid-auto");

    let grid_explicit = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 120px; height: 120px; grid-template-columns: 60px 60px; grid-template-rows: 60px 60px; }
        .item { width: 60px; height: 60px; }
        #explicit { background: #ff0000; order: 9; grid-column: 2 / 3; grid-row: 1 / 2; }
        #early { background: #00ff00; order: -1; }
        #mid { background: #0000ff; order: 0; }
        #late { background: #ffff00; order: 5; }
    </style><body><div id="grid"><div id="explicit" class="item"></div><div id="late" class="item"></div><div id="mid" class="item"></div><div id="early" class="item"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-grid-explicit", grid_explicit, size);
    assert_pixel_near(&frame.frame, 30, 30, [0, 255, 0, 255], 2, "grid explicit keeps col2 row1; early auto col1 row1");
    assert_pixel_near(&frame.frame, 90, 30, [255, 0, 0, 255], 2, "grid explicit item keeps col2 row1");
    assert_pixel_near(&frame.frame, 30, 90, [0, 0, 255, 255], 2, "grid mid auto col1 row2");
    assert_pixel_near(&frame.frame, 90, 90, [255, 255, 0, 255], 2, "grid late auto col2 row2");
    assert_gpu_parity(&scene, &frame.frame, "order-grid-explicit");
}

#[test]
fn order_paint_order_follows_order_modified_sequence_and_z_index_takes_precedence() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 100.0);

    for (label, extra_css, expected, expected_label) in [
        (
            "order-flow-tie",
            "",
            [255, 0, 0, 255],
            "order-modified sequence paints a after b",
        ),
        (
            "order-z-index-precedence",
            "#b { z-index: 2; }",
            [0, 255, 0, 255],
            "higher z-index b outranks later order-modified a",
        ),
        (
            "order-z-index-negative",
            "#a { z-index: -1; }",
            [0, 255, 0, 255],
            "negative z-index a paints below flow b",
        ),
        (
            "order-z-index-equal-tie",
            "#a { z-index: 1; } #b { z-index: 1; }",
            [255, 0, 0, 255],
            "equal integer z-index ties follow order-modified sequence",
        ),
    ] {
        let markup = format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #flex {{ display: flex; width: 120px; height: 60px; }}
                #a {{ width: 60px; height: 60px; background: #ff0000; order: 2; position: relative; left: -60px; }}
                #b {{ width: 60px; height: 60px; background: #00ff00; order: -1; }}
                {extra_css}
            </style><body><div id="flex"><div id="a"></div><div id="b"></div></div></body>"#
        );
        let (scene, _, frame) = render_markup(&cpu, label, &markup, size);
        assert_pixel_near(&frame.frame, 30, 30, expected, 2, expected_label);
        assert_gpu_parity(&scene, &frame.frame, label);
    }

    let grid = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 120px; height: 60px; grid-template-columns: 60px 60px; grid-template-rows: 60px; }
        #a { width: 60px; height: 60px; background: #ff0000; order: 2; position: relative; left: -60px; }
        #b { width: 60px; height: 60px; background: #00ff00; order: -1; }
    </style><body><div id="grid"><div id="a"></div><div id="b"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-grid-paint-tie", grid, size);
    assert_pixel_near(
        &frame.frame,
        30,
        30,
        [255, 0, 0, 255],
        2,
        "grid order-modified sequence paints a after b",
    );
    assert_gpu_parity(&scene, &frame.frame, "order-grid-paint-tie");
}

#[test]
fn order_is_pixel_identical_by_default_and_a_noop_outside_flex_grid() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);

    let plain = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 120px; height: 40px; }
        #grid { display: grid; width: 120px; height: 40px; grid-template-columns: 60px 60px; grid-template-rows: 40px; }
        .item { width: 60px; height: 40px; background: #ff0000; }
        #grid-item { background: #0000ff; }
    </style><body><div id="flex"><div class="item"></div><div class="item"></div></div><div id="grid"><div class="item"></div><div id="grid-item" class="item"></div></div></body>"#;
    let explicit_zero = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 120px; height: 40px; }
        #grid { display: grid; width: 120px; height: 40px; grid-template-columns: 60px 60px; grid-template-rows: 40px; }
        .item { width: 60px; height: 40px; background: #ff0000; order: 0; }
        #grid-item { background: #0000ff; order: +0; }
    </style><body><div id="flex"><div class="item"></div><div class="item"></div></div><div id="grid"><div class="item"></div><div id="grid-item" class="item"></div></div></body>"#;
    let (plain_scene, _, plain_frame) = render_markup(&cpu, "order-default-plain", plain, size);
    let (zero_scene, _, zero_frame) = render_markup(&cpu, "order-default-zero", explicit_zero, size);
    assert_eq!(
        plain_frame.frame.pixels(),
        zero_frame.frame.pixels(),
        "absent order and explicit order:0/+0 must render pixel-identically"
    );
    assert_gpu_parity(&plain_scene, &plain_frame.frame, "order-default-plain");
    assert_gpu_parity(&zero_scene, &zero_frame.frame, "order-default-zero");

    let block_plain = r#"<style>
        html, body { margin: 0; }
        #a { width: 80px; height: 60px; background: #ff0000; }
        #b { width: 80px; height: 60px; margin-top: -30px; background: #0000ff; }
    </style><body><div id="a"></div><div id="b"></div></body>"#;
    let block_ordered = r#"<style>
        html, body { margin: 0; }
        #a { width: 80px; height: 60px; background: #ff0000; order: 5; }
        #b { width: 80px; height: 60px; margin-top: -30px; background: #0000ff; order: -5; }
    </style><body><div id="a"></div><div id="b"></div></body>"#;
    let (plain_scene, _, plain_frame) = render_markup(&cpu, "order-block-plain", block_plain, size);
    let (ordered_scene, _, ordered_frame) =
        render_markup(&cpu, "order-block-ordered", block_ordered, size);
    assert_eq!(
        plain_frame.frame.pixels(),
        ordered_frame.frame.pixels(),
        "order must be a layout and paint no-op outside flex/grid containers"
    );
    assert_gpu_parity(&plain_scene, &plain_frame.frame, "order-block-plain");
    assert_gpu_parity(&ordered_scene, &ordered_frame.frame, "order-block-ordered");
}

#[test]
fn order_applies_independently_in_nested_flex_grid_and_forced_states() {
    let cpu = renderer();
    let size = Vec2::new(260.0, 100.0);

    let nested = r#"<style>
        html, body { margin: 0; }
        #outer { display: flex; width: 240px; height: 60px; }
        #inner { display: flex; width: 120px; height: 60px; order: -2; }
        #sib { width: 60px; height: 60px; background: #ff00ff; order: -1; }
        #grid { display: grid; width: 60px; height: 60px; grid-template-columns: 30px 30px; grid-template-rows: 60px; order: 1; }
        #y { width: 60px; height: 60px; background: #0000ff; order: -1; }
        #x { width: 60px; height: 60px; background: #ff0000; order: 2; }
        #grid-a { width: 30px; height: 60px; background: #ffff00; order: 3; }
        #grid-b { width: 30px; height: 60px; background: #00ffff; order: -3; }
    </style><body><div id="outer">
        <div id="sib"></div>
        <div id="inner"><div id="x"></div><div id="y"></div></div>
        <div id="grid"><div id="grid-a"></div><div id="grid-b"></div></div>
    </div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "order-nested", nested, size);
    assert_pixel_near(&frame.frame, 30, 30, [0, 0, 255, 255], 2, "inner sorted y before x");
    assert_pixel_near(&frame.frame, 90, 30, [255, 0, 0, 255], 2, "inner x second");
    assert_pixel_near(&frame.frame, 150, 30, [255, 0, 255, 255], 2, "outer sib second");
    assert_pixel_near(&frame.frame, 195, 30, [0, 255, 255, 255], 2, "grid grid-b first cell");
    assert_pixel_near(&frame.frame, 225, 30, [255, 255, 0, 255], 2, "grid grid-a second cell");
    assert_gpu_parity(&scene, &frame.frame, "order-nested");

    let forced_markup = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 120px; height: 60px; }
        #a { width: 60px; height: 60px; background: #ff0000; order: 2; }
        #b { width: 60px; height: 60px; background: #00ff00; order: -1; }
        #a:hover { order: -5; }
    </style><body><div id="flex"><div id="a"></div><div id="b"></div></div></body>"#;
    let (scene, host, frame) = render_markup(&cpu, "order-forced", forced_markup, size);
    assert_pixel_near(&frame.frame, 30, 30, [0, 255, 0, 255], 2, "default b order -1 at x0");
    assert_pixel_near(&frame.frame, 90, 30, [255, 0, 0, 255], 2, "default a order 2 at x60");
    let mut forced = ForcedStates::new();
    forced.insert_state("a", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, forced);
    assert_no_order_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 30, 30, [255, 0, 0, 255], 2, "forced hover order -5 moves a to x0");
    assert_pixel_near(&hovered.frame, 90, 30, [0, 255, 0, 255], 2, "forced hover moves b to x60");
}

#[test]
fn materialization_orders_direct_flex_grid_children_and_keeps_z_index_precedence() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 240px; height: 60px; }
        .item { width: 60px; height: 60px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; z-index: 2; }
        #c { background: #0000ff; order: 0; }
        #d { background: #ffff00; order: -5; z-index: -1; }
    </style><body><div id="flex">
        <div id="a" class="item"></div><div id="b" class="item"></div>
        <div id="c" class="item"></div><div id="d" class="item"></div>
    </div></body>"#;
    let size = Vec2::new(260.0, 80.0);
    let (mut scene, host) = scene_with_html("order-materialize", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("order")),
        "{warnings:?}"
    );
    assert!(created.iter().any(|node| node.as_str() == "html:a"));
    assert_eq!(
        child_ids(&scene, "html:flex"),
        vec![
            "html:d".to_string(),
            "html:c".to_string(),
            "html:a".to_string(),
            "html:b".to_string(),
        ],
        "materialized flex children follow negative z, flow order-modified ties, then positive z"
    );

    let nested_markup = r#"<style>
        html, body { margin: 0; }
        #outer { display: flex; width: 120px; height: 60px; }
        #inner { display: flex; width: 60px; height: 60px; order: -1; }
        #sib { width: 60px; height: 60px; background: #0000ff; order: 1; }
        #y { width: 30px; height: 60px; background: #00ff00; order: -1; }
        #x { width: 30px; height: 60px; background: #ff0000; order: 2; }
    </style><body><div id="outer"><div id="inner"><div id="x"></div><div id="y"></div></div><div id="sib"></div></div></body>"#;
    let (mut nested_scene, nested_host) =
        scene_with_html("order-materialize-nested", nested_markup, size);
    materialize_html_report(&mut nested_scene, &nested_host, &text).expect("materialize nested");
    assert_eq!(
        child_ids(&nested_scene, "html:outer"),
        vec!["html:inner".to_string(), "html:sib".to_string()],
        "outer direct children materialize in order-modified sequence"
    );
    assert_eq!(
        child_ids(&nested_scene, "html:inner"),
        vec!["html:y".to_string(), "html:x".to_string()],
        "nested container materializes its own children independently"
    );
}

#[test]
fn materialized_order_overlap_renders_like_appended_and_matches_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 180px; height: 60px; }
        .item { width: 60px; height: 60px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; }
        #c { background: #0000ff; order: 0; }
    </style><body><div id="flex">
        <div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div>
    </div></body>"#;
    let size = Vec2::new(200.0, 80.0);
    let cpu = renderer();
    let (appended_scene, _) = scene_with_html("order-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_order_warnings(&appended);
    assert_pixel_near(&appended.frame, 30, 30, [0, 255, 0, 255], 2, "appended x0 b");
    assert_pixel_near(&appended.frame, 90, 30, [0, 0, 255, 255], 2, "appended x60 c");
    assert_pixel_near(&appended.frame, 150, 30, [255, 0, 0, 255], 2, "appended x120 a");

    let (mut scene, host) = scene_with_html("order-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(!created.is_empty());
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("order")),
        "{warnings:?}"
    );
    assert_eq!(
        child_ids(&scene, "html:flex"),
        vec!["html:b".to_string(), "html:c".to_string(), "html:a".to_string()]
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_order_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 30, 30, [0, 255, 0, 255], 2, "materialized x0 b");
    assert_pixel_near(&materialized.frame, 90, 30, [0, 0, 255, 255], 2, "materialized x60 c");
    assert_pixel_near(&materialized.frame, 150, 30, [255, 0, 0, 255], 2, "materialized x120 a");
    assert_gpu_parity(&appended_scene, &appended.frame, "order-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "order-materialize scene");
}

#[test]
fn html_frame_semantic_export_emits_order_and_reorders_traversal_without_parity_feature() {
    let size = Vec2::new(240.0, 180.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #flex { display: flex; width: 180px; height: 60px; }
        #grid { display: grid; width: 120px; height: 60px; grid-template-columns: 60px 60px; grid-template-rows: 60px; }
        .item { width: 60px; height: 60px; }
        #a { background: #ff0000; order: 2; }
        #b { background: #00ff00; order: -1; }
        #c { background: #0000ff; order: 0; }
        #grid-a { background: #ffff00; order: 3; }
        #grid-b { background: #00ffff; order: -2; }
        #blocked { width: 40px; height: 20px; order: 5; }
        #zero { width: 40px; height: 20px; order: 0; }
        #a:hover { order: -5; }
    </style><body>
        <div id="flex"><div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div></div>
        <div id="grid"><div id="grid-a" class="item"></div><div id="grid-b" class="item"></div></div>
        <div id="blocked"></div><div id="zero"></div>
    </body>"#;
    let (scene, host) = scene_with_html("order-export", markup, size);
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
    assert_no_export_order_warnings(&export);
    for identifier in ["html:a", "html:b", "html:c", "html:grid-a", "html:grid-b", "html:blocked", "html:zero"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    assert!(element_style(&export.html, "html:a").contains("order:2;"), "{}", export.html);
    assert!(element_style(&export.html, "html:b").contains("order:-1;"));
    assert!(
        !element_style(&export.html, "html:c").contains("order:"),
        "order:0 must not emit an order declaration"
    );
    assert!(element_style(&export.html, "html:grid-a").contains("order:3;"));
    assert!(element_style(&export.html, "html:grid-b").contains("order:-2;"));
    assert!(element_style(&export.html, "html:blocked").contains("order:5;"));
    assert!(
        !element_style(&export.html, "html:zero").contains("order:"),
        "order:0 must not emit an order declaration"
    );

    let position = |marker: &str| {
        export
            .html
            .find(marker)
            .unwrap_or_else(|| panic!("missing {marker} in {}", export.html))
    };
    assert!(
        position("data-ninocut-id=\"html:b\"") < position("data-ninocut-id=\"html:c\"")
            && position("data-ninocut-id=\"html:c\"") < position("data-ninocut-id=\"html:a\""),
        "flex children must be emitted in order-modified sequence b,c,a: {}",
        export.html
    );
    assert!(
        position("data-ninocut-id=\"html:grid-b\"") < position("data-ninocut-id=\"html:grid-a\""),
        "grid children must be emitted in order-modified sequence grid-b,grid-a: {}",
        export.html
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("a", InteractionState::Hover);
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
    assert_no_export_order_warnings(&hovered);
    assert!(
        element_style(&hovered.html, "html:a").contains("order:-5;"),
        "forced hover order must be emitted: {}",
        hovered.html
    );
    let position = |html: &str, marker: &str| {
        html.find(marker)
            .unwrap_or_else(|| panic!("missing {marker} in {html}"))
    };
    assert!(
        position(&hovered.html, "data-ninocut-id=\"html:a\"")
            < position(&hovered.html, "data-ninocut-id=\"html:b\"")
            && position(&hovered.html, "data-ninocut-id=\"html:b\"")
                < position(&hovered.html, "data-ninocut-id=\"html:c\""),
        "forced hover must emit children in order-modified sequence a,b,c: {}",
        hovered.html
    );
}
