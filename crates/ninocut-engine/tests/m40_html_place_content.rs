//! M40 CSS `place-content` shorthand v1 engine integration: default pixel
//! identity, grid justify/align keyword pixel positions on both axes, definite
//! and auto height, stretch auto rows, column flow, flex multi-line behavior,
//! materialization with forced states, semantic HTML frame export transforms
//! without place-content/justify-content/align-content CSS or parity features,
//! and CPU/GPU parity.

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

fn assert_no_place_content_warnings(rendered: &RenderedFrame) {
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
            "supported place-content must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_place_content_warnings(export: &HtmlFrameExport) {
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
            "supported place-content export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                !name.contains("grid")
                    && !name.contains("justify")
                    && !name.contains("align-content")
                    && !name.contains("align_content")
                    && !name.contains("content_align")
                    && !name.contains("place-content")
                    && !name.contains("place_content"),
                "place-content must not report a parity feature: {feature:?}"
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

fn assert_pixel_near(
    frame: &Frame,
    x: u32,
    y: u32,
    expected: [u8; 4],
    tolerance: u8,
    label: &str,
) {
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
    assert_no_place_content_warnings(&frame);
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
fn place_content_default_output_is_pixel_identical() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 60.0);
    let markup = |extra: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 200px; grid-template-columns: 60px 60px; column-gap: 10px; {extra} }}
                .item {{ height: 20px; }}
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
    let (base_scene, _, base) = render_markup(&cpu, "place-content-default-base", &markup(""), size);
    let variants = [
        "place-content: normal;",
        "place-content: flex-start;",
        "place-content: flex-start flex-start;",
        "place-content: start left;",
        "align-content: flex-start; justify-content: flex-start;",
    ];
    for extra in variants {
        let (_, _, variant) = render_markup(
            &cpu,
            "place-content-default-variant",
            &markup(extra),
            size,
        );
        assert_eq!(
            base.frame.pixels(),
            variant.frame.pixels(),
            "place-content variant {extra} must be pixel-identical to default output"
        );
    }
    assert_pixel_near(&base.frame, 30, 10, [255, 0, 0, 255], 2, "default a row0 col0");
    assert_pixel_near(&base.frame, 100, 10, [0, 255, 0, 255], 2, "default b row0 col1");
    assert_pixel_near(&base.frame, 30, 30, [0, 0, 255, 255], 2, "default c row1 col0");
    assert_pixel_near(&base.frame, 140, 10, [0, 0, 0, 255], 2, "default unused inline space");
    assert_pixel_near(&base.frame, 30, 50, [0, 0, 0, 255], 2, "default below auto height");
    assert_gpu_parity(&base_scene, &base.frame, "place-content-default");
}

