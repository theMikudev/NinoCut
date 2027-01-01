//! M40 CSS grid `justify-content`/`align-content` v1 engine integration:
//! default pixel identity, keyword pixel positions, auto/fr/implicit tracks,
//! spans including alignment spacing in cell size hints, column flow, definite
//! height/min-height rows, stretching auto rows and columns, materialization,
//! forced states, semantic HTML frame export positions without a grid parity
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
            "supported grid content alignment must not diagnose: {:?}",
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
            "supported grid content alignment export must not diagnose: {:?}",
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
                    && !name.contains("auto-flow")
                    && !name.contains("auto_flow")
                    && !name.contains("auto-row")
                    && !name.contains("auto_rows")
                    && !name.contains("auto-col")
                    && !name.contains("auto_col")
                    && !name.contains("auto_track"),
                "grid content alignment must not report a parity feature: {feature:?}"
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
fn grid_content_align_default_output_and_auto_height_are_pixel_identical() {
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
    let (base_scene, _, base) = render_markup(&cpu, "grid-content-default-base", &markup(""), size);
    let (_, _, explicit) = render_markup(
        &cpu,
        "grid-content-default-explicit",
        &markup("justify-content: flex-start; align-content: flex-start;"),
        size,
    );
    let (_, _, normal) = render_markup(
        &cpu,
        "grid-content-default-normal",
        &markup("justify-content: normal; align-content: normal;"),
        size,
    );
    let (_, _, auto_center) = render_markup(
        &cpu,
        "grid-content-default-auto-center",
        &markup("align-content: center;"),
        size,
    );
    let (_, _, auto_end) = render_markup(
        &cpu,
        "grid-content-default-auto-end",
        &markup("align-content: flex-end;"),
        size,
    );
    assert_eq!(base.frame.width(), explicit.frame.width());
    assert_eq!(base.frame.height(), explicit.frame.height());
    for (label, frame) in [
        ("explicit flex-start", &explicit),
        ("normal", &normal),
        ("auto-height center", &auto_center),
        ("auto-height flex-end", &auto_end),
    ] {
        assert_eq!(
            base.frame.pixels(),
            frame.frame.pixels(),
            "default grid content alignment must be pixel-identical to {label}"
        );
    }
    assert_pixel_near(&base.frame, 30, 10, [255, 0, 0, 255], 2, "default a row0 col0");
    assert_pixel_near(&base.frame, 100, 10, [0, 255, 0, 255], 2, "default b row0 col1");
    assert_pixel_near(&base.frame, 30, 30, [0, 0, 255, 255], 2, "default c row1 col0");
    assert_pixel_near(&base.frame, 140, 10, [0, 0, 0, 255], 2, "default unused inline space");
    assert_pixel_near(&base.frame, 30, 50, [0, 0, 0, 255], 2, "default below auto height");
    assert_gpu_parity(&base_scene, &base.frame, "grid-content-default");
}

