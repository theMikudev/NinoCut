//! M40 CSS `grid-auto-rows`/`grid-auto-columns` v1 engine integration:
//! default pixel identity, implicit track cycling in row/column flows with
//! explicit and empty templates, fixed/percent/fr/auto sizing with spans and
//! gaps, dense placement and order-modified sequence, materialization,
//! semantic HTML frame export positions without a grid parity feature,
//! forced states, and CPU/GPU parity.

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

fn assert_no_grid_warnings(rendered: &RenderedFrame) {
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
            "supported grid-auto tracks must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_grid_warnings(export: &HtmlFrameExport) {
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
            "supported grid-auto tracks export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                !name.contains("grid")
                    && !name.contains("auto-flow")
                    && !name.contains("auto_flow")
                    && !name.contains("auto-row")
                    && !name.contains("auto_rows")
                    && !name.contains("auto-col")
                    && !name.contains("auto_col")
                    && !name.contains("auto_track"),
                "grid-auto tracks must not report a parity feature: {feature:?}"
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
    assert_eq!(
        cpu.width(),
        rendered.frame.width(),
        "{label}: width"
    );
    assert_eq!(
        cpu.height(),
        rendered.frame.height(),
        "{label}: height"
    );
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
    assert_no_grid_warnings(&frame);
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
fn grid_auto_tracks_default_output_is_pixel_identical_to_explicit_auto() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 160.0);
    let markup = |extra: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 200px; grid-template-columns: 100px 100px; {extra} }}
                .item {{ width: 100px; height: 50px; }}
                #a {{ background: #ff0000; }}
                #b {{ background: #00ff00; }}
                #c {{ background: #0000ff; }}
            </style><body><div id="grid">
                <div id="a" class="item"></div>
                <div id="b" class="item"></div>
                <div id="c" class="item"></div>
            </div></body>"#
        )
    };
    let (_, _, base) = render_markup(&cpu, "grid-auto-default-base", &markup(""), size);
    let (_, _, explicit) = render_markup(
        &cpu,
        "grid-auto-default-explicit",
        &markup("grid-auto-rows: auto; grid-auto-columns: auto;"),
        size,
    );
    assert_eq!(base.frame.width(), explicit.frame.width());
    assert_eq!(base.frame.height(), explicit.frame.height());
    assert_eq!(
        base.frame.pixels(),
        explicit.frame.pixels(),
        "default grid-auto tracks must be pixel-identical to explicit auto"
    );
    assert_pixel_near(&base.frame, 50, 25, [255, 0, 0, 255], 2, "default a row0 col0");
    assert_pixel_near(&base.frame, 150, 25, [0, 255, 0, 255], 2, "default b row0 col1");
    assert_pixel_near(&base.frame, 50, 75, [0, 0, 255, 255], 2, "default c row1 col0");
    assert_pixel_near(&base.frame, 150, 75, [0, 0, 0, 255], 2, "default row1 col1 empty");
    assert_pixel_near(&base.frame, 50, 125, [0, 0, 0, 255], 2, "default no row2");
}

#[test]
fn grid_auto_rows_template_plus_implicit_fixed_fr_tracks_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 240.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 200px; grid-template-columns: 100px 100px; grid-template-rows: 40px; grid-auto-rows: 20px 60px 1fr; }
        .item { width: 100px; }
        #a, #b { height: 40px; background: #ff0000; }
        #c, #d { height: 20px; background: #00ff00; }
        #e, #f { height: 60px; background: #0000ff; }
        #g, #h { height: 80px; background: #ffff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div><div id="b" class="item"></div>
        <div id="c" class="item"></div><div id="d" class="item"></div>
        <div id="e" class="item"></div><div id="f" class="item"></div>
        <div id="g" class="item"></div><div id="h" class="item"></div>
    </div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "grid-auto-rows-fixed-fr", markup, size);
    assert_pixel_near(&frame.frame, 50, 20, [255, 0, 0, 255], 2, "template row red");
    assert_pixel_near(&frame.frame, 150, 20, [255, 0, 0, 255], 2, "template row col2 red");
    assert_pixel_near(&frame.frame, 50, 50, [0, 255, 0, 255], 2, "implicit row idx0 green");
    assert_pixel_near(&frame.frame, 50, 70, [0, 0, 255, 255], 2, "implicit row idx1 blue");
    assert_pixel_near(&frame.frame, 50, 110, [0, 0, 255, 255], 2, "idx1 row bottom blue");
    assert_pixel_near(&frame.frame, 50, 140, [255, 255, 0, 255], 2, "implicit row idx2 1fr yellow");
    assert_pixel_near(&frame.frame, 150, 190, [255, 255, 0, 255], 2, "fr row bottom yellow");
    assert_pixel_near(&frame.frame, 50, 210, [0, 0, 0, 255], 2, "outside grid height black");
    assert_gpu_parity(&scene, &frame.frame, "grid-auto-rows-fixed-fr");
}