#[test]
fn place_content_grid_keyword_pixels_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 120.0);
    let markup = |value: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; place-content: {value}; }}
                .item {{ width: 10px; height: 10px; }}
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
    let cases = [
        (
            "center",
            (60, 30, [255, 0, 0, 255]),
            (110, 30, [0, 255, 0, 255]),
            (60, 60, [0, 0, 255, 255]),
            (10, 10),
        ),
        (
            "flex-end flex-start",
            (5, 55, [255, 0, 0, 255]),
            (55, 55, [0, 255, 0, 255]),
            (5, 85, [0, 0, 255, 255]),
            (5, 5),
        ),
        (
            "space-between",
            (5, 5, [255, 0, 0, 255]),
            (165, 5, [0, 255, 0, 255]),
            (5, 85, [0, 0, 255, 255]),
            (80, 5),
        ),
        (
            "space-around",
            (32, 17, [255, 0, 0, 255]),
            (137, 17, [0, 255, 0, 255]),
            (32, 72, [0, 0, 255, 255]),
            (10, 10),
        ),
        (
            "space-evenly",
            (41, 21, [255, 0, 0, 255]),
            (128, 21, [0, 255, 0, 255]),
            (41, 68, [0, 0, 255, 255]),
            (10, 21),
        ),
        (
            "center space-between",
            (5, 30, [255, 0, 0, 255]),
            (165, 30, [0, 255, 0, 255]),
            (5, 60, [0, 0, 255, 255]),
            (80, 30),
        ),
        (
            "center right",
            (115, 30, [255, 0, 0, 255]),
            (165, 30, [0, 255, 0, 255]),
            (115, 60, [0, 0, 255, 255]),
            (10, 30),
        ),
        (
            "stretch",
            (5, 5, [255, 0, 0, 255]),
            (55, 5, [0, 255, 0, 255]),
            (5, 35, [0, 0, 255, 255]),
            (5, 70),
        ),
    ];
    for (value, a, b, c, black) in cases {
        let name = format!("place-content-grid-{}", value.replace(' ', "-"));
        let (scene, _, frame) = render_markup(&cpu, &name, &markup(value), size);
        assert_pixel_near(&frame.frame, a.0, a.1, a.2, 2, &format!("{value} a"));
        assert_pixel_near(&frame.frame, b.0, b.1, b.2, 2, &format!("{value} b"));
        assert_pixel_near(&frame.frame, c.0, c.1, c.2, 2, &format!("{value} c"));
        assert_pixel_near(
            &frame.frame,
            black.0,
            black.1,
            [0, 0, 0, 255],
            2,
            &format!("{value} cleared"),
        );
        if matches!(value, "space-around" | "center space-between" | "stretch") {
            assert_gpu_parity(&scene, &frame.frame, &name);
        }
    }

    let stretch_size = Vec2::new(220.0, 170.0);
    let stretch_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 150px; grid-template-columns: 100px; grid-template-rows: auto auto; row-gap: 10px; place-content: stretch; }
        #a { height: 20px; background: #ff0000; }
        #b { height: 30px; background: #00ff00; }
    </style><body><div id="grid"><div id="a"></div><div id="b"></div></div></body>"#;
    let (stretch_scene, _, stretch_frame) =
        render_markup(&cpu, "place-content-grid-stretch-auto-rows", stretch_markup, stretch_size);
    // Auto rows 20 and 30 + gap 10 = 60 used; free 90 split equally (+45).
    assert_pixel_near(&stretch_frame.frame, 10, 10, [255, 0, 0, 255], 2, "stretch auto a");
    assert_pixel_near(&stretch_frame.frame, 10, 85, [0, 255, 0, 255], 2, "stretch auto b");
    assert_pixel_near(&stretch_frame.frame, 10, 35, [0, 0, 0, 255], 2, "stretch auto row0 tail");
    assert_gpu_parity(&stretch_scene, &stretch_frame.frame, "place-content-grid-stretch-auto-rows");

    let auto_size = Vec2::new(220.0, 40.0);
    let auto_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 40px; column-gap: 10px; place-content: center; }
        .item { width: 10px; height: 10px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
    </style><body><div id="grid">
        <div id="a" class="item"></div><div id="b" class="item"></div><div id="c" class="item"></div>
    </div></body>"#;
    let (auto_scene, _, auto_frame) =
        render_markup(&cpu, "place-content-grid-auto-height", auto_markup, auto_size);
    // Columns center by 55; auto height ignores align-content.
    assert_pixel_near(&auto_frame.frame, 60, 5, [255, 0, 0, 255], 2, "auto height a");
    assert_pixel_near(&auto_frame.frame, 110, 5, [0, 255, 0, 255], 2, "auto height b");
    assert_pixel_near(&auto_frame.frame, 60, 15, [0, 0, 255, 255], 2, "auto height c");
    assert_pixel_near(&auto_frame.frame, 10, 5, [0, 0, 0, 255], 2, "auto height leading space");
    assert_gpu_parity(&auto_scene, &auto_frame.frame, "place-content-grid-auto-height");

    let column_size = Vec2::new(220.0, 30.0);
    let column_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-template-columns: 40px; grid-auto-columns: 30px; column-gap: 10px; place-content: center; }
        .item { width: 10px; height: 10px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
    </style><body><div id="grid"><div id="a" class="item"></div><div id="b" class="item"></div></div></body>"#;
    let (column_scene, _, column_frame) =
        render_markup(&cpu, "place-content-grid-column-flow", column_markup, column_size);
    assert_pixel_near(&column_frame.frame, 65, 5, [255, 0, 0, 255], 2, "column flow a");
    assert_pixel_near(&column_frame.frame, 115, 5, [0, 255, 0, 255], 2, "column flow b");
    assert_pixel_near(&column_frame.frame, 10, 5, [0, 0, 0, 255], 2, "column flow leading space");
    assert_gpu_parity(&column_scene, &column_frame.frame, "place-content-grid-column-flow");
}

