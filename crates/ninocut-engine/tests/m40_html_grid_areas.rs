//! M40 CSS grid-template-areas and grid-area v1 engine integration:
//! named area pixels across row/column flows, area-only auto tracks, forced
//! states, materialization with order-modified sequence, semantic HTML frame
//! export positions without a grid parity feature, CPU/GPU parity, and
//! default layout pixel identity.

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
            "supported grid template areas must not diagnose: {:?}",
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
            "supported grid template areas export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                !name.contains("grid") && !name.contains("auto-flow") && !name.contains("auto_flow"),
                "grid-template-areas must not report a parity feature: {feature:?}"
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
fn named_grid_areas_place_and_span_items_matching_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 210px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            column-gap: 10px;
            row-gap: 10px;
            grid-template-areas: "header header" "nav main";
        }
        #header { grid-area: header; background: #ff0000; }
        #nav { grid-area: nav; background: #00ff00; }
        #main { grid-area: main; background: #0000ff; }
    </style><body><div id="grid">
        <div id="header"></div>
        <div id="nav"></div>
        <div id="main"></div>
    </div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "grid-areas-basic", markup, size);
    assert_pixel_near(&frame.frame, 105, 25, [255, 0, 0, 255], 2, "header spans both columns");
    assert_pixel_near(&frame.frame, 50, 85, [0, 255, 0, 255], 2, "nav bottom-left area");
    assert_pixel_near(&frame.frame, 160, 85, [0, 0, 255, 255], 2, "main bottom-right area");
    assert_pixel_near(&frame.frame, 105, 85, [0, 0, 0, 255], 2, "gap between nav and main");
    assert_pixel_near(&frame.frame, 105, 55, [0, 0, 0, 255], 2, "row gap between header and body");
    assert_gpu_parity(&scene, &frame.frame, "grid-areas-basic");

    let baseline = r#"<style>
        html, body { margin: 0; }
        #box { display: block; width: 200px; }
        #a, #b { width: 100px; height: 50px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
    </style><body><div id="box"><div id="a"></div><div id="b"></div></div></body>"#;
    let styled = r#"<style>
        html, body { margin: 0; }
        #box { display: block; width: 200px; grid-template-areas: "x y"; }
        #a, #b { width: 100px; height: 50px; }
        #a { grid-area: y; background: #ff0000; }
        #b { grid-area: x; background: #00ff00; }
    </style><body><div id="box"><div id="a"></div><div id="b"></div></div></body>"#;
    let baseline_scene = scene_with_html("grid-areas-baseline", baseline, size).0;
    let styled_scene = scene_with_html("grid-areas-nongrid", styled, size).0;
    let baseline_frame = render_cpu(&cpu, &baseline_scene);
    let styled_frame = render_cpu(&cpu, &styled_scene);
    assert_no_grid_warnings(&baseline_frame);
    assert_no_grid_warnings(&styled_frame);
    assert_eq!(
        baseline_frame.frame.pixels(),
        styled_frame.frame.pixels(),
        "grid properties on non-grid elements must not change pixels"
    );
    assert_gpu_parity(&styled_scene, &styled_frame.frame, "grid-areas-nongrid");
}

#[test]
fn named_areas_work_in_column_flow_and_forced_states_matching_gpu() {
    let cpu = renderer();
    let size = Vec2::new(320.0, 180.0);
    let column_markup = r#"<style>
        html, body { margin: 0; }
        #grid {
            display: grid;
            grid-auto-flow: column;
            width: 300px;
            grid-template-rows: 40px 30px;
            grid-auto-columns: 35px 45px 55px;
            grid-template-areas: "a . c" "d . f";
        }
        #c { grid-area: c; background: #ff0000; }
        #d { grid-area: d; background: #00ff00; }
        #f { grid-area: f; background: #0000ff; }
        #extra { background: #ffff00; }
    </style><body><div id="grid">
        <div id="c"></div>
        <div id="d"></div>
        <div id="f"></div>
        <div id="extra"></div>
    </div></body>"#;
    let (column_scene, _, column_frame) =
        render_markup(&cpu, "grid-areas-column", column_markup, size);
    assert_pixel_near(&column_frame.frame, 105, 20, [255, 0, 0, 255], 2, "area c auto column 3");
    assert_pixel_near(&column_frame.frame, 15, 55, [0, 255, 0, 255], 2, "area d column 1 row 2");
    assert_pixel_near(&column_frame.frame, 105, 55, [0, 0, 255, 255], 2, "area f column 3 row 2");
    assert_pixel_near(
        &column_frame.frame,
        15,
        20,
        [255, 255, 0, 255],
        2,
        "auto item fills first free column-flow slot",
    );
    assert_gpu_parity(&column_scene, &column_frame.frame, "grid-areas-column");

    let forced_markup = r#"<style>
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 200px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            grid-template-areas: "one two" "three four";
        }
        .item { width: 100px; height: 50px; }
        #a { grid-area: one; background: #ff0000; }
        #b { grid-area: two; background: #00ff00; }
        #grid:hover { grid-template-areas: "two one" "three four"; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
    </div></body>"#;
    let (forced_scene, host, normal) =
        render_markup(&cpu, "grid-areas-forced", forced_markup, size);
    assert_pixel_near(&normal.frame, 50, 25, [255, 0, 0, 255], 2, "normal area one red");
    assert_pixel_near(&normal.frame, 150, 25, [0, 255, 0, 255], 2, "normal area two green");
    assert_gpu_parity(&forced_scene, &normal.frame, "grid-areas-forced-normal");

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = render_forced(&cpu, &forced_scene, &host, hover);
    assert_no_grid_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 50, 25, [0, 255, 0, 255], 2, "hover swaps area two into col 1");
    assert_pixel_near(&hovered.frame, 150, 25, [255, 0, 0, 255], 2, "hover swaps area one into col 2");
}