#[test]
fn grid_auto_rows_percent_and_auto_intrinsic_spans_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 200.0);
    let percent_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 200px; grid-template-columns: 100px; grid-auto-rows: 50% 25%; row-gap: 10px; }
        .item { width: 100px; }
        #a { height: 100px; background: #ff0000; }
        #b { height: 50px; background: #00ff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
    </div></body>"#;
    let (percent_scene, _, percent) =
        render_markup(&cpu, "grid-auto-rows-percent", percent_markup, size);
    assert_pixel_near(&percent.frame, 50, 50, [255, 0, 0, 255], 2, "50% implicit row red");
    assert_pixel_near(&percent.frame, 50, 105, [0, 0, 0, 255], 2, "row gap black");
    assert_pixel_near(&percent.frame, 50, 135, [0, 255, 0, 255], 2, "25% implicit row green");
    assert_pixel_near(&percent.frame, 50, 170, [0, 0, 0, 255], 2, "below implicit rows black");
    assert_gpu_parity(&percent_scene, &percent.frame, "grid-auto-rows-percent");

    let auto_size = Vec2::new(240.0, 180.0);
    let auto_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 220px; grid-template-columns: 100px 100px; grid-auto-rows: auto 30px; column-gap: 20px; row-gap: 5px; }
        .item { width: 100px; }
        #a { height: 25px; background: #ff0000; }
        #b { height: 12px; background: #00ff00; }
        #c, #d { height: 10px; background: #0000ff; }
        #wide { grid-column: span 2; grid-row: span 2; width: 220px; height: 70px; background: #ffff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
        <div id="d" class="item"></div>
        <div id="wide" class="item"></div>
    </div></body>"#;
    let (auto_scene, _, auto) = render_markup(&cpu, "grid-auto-rows-intrinsic", auto_markup, auto_size);
    assert_pixel_near(&auto.frame, 50, 10, [255, 0, 0, 255], 2, "auto row idx0 a red");
    assert_pixel_near(&auto.frame, 150, 5, [0, 255, 0, 255], 2, "auto row idx0 b green");
    assert_pixel_near(&auto.frame, 150, 20, [0, 0, 0, 255], 2, "auto row idx0 below b black");
    assert_pixel_near(&auto.frame, 50, 35, [0, 0, 255, 255], 2, "fixed row idx1 blue");
    assert_pixel_near(&auto.frame, 50, 70, [255, 255, 0, 255], 2, "spanning auto row idx2 yellow");
    assert_pixel_near(&auto.frame, 50, 130, [255, 255, 0, 255], 2, "spanning fixed row idx3 yellow");
    assert_pixel_near(&auto.frame, 50, 142, [0, 0, 0, 255], 2, "below auto intrinsic rows black");
    assert_gpu_parity(&auto_scene, &auto.frame, "grid-auto-rows-intrinsic");
}