#[test]
fn place_content_flex_multi_line_pixels_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(130.0, 110.0);
    let markup = |value: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #flex {{ display: flex; flex-wrap: wrap; width: 120px; height: 100px; column-gap: 10px; row-gap: 5px; place-content: {value}; }}
                .item {{ width: 40px; height: 20px; }}
                #a {{ background: #ff0000; }}
                #b {{ background: #00ff00; }}
                #c {{ background: #0000ff; }}
            </style><body><div id="flex">
                <div id="a" class="item"></div>
                <div id="b" class="item"></div>
                <div id="c" class="item"></div>
            </div></body>"#
        )
    };
    let (center_scene, _, center) =
        render_markup(&cpu, "place-content-flex-center-between", &markup("center space-between"), size);
    assert_pixel_near(&center.frame, 20, 37, [255, 0, 0, 255], 2, "flex center a");
    assert_pixel_near(&center.frame, 100, 37, [0, 255, 0, 255], 2, "flex center b");
    assert_pixel_near(&center.frame, 20, 62, [0, 0, 255, 255], 2, "flex center c");
    assert_pixel_near(&center.frame, 60, 37, [0, 0, 0, 255], 2, "flex center between a/b");
    assert_pixel_near(&center.frame, 60, 62, [0, 0, 0, 255], 2, "flex center after c");
    assert_gpu_parity(&center_scene, &center.frame, "place-content-flex-center-between");

    let (around_scene, _, around) =
        render_markup(&cpu, "place-content-flex-end-around", &markup("flex-end space-around"), size);
    assert_pixel_near(&around.frame, 30, 65, [255, 0, 0, 255], 2, "flex around a");
    assert_pixel_near(&around.frame, 100, 65, [0, 255, 0, 255], 2, "flex around b");
    assert_pixel_near(&around.frame, 60, 90, [0, 0, 255, 255], 2, "flex around c");
    assert_pixel_near(&around.frame, 5, 65, [0, 0, 0, 255], 2, "flex around leading space");
    assert_gpu_parity(&around_scene, &around.frame, "place-content-flex-end-around");

    let single_size = Vec2::new(130.0, 110.0);
    let single_markup = r#"<style>
        html, body { margin: 0; }
        #single { display: flex; width: 120px; height: 100px; place-content: center; }
        .item { width: 40px; height: 20px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
    </style><body><div id="single"><div id="a" class="item"></div><div id="b" class="item"></div></div></body>"#;
    let (single_scene, _, single) =
        render_markup(&cpu, "place-content-flex-single-line", single_markup, single_size);
    // Single-line flex ignores align-content (items stay at y=0) and centers main axis.
    assert_pixel_near(&single.frame, 30, 10, [255, 0, 0, 255], 2, "single line a");
    assert_pixel_near(&single.frame, 70, 10, [0, 255, 0, 255], 2, "single line b");
    assert_pixel_near(&single.frame, 30, 60, [0, 0, 0, 255], 2, "single line ignores align-content");
    assert_gpu_parity(&single_scene, &single.frame, "place-content-flex-single-line");
}