#[test]
fn grid_justify_content_keywords_pixel_positions_and_gpu_parity() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 60.0);
    let fixed_markup = |keyword: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 220px; grid-template-columns: 50px 70px; column-gap: 10px; grid-auto-rows: 20px; justify-content: {keyword}; }}
                .item {{ height: 20px; }}
                #a {{ background: #ff0000; }}
                #b {{ background: #00ff00; }}
            </style><body><div id="grid">
                <div id="a" class="item"></div>
                <div id="b" class="item"></div>
            </div></body>"#
        )
    };
    for (keyword, ax, bx) in [
        ("flex-start", 0.0, 60.0),
        ("start", 0.0, 60.0),
        ("left", 0.0, 60.0),
        ("normal", 0.0, 60.0),
        ("stretch", 0.0, 60.0),
        ("flex-end", 90.0, 150.0),
        ("end", 90.0, 150.0),
        ("right", 90.0, 150.0),
        ("center", 45.0, 105.0),
        ("space-between", 0.0, 150.0),
        ("space-around", 22.5, 127.5),
        ("space-evenly", 30.0, 120.0),
    ] {
        let name = format!("grid-justify-{keyword}");
        let (scene, _, frame) = render_markup(&cpu, &name, &fixed_markup(keyword), size);
        let red_x = (ax + 25.0_f32).round() as u32;
        let green_x = (bx + 35.0_f32).round() as u32;
        assert_pixel_near(&frame.frame, red_x, 10, [255, 0, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, green_x, 10, [0, 255, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 230, 10, [0, 0, 0, 255], 2, keyword);
        if keyword == "space-around" {
            assert_gpu_parity(&scene, &frame.frame, "grid-justify-space-around");
        }
    }

    let auto_size = Vec2::new(220.0, 30.0);
    let auto_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: auto auto; column-gap: 10px; justify-content: space-evenly; }
        .item { height: 10px; }
        #a { width: 30px; background: #ff0000; }
        #b { width: 40px; background: #00ff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
    </div></body>"#;
    let (auto_scene, _, auto_frame) =
        render_markup(&cpu, "grid-justify-auto-space-evenly", auto_markup, auto_size);
    assert_pixel_near(&auto_frame.frame, 55, 5, [255, 0, 0, 255], 2, "auto space-evenly a");
    assert_pixel_near(&auto_frame.frame, 140, 5, [0, 255, 0, 255], 2, "auto space-evenly b");
    assert_pixel_near(&auto_frame.frame, 10, 5, [0, 0, 0, 255], 2, "auto leading space");
    assert_pixel_near(&auto_frame.frame, 100, 5, [0, 0, 0, 255], 2, "auto between space");
    assert_gpu_parity(&auto_scene, &auto_frame.frame, "grid-justify-auto-space-evenly");

    let fr_size = Vec2::new(220.0, 30.0);
    let fr_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 1fr 30px; column-gap: 10px; justify-content: center; }
        .item { width: 10px; height: 10px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (_, _, fr_frame) = render_markup(&cpu, "grid-justify-fr-center", fr_markup, fr_size);
    assert_pixel_near(&fr_frame.frame, 5, 5, [255, 0, 0, 255], 2, "fr a");
    assert_pixel_near(&fr_frame.frame, 55, 5, [0, 255, 0, 255], 2, "fr b");
    assert_pixel_near(&fr_frame.frame, 175, 5, [0, 0, 255, 255], 2, "fr c");
    assert_pixel_near(&fr_frame.frame, 25, 5, [0, 0, 0, 255], 2, "fr gap 1");
}

#[test]
fn grid_stretch_shares_extra_width_between_explicit_and_implicit_auto_columns() {
    let cpu = renderer();
    let size = Vec2::new(200.0, 30.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 190px; grid-auto-flow: column;
                grid-template-rows: 20px; grid-template-columns: auto 30px;
                grid-auto-columns: auto; column-gap: 10px; justify-content: stretch; }
        #grid:hover { justify-content: normal; }
        #a { width: 20px; background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div>
    </div></body>"#;
    let (mut scene, host, rendered) = render_markup(&cpu, "grid-column-stretch", markup, size);
    // The 20px and 0px auto tracks each gain 60px after the fixed track and gaps.
    let frame = &rendered.frame;
    assert_pixel_near(frame, 10, 10, [255, 0, 0, 255], 2, "fixed-width item");
    assert_pixel_near(frame, 40, 10, [0, 0, 0, 255], 2, "space after fixed-width item");
    assert_pixel_near(frame, 85, 10, [0, 0, 0, 255], 2, "first gap");
    assert_pixel_near(frame, 95, 10, [0, 255, 0, 255], 2, "fixed track");
    assert_pixel_near(frame, 125, 10, [0, 0, 0, 255], 2, "second gap");
    assert_pixel_near(frame, 185, 10, [0, 0, 255, 255], 2, "implicit auto track");
    assert_pixel_near(frame, 195, 10, [0, 0, 0, 255], 2, "outside grid");
    assert_gpu_parity(&scene, frame, "grid-column-stretch");

    let shorthand = markup.replace("justify-content: stretch", "place-content: start stretch");
    let (_, _, placed) = render_markup(&cpu, "grid-column-place", &shorthand, size);
    assert_eq!(frame.pixels(), placed.frame.pixels());

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let normal = render_forced(&cpu, &scene, &host, hover);
    assert_no_grid_warnings(&normal);
    assert_pixel_near(&normal.frame, 40, 10, [0, 255, 0, 255], 2, "normal fixed track");
    assert_pixel_near(&normal.frame, 185, 10, [0, 0, 0, 255], 2, "unused inline space");

    let export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("stretch export");
    assert_no_export_grid_warnings(&export);
    let style = element_style(&export.html, "html:c");
    assert!(style.contains("transform:matrix(1,0,0,1,130,0);"), "{style}");
    assert!(style.contains("width:60px;"), "{style}");

    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, _) = materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(created.contains(&id("html:c")));
    let materialized = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&materialized);
    assert_eq!(frame.pixels(), materialized.frame.pixels());
}