#[test]
fn grid_auto_columns_template_less_and_column_flow_cycling_match_gpu() {
    let cpu = renderer();
    let row_size = Vec2::new(240.0, 120.0);
    let row_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; grid-template-columns: none; grid-auto-columns: 100px; grid-auto-rows: 30px; }
        .item { height: 30px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (row_scene, _, row_frame) =
        render_markup(&cpu, "grid-auto-columns-template-less", row_markup, row_size);
    assert_pixel_near(&row_frame.frame, 50, 15, [255, 0, 0, 255], 2, "template-less implicit column a");
    assert_pixel_near(&row_frame.frame, 50, 45, [0, 255, 0, 255], 2, "template-less implicit column b");
    assert_pixel_near(&row_frame.frame, 50, 75, [0, 0, 255, 255], 2, "template-less implicit column c");
    assert_pixel_near(&row_frame.frame, 150, 15, [0, 0, 0, 255], 2, "template-less second column unused");
    assert_gpu_parity(&row_scene, &row_frame.frame, "grid-auto-columns-template-less");

    let column_size = Vec2::new(360.0, 80.0);
    let column_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 360px; height: 40px; grid-template-rows: none; grid-auto-rows: 40px; grid-template-columns: 50px; grid-auto-columns: 30px 70px; column-gap: 10px; }
        .item { height: 40px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
        #d { background: #ffff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
        <div id="d" class="item"></div>
    </div></body>"#;
    let (column_scene, _, column_frame) =
        render_markup(&cpu, "grid-auto-columns-column-flow", column_markup, column_size);
    assert_pixel_near(&column_frame.frame, 25, 20, [255, 0, 0, 255], 2, "template column a");
    assert_pixel_near(&column_frame.frame, 75, 20, [0, 255, 0, 255], 2, "implicit col idx0 b");
    assert_pixel_near(&column_frame.frame, 135, 20, [0, 0, 255, 255], 2, "implicit col idx1 c");
    assert_pixel_near(&column_frame.frame, 195, 20, [255, 255, 0, 255], 2, "implicit col idx0 wraps d");
    assert_pixel_near(&column_frame.frame, 55, 20, [0, 0, 0, 255], 2, "column gap 1 black");
    assert_pixel_near(&column_frame.frame, 95, 20, [0, 0, 0, 255], 2, "column gap 2 black");
    assert_pixel_near(&column_frame.frame, 220, 20, [0, 0, 0, 255], 2, "after implicit columns black");
    assert_gpu_parity(&column_scene, &column_frame.frame, "grid-auto-columns-column-flow");
}

#[test]
fn materialized_grid_auto_tracks_preserve_dense_positions_order_and_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row dense; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 30px 70px; }
        .item { width: 100px; }
        #a { height: 30px; background: #ff0000; order: 2; }
        #wide { grid-column: span 2; width: 200px; height: 70px; background: #00ff00; order: 0; }
        #c { height: 30px; background: #0000ff; order: -1; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="wide" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("grid-auto-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_grid_warnings(&appended);
    assert_pixel_near(&appended.frame, 50, 15, [0, 0, 255, 255], 2, "appended c order -1 row0 col0");
    assert_pixel_near(&appended.frame, 150, 15, [255, 0, 0, 255], 2, "appended a dense row0 col1");
    assert_pixel_near(&appended.frame, 100, 65, [0, 255, 0, 255], 2, "appended wide spans row1");
    assert_pixel_near(&appended.frame, 50, 115, [0, 0, 0, 255], 2, "appended no row2");

    let (mut scene, host) = scene_with_html("grid-auto-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(created.iter().any(|node| node.as_str() == "html:a"));
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.code.contains("grid") || warning.code.contains("order")),
        "{warnings:?}"
    );
    assert_eq!(
        child_ids(&scene, "html:grid"),
        vec![
            "html:c".to_string(),
            "html:wide".to_string(),
            "html:a".to_string(),
        ],
        "materialized grid children follow order-modified sequence"
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 50, 15, [0, 0, 255, 255], 2, "materialized c row0 col0");
    assert_pixel_near(&materialized.frame, 150, 15, [255, 0, 0, 255], 2, "materialized a row0 col1");
    assert_pixel_near(&materialized.frame, 100, 65, [0, 255, 0, 255], 2, "materialized wide row1");
    assert_gpu_parity(&appended_scene, &appended.frame, "grid-auto-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "grid-auto-materialize scene");
}

