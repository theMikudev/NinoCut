//! M40 CSS `grid-auto-flow` v1 engine integration: row dense hole
//! filling, column sparse/dense implicit columns, nested grids, forced
//! states, materialization with order-modified sequence, semantic HTML frame
//! export positions without a grid parity feature, and CPU/GPU parity.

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
            "supported grid-auto-flow must not diagnose: {:?}",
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
            "supported grid-auto-flow export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                !name.contains("grid") && !name.contains("auto-flow") && !name.contains("auto_flow"),
                "grid-auto-flow must not report a parity feature: {feature:?}"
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
fn grid_auto_flow_row_dense_fills_holes_sparse_leaves_them_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 200.0);
    let markup = |flow: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; grid-auto-flow: {flow}; width: 200px; grid-template-columns: 100px 100px; }}
                .item {{ width: 100px; height: 50px; }}
                #a {{ background: #ff0000; }}
                #wide {{ grid-column: span 2; width: 200px; background: #00ff00; }}
                #c {{ background: #0000ff; }}
            </style><body><div id="grid">
                <div id="a" class="item"></div>
                <div id="wide" class="item"></div>
                <div id="c" class="item"></div>
            </div></body>"#
        )
    };

    let (dense_scene, _, dense) = render_markup(&cpu, "grid-row-dense", &markup("row dense"), size);
    assert_pixel_near(&dense.frame, 50, 25, [255, 0, 0, 255], 2, "row dense a at row1 col1");
    assert_pixel_near(&dense.frame, 150, 25, [0, 0, 255, 255], 2, "row dense c fills row1 col2 hole");
    assert_pixel_near(&dense.frame, 100, 75, [0, 255, 0, 255], 2, "row dense wide spans row2");
    assert_pixel_near(&dense.frame, 50, 125, [0, 0, 0, 255], 2, "row dense has no row3");
    assert_gpu_parity(&dense_scene, &dense.frame, "grid-row-dense");

    let (sparse_scene, _, sparse) = render_markup(&cpu, "grid-row-sparse", &markup("row"), size);
    assert_pixel_near(&sparse.frame, 50, 25, [255, 0, 0, 255], 2, "row sparse a at row1 col1");
    assert_pixel_near(&sparse.frame, 150, 25, [0, 0, 0, 255], 2, "row sparse leaves row1 col2 hole");
    assert_pixel_near(&sparse.frame, 100, 75, [0, 255, 0, 255], 2, "row sparse wide spans row2");
    assert_pixel_near(&sparse.frame, 50, 125, [0, 0, 255, 255], 2, "row sparse c advances to row3");
    assert_gpu_parity(&sparse_scene, &sparse.frame, "grid-row-sparse");
}

#[test]
fn grid_auto_flow_column_sparse_dense_implicit_columns_and_gpu_parity() {
    let cpu = renderer();
    let size = Vec2::new(320.0, 180.0);
    let hole_markup = |flow: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; grid-auto-flow: {flow}; width: 300px; grid-template-rows: 50px 50px; grid-template-columns: 100px; }}
                .item {{ width: 100px; height: 50px; }}
                #a {{ background: #ff0000; }}
                #wide {{ grid-row: span 2; background: #00ff00; }}
                #c {{ background: #0000ff; }}
            </style><body><div id="grid">
                <div id="a" class="item"></div>
                <div id="wide" class="item"></div>
                <div id="c" class="item"></div>
            </div></body>"#
        )
    };

    let (dense_scene, _, dense) =
        render_markup(&cpu, "grid-column-dense", &hole_markup("column dense"), size);
    assert_pixel_near(&dense.frame, 50, 25, [255, 0, 0, 255], 2, "column dense a at col1 row1");
    assert_pixel_near(&dense.frame, 150, 25, [0, 255, 0, 255], 2, "column dense wide spans col2");
    assert_pixel_near(&dense.frame, 50, 75, [0, 0, 255, 255], 2, "column dense c fills col1 row2 hole");
    assert_gpu_parity(&dense_scene, &dense.frame, "grid-column-dense");

    let (sparse_scene, _, sparse) =
        render_markup(&cpu, "grid-column-sparse", &hole_markup("column"), size);
    assert_pixel_near(&sparse.frame, 50, 25, [255, 0, 0, 255], 2, "column sparse a at col1 row1");
    assert_pixel_near(&sparse.frame, 150, 25, [0, 255, 0, 255], 2, "column sparse wide spans col2");
    assert_pixel_near(&sparse.frame, 50, 75, [0, 0, 0, 255], 2, "column sparse leaves col1 row2 hole");
    assert_pixel_near(&sparse.frame, 250, 25, [0, 0, 255, 255], 2, "column sparse c advances to col3");
    assert_gpu_parity(&sparse_scene, &sparse.frame, "grid-column-sparse");

    let growth = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
        #d { background: #ffff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div><div id="b" class="item"></div>
        <div id="c" class="item"></div><div id="d" class="item"></div>
    </div></body>"#;
    let (growth_scene, _, growth_frame) = render_markup(&cpu, "grid-column-growth", growth, size);
    assert_pixel_near(&growth_frame.frame, 50, 25, [255, 0, 0, 255], 2, "column growth a col1 row1");
    assert_pixel_near(&growth_frame.frame, 50, 75, [0, 255, 0, 255], 2, "column growth b col1 row2");
    assert_pixel_near(&growth_frame.frame, 150, 25, [0, 0, 255, 255], 2, "column growth c col2 row1");
    assert_pixel_near(&growth_frame.frame, 150, 75, [255, 255, 0, 255], 2, "column growth d col2 row2");
    assert_gpu_parity(&growth_scene, &growth_frame.frame, "grid-column-growth");
}