#[test]
fn grid_justify_content_spans_implicit_tracks_and_column_flow_pixels() {
    let cpu = renderer();
    let span_size = Vec2::new(240.0, 70.0);
    let span_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 220px; grid-template-columns: 50px 50px; grid-auto-rows: 20px; column-gap: 10px; row-gap: 10px; justify-content: space-between; }
        #wide { grid-column: span 2; height: 20px; background: #ff0000; }
        #a { height: 20px; background: #00ff00; }
        #b { height: 20px; background: #0000ff; }
    </style><body><div id="grid">
        <div id="wide"></div>
        <div id="a"></div>
        <div id="b"></div>
    </div></body>"#;
    let (span_scene, _, span_frame) =
        render_markup(&cpu, "grid-justify-span", span_markup, span_size);
    assert_pixel_near(&span_frame.frame, 110, 10, [255, 0, 0, 255], 2, "span center");
    assert_pixel_near(&span_frame.frame, 210, 10, [255, 0, 0, 255], 2, "span cell width");
    assert_pixel_near(&span_frame.frame, 230, 10, [0, 0, 0, 255], 2, "span outside grid");
    assert_pixel_near(&span_frame.frame, 25, 40, [0, 255, 0, 255], 2, "span row1 a");
    assert_pixel_near(&span_frame.frame, 195, 40, [0, 0, 255, 255], 2, "span row1 b");
    assert_pixel_near(&span_frame.frame, 110, 40, [0, 0, 0, 255], 2, "span row1 between");
    assert_pixel_near(&span_frame.frame, 110, 25, [0, 0, 0, 255], 2, "span row gap");
    assert_pixel_near(&span_frame.frame, 110, 60, [0, 0, 0, 255], 2, "span below grid");
    assert_gpu_parity(&span_scene, &span_frame.frame, "grid-justify-span");

    let implicit_size = Vec2::new(220.0, 30.0);
    let implicit_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-template-columns: 40px; grid-auto-columns: 30px; column-gap: 10px; justify-content: center; }
        .item { height: 20px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
    </div></body>"#;
    let (_, _, implicit_frame) =
        render_markup(&cpu, "grid-justify-implicit", implicit_markup, implicit_size);
    // Used = 40 + 30 + 10 = 80; free = 120; center offset = 60.
    assert_pixel_near(&implicit_frame.frame, 80, 10, [255, 0, 0, 255], 2, "implicit a");
    assert_pixel_near(&implicit_frame.frame, 125, 10, [0, 255, 0, 255], 2, "implicit b");
    assert_pixel_near(&implicit_frame.frame, 40, 10, [0, 0, 0, 255], 2, "implicit leading space");
    assert_pixel_near(&implicit_frame.frame, 105, 10, [0, 0, 0, 255], 2, "implicit base gap");

    let column_size = Vec2::new(220.0, 30.0);
    let column_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-auto-columns: 30px 40px; column-gap: 10px; justify-content: space-evenly; }
        .item { height: 10px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
    </style><body><div id="grid">
        <div id="a" class="item"></div>
        <div id="b" class="item"></div>
        <div id="c" class="item"></div>
    </div></body>"#;
    let (column_scene, _, column_frame) =
        render_markup(&cpu, "grid-justify-column-flow", column_markup, column_size);
    assert_pixel_near(&column_frame.frame, 35, 5, [255, 0, 0, 255], 2, "column flow a");
    assert_pixel_near(&column_frame.frame, 100, 5, [0, 255, 0, 255], 2, "column flow b");
    assert_pixel_near(&column_frame.frame, 165, 5, [0, 0, 255, 255], 2, "column flow c");
    assert_pixel_near(&column_frame.frame, 65, 5, [0, 0, 0, 255], 2, "column flow between tracks");
    assert_pixel_near(&column_frame.frame, 190, 5, [0, 0, 0, 255], 2, "column flow trailing space");
    assert_gpu_parity(&column_scene, &column_frame.frame, "grid-justify-column-flow");
}