#[test]
fn html_frame_semantic_export_and_forced_states_use_implicit_positions_without_grid_parity_feature() {
    let size = Vec2::new(240.0, 160.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 30px 50px; }
        #a { width: 100px; height: 30px; background: #ff0000; order: 2; }
        #b { width: 100px; height: 30px; background: #00ff00; order: -1; }
        #c { width: 100px; height: 30px; background: #0000ff; order: 0; }
        #grid:hover { grid-auto-rows: 60px; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div>
    </div></body>"#;
    let (scene, host) = scene_with_html("grid-auto-export", markup, size);
    let cpu = renderer();
    let normal = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&normal);
    assert_pixel_near(&normal.frame, 50, 45, [255, 0, 0, 255], 2, "normal a row1 col0 red");
    assert_pixel_near(&normal.frame, 50, 15, [0, 255, 0, 255], 2, "normal b row0 col0 green");
    assert_pixel_near(&normal.frame, 150, 15, [0, 0, 255, 255], 2, "normal c row0 col1 blue");

    let export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert_no_export_grid_warnings(&export);
    for identifier in ["html:a", "html:b", "html:c"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    assert!(
        !export.html.contains("grid-auto-rows") && !export.html.contains("grid-auto-columns"),
        "semantic export must not emit grid-auto track CSS: {}",
        export.html
    );
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    let a_style = element_style(&export.html, "html:a");
    assert!(b_style.contains("order:-1;"), "{b_style}");
    assert!(!c_style.contains("order:"), "order:0 must not emit: {c_style}");
    assert!(a_style.contains("order:2;"), "{a_style}");
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,0,0);"),
        "b at row0 col0: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,100,0);"),
        "c at row0 col1: {c_style}"
    );
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,0,30);"),
        "a at implicit row idx0 y=30: {a_style}"
    );
    let position = |html: &str, marker: &str| {
        html.find(marker)
            .unwrap_or_else(|| panic!("missing {marker} in {html}"))
    };
    assert!(
        position(&export.html, "data-ninocut-id=\"html:b\"")
            < position(&export.html, "data-ninocut-id=\"html:c\"")
            && position(&export.html, "data-ninocut-id=\"html:c\"")
                < position(&export.html, "data-ninocut-id=\"html:a\""),
        "grid children must be emitted in order-modified sequence b,c,a: {}",
        export.html
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, hover.clone());
    assert_no_grid_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 50, 45, [0, 0, 0, 255], 2, "hover a moved below row0");
    assert_pixel_near(&hovered.frame, 50, 65, [255, 0, 0, 255], 2, "hover a at row1 y=60 red");

    let mut states = HtmlStates::new();
    states.insert(host, hover);
    let hovered_export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hover export");
    assert_no_export_grid_warnings(&hovered_export);
    assert!(
        !hovered_export.html.contains("grid-auto-rows")
            && !hovered_export.html.contains("grid-auto-columns"),
        "forced-state export must not emit grid-auto track CSS: {}",
        hovered_export.html
    );
    let hovered_a = element_style(&hovered_export.html, "html:a");
    let hovered_b = element_style(&hovered_export.html, "html:b");
    let hovered_c = element_style(&hovered_export.html, "html:c");
    assert!(
        hovered_b.contains("transform:matrix(1,0,0,1,0,0);"),
        "{hovered_b}"
    );
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,100,0);"),
        "{hovered_c}"
    );
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,60);"),
        "hover a at row1 y=60: {hovered_a}"
    );
    assert!(
        position(&hovered_export.html, "data-ninocut-id=\"html:b\"")
            < position(&hovered_export.html, "data-ninocut-id=\"html:c\"")
            && position(&hovered_export.html, "data-ninocut-id=\"html:c\"")
                < position(&hovered_export.html, "data-ninocut-id=\"html:a\""),
        "forced hover must keep order-modified traversal b,c,a: {}",
        hovered_export.html
    );
}