#[test]
fn grid_auto_flow_nested_grids_and_forced_states_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(320.0, 140.0);

    let nested = r#"<style>
        html, body { margin: 0; }
        #outer { display: grid; grid-auto-flow: column; width: 300px; height: 80px; grid-template-rows: 80px; grid-template-columns: 100px; column-gap: 10px; }
        .outer-item { width: 100px; height: 80px; }
        #o1 { background: #ff0000; }
        #o2 { background: #ff00ff; }
        #inner { display: grid; grid-auto-flow: row dense; width: 100px; height: 80px; grid-template-columns: 40px 40px; grid-template-rows: 30px 30px; column-gap: 5px; row-gap: 5px; }
        .inner-item { width: 40px; height: 30px; }
        #i1 { background: #00ff00; }
        #i2 { grid-column: span 2; width: 80px; background: #0000ff; }
        #i3 { background: #ffff00; }
    </style><body><div id="outer">
        <div id="o1" class="outer-item"></div>
        <div id="inner">
            <div id="i1" class="inner-item"></div>
            <div id="i2" class="inner-item"></div>
            <div id="i3" class="inner-item"></div>
        </div>
        <div id="o2" class="outer-item"></div>
    </div></body>"#;
    let (nested_scene, _, nested_frame) = render_markup(&cpu, "grid-nested", nested, size);
    assert_pixel_near(&nested_frame.frame, 50, 40, [255, 0, 0, 255], 2, "outer column flow o1");
    assert_pixel_near(&nested_frame.frame, 260, 40, [255, 0, 255, 255], 2, "outer column flow o2");
    assert_pixel_near(&nested_frame.frame, 130, 15, [0, 255, 0, 255], 2, "inner dense i1");
    assert_pixel_near(&nested_frame.frame, 150, 50, [0, 0, 255, 255], 2, "inner dense i2 second row span");
    assert_pixel_near(&nested_frame.frame, 175, 15, [255, 255, 0, 255], 2, "inner dense i3 fills row1 col2 hole");
    assert_gpu_parity(&nested_scene, &nested_frame.frame, "grid-nested");

    let forced_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row; width: 200px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
        #grid:hover { grid-auto-flow: column; }
        #grid:focus { grid-auto-flow: column dense; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (forced_scene, host, normal) = render_markup(&cpu, "grid-forced", forced_markup, size);
    assert_pixel_near(&normal.frame, 50, 25, [255, 0, 0, 255], 2, "normal row flow a");
    assert_pixel_near(&normal.frame, 150, 25, [0, 255, 0, 255], 2, "normal row flow b");
    assert_pixel_near(&normal.frame, 50, 75, [0, 0, 255, 255], 2, "normal row flow c");
    assert_gpu_parity(&forced_scene, &normal.frame, "grid-forced-normal");

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = render_forced(&cpu, &forced_scene, &host, hover);
    assert_no_grid_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 50, 25, [255, 0, 0, 255], 2, "hover column flow a");
    assert_pixel_near(&hovered.frame, 50, 75, [0, 255, 0, 255], 2, "hover column flow b");
    assert_pixel_near(&hovered.frame, 150, 25, [0, 0, 255, 255], 2, "hover column flow c");

    let mut focus = ForcedStates::new();
    focus.insert_state("grid", InteractionState::Focus);
    let focused = render_forced(&cpu, &forced_scene, &host, focus);
    assert_no_grid_warnings(&focused);
    assert_pixel_near(&focused.frame, 50, 25, [255, 0, 0, 255], 2, "focus column dense a");
    assert_pixel_near(&focused.frame, 50, 75, [0, 255, 0, 255], 2, "focus column dense b");
    assert_pixel_near(&focused.frame, 150, 25, [0, 0, 255, 255], 2, "focus column dense c");
}