#[test]
fn materialized_named_areas_preserve_positions_order_and_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 200px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            grid-template-areas: "one two" "three four";
        }
        .item { width: 100px; height: 50px; }
        #a { grid-area: four; background: #ff0000; order: 2; }
        #b { grid-area: one; background: #00ff00; order: -1; }
        #c { grid-area: two; background: #0000ff; order: 0; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("grid-areas-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_grid_warnings(&appended);
    assert_pixel_near(&appended.frame, 50, 25, [0, 255, 0, 255], 2, "appended b at area one");
    assert_pixel_near(&appended.frame, 150, 25, [0, 0, 255, 255], 2, "appended c at area two");
    assert_pixel_near(&appended.frame, 150, 75, [255, 0, 0, 255], 2, "appended a at area four");
    assert_pixel_near(&appended.frame, 50, 75, [0, 0, 0, 255], 2, "empty area three stays black");

    let (mut scene, host) = scene_with_html("grid-areas-materialize-scene", markup, size);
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
            "html:b".to_string(),
            "html:c".to_string(),
            "html:a".to_string(),
        ],
        "materialized grid children follow order-modified sequence"
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 50, 25, [0, 255, 0, 255], 2, "materialized b area one");
    assert_pixel_near(&materialized.frame, 150, 25, [0, 0, 255, 255], 2, "materialized c area two");
    assert_pixel_near(&materialized.frame, 150, 75, [255, 0, 0, 255], 2, "materialized a area four");
    assert_gpu_parity(&appended_scene, &appended.frame, "grid-areas-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "grid-areas-materialize scene");
}

#[test]
fn html_frame_semantic_export_uses_named_area_positions_order_without_grid_parity_feature() {
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 200px;
            height: 100px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            grid-template-areas: "one two" "three four";
        }
        .item { width: 100px; height: 50px; }
        #a { grid-area: four; background: #ff0000; order: 2; }
        #b { grid-area: one; background: #00ff00; order: -1; }
        #c { grid-area: two; background: #0000ff; order: 0; }
        #grid:hover { grid-template-areas: "two one" "four three"; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (scene, host) = scene_with_html("grid-areas-export", markup, size);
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
    let a_style = element_style(&export.html, "html:a");
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    assert!(b_style.contains("order:-1;"), "{b_style}");
    assert!(!c_style.contains("order:"), "order:0 must not emit: {c_style}");
    assert!(a_style.contains("order:2;"), "{a_style}");
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,0,0);"),
        "b at area one: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,100,0);"),
        "c at area two: {c_style}"
    );
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,100,50);"),
        "a at area four: {a_style}"
    );
    assert!(
        !a_style.contains("grid-template-areas") && !b_style.contains("grid-template-areas"),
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
    let hovered_a = element_style(&hovered.html, "html:a");
    let hovered_b = element_style(&hovered.html, "html:b");
    let hovered_c = element_style(&hovered.html, "html:c");
    assert!(
        hovered_b.contains("transform:matrix(1,0,0,1,100,0);"),
        "hover area one moves to column 2: {hovered_b}"
    );
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,0,0);"),
        "hover area two moves to column 1: {hovered_c}"
    );
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,50);"),
        "hover area four moves to row 2 column 1: {hovered_a}"
    );
    assert!(
        !hovered_a.contains("grid-template-areas") && !hovered_b.contains("grid-template-areas"),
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