#[test]
fn place_content_materialization_forced_states_and_semantic_export() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 120.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; place-content: center space-between; }
        #a { width: 10px; height: 10px; background: #ff0000; }
        #b { width: 10px; height: 10px; background: #00ff00; }
        #c { width: 10px; height: 10px; background: #0000ff; }
        #d { width: 10px; height: 10px; background: #ffff00; }
        #grid:hover { place-content: flex-end space-between; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("place-content-export-appended", markup, size);
    let normal = render_cpu(&cpu, &appended_scene);
    assert_no_place_content_warnings(&normal);
    // Columns space-between: x 0 and 160; rows center: y 25 and 55.
    assert_pixel_near(&normal.frame, 5, 30, [255, 0, 0, 255], 2, "normal a");
    assert_pixel_near(&normal.frame, 165, 30, [0, 255, 0, 255], 2, "normal b");
    assert_pixel_near(&normal.frame, 5, 60, [0, 0, 255, 255], 2, "normal c");
    assert_pixel_near(&normal.frame, 165, 60, [255, 255, 0, 255], 2, "normal d");
    assert_pixel_near(&normal.frame, 5, 5, [0, 0, 0, 255], 2, "normal old start cleared");
    assert_gpu_parity(&appended_scene, &normal.frame, "place-content-export-appended");

    let export = cpu
        .export_html_frame(
            &appended_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert_no_export_place_content_warnings(&export);
    for identifier in ["html:a", "html:b", "html:c", "html:d"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    for property in [
        "place-content",
        "place_content",
        "justify-content",
        "justify_content",
        "align-content",
        "align_content",
    ] {
        assert!(
            !export.html.contains(property),
            "semantic export must not emit place-content alignment CSS ({property}): {}",
            export.html
        );
    }
    let a_style = element_style(&export.html, "html:a");
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    let d_style = element_style(&export.html, "html:d");
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,0,25);"),
        "a transform: {a_style}"
    );
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,160,25);"),
        "b transform: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,0,55);"),
        "c transform: {c_style}"
    );
    assert!(
        d_style.contains("transform:matrix(1,0,0,1,160,55);"),
        "d transform: {d_style}"
    );

    let (mut materialized_scene, materialized_host) =
        scene_with_html("place-content-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut materialized_scene, &materialized_host, &text)
            .expect("materialize HTML");
    assert!(created.iter().any(|node| node.as_str() == "html:a"));
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("grid")
            || warning.code.contains("align")
            || warning.code.contains("place_content")
            || warning.code.contains("place-content")),
        "{warnings:?}"
    );
    assert_eq!(
        child_ids(&materialized_scene, "html:grid"),
        vec![
            "html:a".to_string(),
            "html:b".to_string(),
            "html:c".to_string(),
            "html:d".to_string(),
        ]
    );
    let materialized = render_cpu(&cpu, &materialized_scene);
    assert_no_place_content_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 5, 30, [255, 0, 0, 255], 2, "materialized a");
    assert_pixel_near(&materialized.frame, 165, 30, [0, 255, 0, 255], 2, "materialized b");
    assert_pixel_near(&materialized.frame, 5, 60, [0, 0, 255, 255], 2, "materialized c");
    assert_pixel_near(&materialized.frame, 165, 60, [255, 255, 0, 255], 2, "materialized d");
    assert_gpu_parity(
        &materialized_scene,
        &materialized.frame,
        "place-content-materialize-scene",
    );

    let (forced_scene, forced_host) = scene_with_html("place-content-forced-scene", markup, size);
    let mut forced = ForcedStates::new();
    forced.insert_state("grid", InteractionState::Hover);
    let hovered = render_forced(&cpu, &forced_scene, &forced_host, forced.clone());
    assert_no_place_content_warnings(&hovered);
    // Hover flex-end space-between: rows y 50 and 80; columns x 0 and 160.
    assert_pixel_near(&hovered.frame, 5, 55, [255, 0, 0, 255], 2, "hover a");
    assert_pixel_near(&hovered.frame, 165, 55, [0, 255, 0, 255], 2, "hover b");
    assert_pixel_near(&hovered.frame, 5, 85, [0, 0, 255, 255], 2, "hover c");
    assert_pixel_near(&hovered.frame, 165, 85, [255, 255, 0, 255], 2, "hover d");
    assert_pixel_near(&hovered.frame, 5, 30, [0, 0, 0, 255], 2, "hover old row cleared");
    assert_pixel_near(&hovered.frame, 5, 60, [0, 0, 0, 255], 2, "hover old row1 cleared");

    let mut states = HtmlStates::new();
    states.insert(forced_host, forced);
    let hovered_export = cpu
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hover export");
    assert_no_export_place_content_warnings(&hovered_export);
    for property in [
        "place-content",
        "place_content",
        "justify-content",
        "justify_content",
        "align-content",
        "align_content",
    ] {
        assert!(
            !hovered_export.html.contains(property),
            "forced-state semantic export must not emit place-content alignment CSS ({property}): {}",
            hovered_export.html
        );
    }
    let hovered_a = element_style(&hovered_export.html, "html:a");
    let hovered_b = element_style(&hovered_export.html, "html:b");
    let hovered_c = element_style(&hovered_export.html, "html:c");
    let hovered_d = element_style(&hovered_export.html, "html:d");
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,50);"),
        "hover a transform: {hovered_a}"
    );
    assert!(
        hovered_b.contains("transform:matrix(1,0,0,1,160,50);"),
        "hover b transform: {hovered_b}"
    );
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,0,80);"),
        "hover c transform: {hovered_c}"
    );
    assert!(
        hovered_d.contains("transform:matrix(1,0,0,1,160,80);"),
        "hover d transform: {hovered_d}"
    );
}