#[test]
fn materialized_grid_auto_flow_preserves_dense_positions_order_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row dense; width: 200px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 50px; }
        #a { background: #ff0000; order: 2; }
        #wide { grid-column: span 2; width: 200px; background: #00ff00; order: 0; }
        #c { background: #0000ff; order: -1; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="wide" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("grid-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_grid_warnings(&appended);
    assert_pixel_near(&appended.frame, 50, 25, [0, 0, 255, 255], 2, "appended c order -1 at row1 col1");
    assert_pixel_near(&appended.frame, 150, 25, [255, 0, 0, 255], 2, "appended a dense fills row1 col2");
    assert_pixel_near(&appended.frame, 100, 75, [0, 255, 0, 255], 2, "appended wide spans row2");

    let (mut scene, host) = scene_with_html("grid-materialize-scene", markup, size);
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
    assert_pixel_near(&materialized.frame, 50, 25, [0, 0, 255, 255], 2, "materialized c row1 col1");
    assert_pixel_near(&materialized.frame, 150, 25, [255, 0, 0, 255], 2, "materialized a row1 col2");
    assert_pixel_near(&materialized.frame, 100, 75, [0, 255, 0, 255], 2, "materialized wide row2");
    assert_gpu_parity(&appended_scene, &appended.frame, "grid-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "grid-materialize scene");
}

#[test]
fn html_frame_semantic_export_uses_column_grid_positions_order_without_grid_parity_feature() {
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column dense; width: 200px; height: 100px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px; }
        #a { width: 100px; height: 50px; background: #ff0000; order: 2; }
        #b { width: 100px; height: 50px; background: #00ff00; order: -1; }
        #c { width: 100px; height: 50px; background: #0000ff; order: 0; }
        #grid:hover { grid-auto-flow: row; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div>
    </div></body>"#;
    let (scene, host) = scene_with_html("grid-export", markup, size);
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
    assert_no_export_grid_warnings(&export);
    for identifier in ["html:a", "html:b", "html:c"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    let a_style = element_style(&export.html, "html:a");
    assert!(b_style.contains("order:-1;"), "{b_style}");
    assert!(!c_style.contains("order:"), "order:0 must not emit: {c_style}");
    assert!(a_style.contains("order:2;"), "{a_style}");
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,0,0);"),
        "b at column 1 row 1: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,0,50);"),
        "c at column 1 row 2: {c_style}"
    );
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,100,0);"),
        "a dense at column 2 row 1: {a_style}"
    );
    assert!(
        !a_style.contains("grid-auto-flow") && !b_style.contains("grid-auto-flow"),
        "semantic export must not add a grid parity feature"
    );
    let position = |marker: &str| {
        export
            .html
            .find(marker)
            .unwrap_or_else(|| panic!("missing {marker} in {}", export.html))
    };
    assert!(
        position("data-ninocut-id=\"html:b\"") < position("data-ninocut-id=\"html:c\"")
            && position("data-ninocut-id=\"html:c\"")
                < position("data-ninocut-id=\"html:a\""),
        "grid children must be emitted in order-modified sequence b,c,a: {}",
        export.html
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, hover);
    let hovered = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hover export");
    assert_no_export_grid_warnings(&hovered);
    let hovered_b = element_style(&hovered.html, "html:b");
    let hovered_c = element_style(&hovered.html, "html:c");
    let hovered_a = element_style(&hovered.html, "html:a");
    assert!(hovered_b.contains("transform:matrix(1,0,0,1,0,0);"), "{hovered_b}");
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,100,0);"),
        "hover row flow c at row 1 column 2: {hovered_c}"
    );
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,50);"),
        "hover row flow a at row 2 column 1: {hovered_a}"
    );
    assert!(
        !hovered_a.contains("grid-auto-flow") && !hovered_b.contains("grid-auto-flow"),
        "forced-state export must not add a grid parity feature"
    );
    let position = |html: &str, marker: &str| {
        html.find(marker)
            .unwrap_or_else(|| panic!("missing {marker} in {html}"))
    };
    assert!(
        position(&hovered.html, "data-ninocut-id=\"html:b\"")
            < position(&hovered.html, "data-ninocut-id=\"html:c\"")
            && position(&hovered.html, "data-ninocut-id=\"html:c\"")
                < position(&hovered.html, "data-ninocut-id=\"html:a\""),
        "forced hover must keep order-modified traversal b,c,a: {}",
        hovered.html
    );
}