#[test]
fn grid_align_content_keywords_height_min_height_and_stretch_pixels() {
    let cpu = renderer();
    let fixed_size = Vec2::new(120.0, 180.0);
    let fixed_markup = |keyword: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 80px; height: 160px; grid-template-columns: 80px; grid-template-rows: 20px 30px; row-gap: 10px; align-content: {keyword}; }}
                #a {{ height: 20px; background: #ff0000; }}
                #b {{ height: 30px; background: #00ff00; }}
            </style><body><div id="grid">
                <div id="a"></div>
                <div id="b"></div>
            </div></body>"#
        )
    };
    for (keyword, ay, by) in [
        ("flex-start", 0.0, 30.0),
        ("start", 0.0, 30.0),
        ("normal", 0.0, 30.0),
        ("stretch", 0.0, 30.0),
        ("flex-end", 100.0, 130.0),
        ("end", 100.0, 130.0),
        ("center", 50.0, 80.0),
        ("space-between", 0.0, 130.0),
        ("space-around", 25.0, 105.0),
        ("space-evenly", 100.0 / 3.0, 20.0 + 10.0 + 2.0 * (100.0 / 3.0)),
    ] {
        let name = format!("grid-align-{keyword}");
        let (_, _, frame) = render_markup(&cpu, &name, &fixed_markup(keyword), fixed_size);
        let red_y = (ay + 10.0_f32).round() as u32;
        let green_y = (by + 15.0_f32).round() as u32;
        assert_pixel_near(&frame.frame, 40, red_y, [255, 0, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 40, green_y, [0, 255, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 40, 175, [0, 0, 0, 255], 2, keyword);
    }

    let min_size = Vec2::new(100.0, 140.0);
    let min_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 80px; min-height: 120px; grid-template-columns: 80px; grid-template-rows: 20px 30px; row-gap: 10px; align-content: center; }
        #a { height: 20px; background: #ff0000; }
        #b { height: 30px; background: #00ff00; }
    </style><body><div id="grid">
        <div id="a"></div>
        <div id="b"></div>
    </div></body>"#;
    let (_, _, min_frame) = render_markup(&cpu, "grid-align-min-height-center", min_markup, min_size);
    assert_pixel_near(&min_frame.frame, 40, 5, [0, 0, 0, 255], 2, "min-height leading space");
    assert_pixel_near(&min_frame.frame, 40, 40, [255, 0, 0, 255], 2, "min-height centered row0");
    assert_pixel_near(&min_frame.frame, 40, 55, [0, 0, 0, 255], 2, "min-height row gap");
    assert_pixel_near(&min_frame.frame, 40, 75, [0, 255, 0, 255], 2, "min-height centered row1");
    assert_pixel_near(&min_frame.frame, 40, 110, [0, 0, 0, 255], 2, "min-height trailing space");

    let stretch_size = Vec2::new(100.0, 160.0);
    let stretch_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 80px; min-height: 150px; grid-template-columns: 80px; grid-template-rows: auto auto; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; background: #ff0000; }
        #b { height: 30px; background: #00ff00; }
    </style><body><div id="grid">
        <div id="a"></div>
        <div id="b"></div>
    </div></body>"#;
    let (stretch_scene, _, stretch_frame) =
        render_markup(&cpu, "grid-align-stretch-min-height", stretch_markup, stretch_size);
    assert_pixel_near(&stretch_frame.frame, 40, 10, [255, 0, 0, 255], 2, "stretch a top");
    assert_pixel_near(&stretch_frame.frame, 40, 40, [0, 0, 0, 255], 2, "stretch auto row0 expanded");
    assert_pixel_near(&stretch_frame.frame, 40, 90, [0, 255, 0, 255], 2, "stretch b offset row1");
    assert_pixel_near(&stretch_frame.frame, 40, 130, [0, 0, 0, 255], 2, "stretch trailing space black");
    assert_gpu_parity(&stretch_scene, &stretch_frame.frame, "grid-align-stretch-min-height");

    let auto_stretch_size = Vec2::new(100.0, 80.0);
    let auto_stretch_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 80px; grid-template-columns: 80px; grid-template-rows: auto auto; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; background: #ff0000; }
        #b { height: 30px; background: #00ff00; }
    </style><body><div id="grid">
        <div id="a"></div>
        <div id="b"></div>
    </div></body>"#;
    let (_, _, auto_stretch) =
        render_markup(&cpu, "grid-align-stretch-auto-height", auto_stretch_markup, auto_stretch_size);
    assert_pixel_near(&auto_stretch.frame, 40, 10, [255, 0, 0, 255], 2, "auto stretch a");
    assert_pixel_near(&auto_stretch.frame, 40, 45, [0, 255, 0, 255], 2, "auto stretch b");
    assert_pixel_near(&auto_stretch.frame, 40, 70, [0, 0, 0, 255], 2, "auto stretch below grid");
}

#[test]
fn grid_align_content_row_span_cell_height_includes_alignment_spacing_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(140.0, 100.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; height: 80px; grid-template-columns: 80px 20px; grid-template-rows: 20px 20px; row-gap: 10px; align-content: space-between; }
        #span { grid-column: 1 / 2; grid-row: span 2; background: #ff0000; }
        #low { grid-column: 2 / 3; grid-row: 2 / 3; background: #00ff00; }
    </style><body><div id="grid">
        <div id="span"></div>
        <div id="low"></div>
    </div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "grid-align-row-span", markup, size);
    assert_pixel_near(&frame.frame, 40, 10, [255, 0, 0, 255], 2, "row span row0");
    assert_pixel_near(&frame.frame, 40, 40, [255, 0, 0, 255], 2, "row span covers alignment gap");
    assert_pixel_near(&frame.frame, 40, 70, [255, 0, 0, 255], 2, "row span row1");
    assert_pixel_near(&frame.frame, 90, 10, [0, 0, 0, 255], 2, "row1 col2 empty");
    assert_pixel_near(&frame.frame, 90, 40, [0, 0, 0, 255], 2, "alignment gap beside low item");
    assert_pixel_near(&frame.frame, 90, 70, [0, 255, 0, 255], 2, "low item at row1 offset");
    assert_pixel_near(&frame.frame, 40, 90, [0, 0, 0, 255], 2, "below grid height");
    assert_gpu_parity(&scene, &frame.frame, "grid-align-row-span");
}

#[test]
fn materialized_grid_content_align_preserves_positions_order_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 120.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row dense; width: 200px; height: 100px; grid-template-columns: 40px 40px 40px; column-gap: 10px; grid-auto-rows: 20px; row-gap: 10px; justify-content: center; align-content: flex-end; }
        #r { order: 2; background: #0000ff; }
        #q { order: 1; grid-column: span 2; background: #00ff00; }
        #p { order: 0; grid-column: span 2; background: #ff0000; }
    </style><body><div id="grid">
        <div id="r"></div>
        <div id="q"></div>
        <div id="p"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("grid-content-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_grid_warnings(&appended);
    assert_pixel_near(&appended.frame, 75, 60, [255, 0, 0, 255], 2, "appended p dense row0 span2");
    assert_pixel_near(&appended.frame, 75, 90, [0, 255, 0, 255], 2, "appended q row1 span2");
    assert_pixel_near(&appended.frame, 150, 60, [0, 0, 255, 255], 2, "appended r dense row0 col2");
    assert_pixel_near(&appended.frame, 10, 60, [0, 0, 0, 255], 2, "appended leading center offset");
    assert_pixel_near(&appended.frame, 150, 90, [0, 0, 0, 255], 2, "appended row1 col2 empty");

    let (mut scene, host) = scene_with_html("grid-content-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(created.iter().any(|node| node.as_str() == "html:p"));
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.code.contains("grid")
                || warning.code.contains("order")
                || warning.code.contains("align")),
        "{warnings:?}"
    );
    assert_eq!(
        child_ids(&scene, "html:grid"),
        vec![
            "html:p".to_string(),
            "html:q".to_string(),
            "html:r".to_string(),
        ],
        "materialized grid children follow order-modified sequence"
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 75, 60, [255, 0, 0, 255], 2, "materialized p");
    assert_pixel_near(&materialized.frame, 75, 90, [0, 255, 0, 255], 2, "materialized q");
    assert_pixel_near(&materialized.frame, 150, 60, [0, 0, 255, 255], 2, "materialized r");
    assert_pixel_near(&materialized.frame, 10, 60, [0, 0, 0, 255], 2, "materialized leading center offset");
    assert_gpu_parity(&appended_scene, &appended.frame, "grid-content-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "grid-content-materialize scene");
}

#[test]
fn html_frame_semantic_export_and_forced_states_reflect_grid_content_align() {
    let cpu = renderer();
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; justify-content: center; align-content: center; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
        #c { background: #0000ff; }
        #d { background: #ffff00; }
        #grid:hover { justify-content: space-between; align-content: flex-end; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div>
    </div></body>"#;
    let (scene, host) = scene_with_html("grid-content-export", markup, size);
    let normal = render_cpu(&cpu, &scene);
    assert_no_grid_warnings(&normal);
    assert_pixel_near(&normal.frame, 75, 35, [255, 0, 0, 255], 2, "normal a centered");
    assert_pixel_near(&normal.frame, 125, 35, [0, 255, 0, 255], 2, "normal b centered");
    assert_pixel_near(&normal.frame, 75, 65, [0, 0, 255, 255], 2, "normal c centered");
    assert_pixel_near(&normal.frame, 125, 65, [255, 255, 0, 255], 2, "normal d centered");
    assert_pixel_near(&normal.frame, 30, 35, [0, 0, 0, 255], 2, "normal leading inline space");
    assert_pixel_near(&normal.frame, 75, 10, [0, 0, 0, 255], 2, "normal leading block space");
    assert_gpu_parity(&scene, &normal.frame, "grid-content-export");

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
    for identifier in ["html:a", "html:b", "html:c", "html:d"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    assert!(
        !export.html.contains("justify-content") && !export.html.contains("align-content"),
        "semantic export must not emit grid content alignment CSS: {}",
        export.html
    );
    let a_style = element_style(&export.html, "html:a");
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    let d_style = element_style(&export.html, "html:d");
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,55,25);"),
        "a at centered cell origin: {a_style}"
    );
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,105,25);"),
        "b at centered cell origin: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,55,55);"),
        "c at centered cell origin: {c_style}"
    );
    assert!(
        d_style.contains("transform:matrix(1,0,0,1,105,55);"),
        "d at centered cell origin: {d_style}"
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, hover.clone());
    assert_no_grid_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 20, 60, [255, 0, 0, 255], 2, "hover a space-between start");
    assert_pixel_near(&hovered.frame, 180, 60, [0, 255, 0, 255], 2, "hover b space-between end");
    assert_pixel_near(&hovered.frame, 20, 90, [0, 0, 255, 255], 2, "hover c flex-end row1");
    assert_pixel_near(&hovered.frame, 180, 90, [255, 255, 0, 255], 2, "hover d flex-end row1");
    assert_pixel_near(&hovered.frame, 75, 35, [0, 0, 0, 255], 2, "hover old a position cleared");
    assert_pixel_near(&hovered.frame, 125, 35, [0, 0, 0, 255], 2, "hover old b position cleared");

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
        !hovered_export.html.contains("justify-content")
            && !hovered_export.html.contains("align-content"),
        "forced-state export must not emit grid content alignment CSS: {}",
        hovered_export.html
    );
    let hovered_a = element_style(&hovered_export.html, "html:a");
    let hovered_b = element_style(&hovered_export.html, "html:b");
    let hovered_c = element_style(&hovered_export.html, "html:c");
    let hovered_d = element_style(&hovered_export.html, "html:d");
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,50);"),
        "hover a at space-between/flex-end cell: {hovered_a}"
    );
    assert!(
        hovered_b.contains("transform:matrix(1,0,0,1,160,50);"),
        "hover b at space-between/flex-end cell: {hovered_b}"
    );
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,0,80);"),
        "hover c at space-between/flex-end cell: {hovered_c}"
    );
    assert!(
        hovered_d.contains("transform:matrix(1,0,0,1,160,80);"),
        "hover d at space-between/flex-end cell: {hovered_d}"
    );
}
