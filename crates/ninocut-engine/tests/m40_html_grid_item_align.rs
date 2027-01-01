//! M40 CSS grid item alignment v1 engine integration: default pixel identity,
//! inline/block keyword pixel positions with margin boxes, self overrides and
//! spans, fit-content auto widths and content-sized auto rows, explicit and
//! implicit tracks, column flow, materialization with order/dense, forced
//! states, semantic HTML frame export transforms without item alignment CSS or
//! parity features, and CPU/GPU parity.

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

fn assert_no_item_align_warnings(rendered: &RenderedFrame) {
    for warning in &rendered.warnings {
        assert!(
            !warning.code.contains("grid")
                && !warning.code.contains("align")
                && !matches!(
                    warning.code.as_str(),
                    "html_compile_error"
                        | "html_invalid_value"
                        | "html_unsupported_value"
                        | "html_unsupported_property"
                        | "html_layout_fallback"
                ),
            "supported grid item alignment must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_item_align_warnings(export: &HtmlFrameExport) {
    for warning in &export.report.warnings {
        assert!(
            !warning.code.contains("grid")
                && !warning.code.contains("align")
                && !matches!(
                    warning.code.as_str(),
                    "html_compile_error"
                        | "html_invalid_value"
                        | "html_unsupported_value"
                        | "html_unsupported_property"
                        | "html_layout_fallback"
                ),
            "supported grid item alignment export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            let name = feature.feature.as_str();
            assert!(
                !name.contains("grid")
                    && !name.contains("justify")
                    && !name.contains("align-items")
                    && !name.contains("align_items")
                    && !name.contains("align-self")
                    && !name.contains("align_self")
                    && !name.contains("item-align")
                    && !name.contains("item_align")
                    && !name.contains("place-items")
                    && !name.contains("place_items")
                    && !name.contains("place-self")
                    && !name.contains("place_self"),
                "grid item alignment must not report a parity feature: {feature:?}"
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
    assert_no_item_align_warnings(&frame);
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
fn grid_item_align_default_output_is_pixel_identical() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 60.0);
    let markup = |extra: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 200px; grid-template-columns: 60px 60px; column-gap: 10px; grid-auto-rows: 20px; {extra} }}
                #a {{ height: 20px; background: #ff0000; }}
                #b {{ width: 20px; height: 20px; margin: 0 10px; background: #00ff00; }}
                #c {{ width: 50%; height: 20px; background: #0000ff; }}
            </style><body><div id="grid">
                <div id="a"></div>
                <div id="b"></div>
                <div id="c"></div>
            </div></body>"#
        )
    };
    let (_base_scene, _, base) = render_markup(&cpu, "grid-item-default-base", &markup(""), size);
    assert_pixel_near(&base.frame, 30, 10, [255, 0, 0, 255], 2, "stretch auto width a");
    assert_pixel_near(&base.frame, 75, 10, [0, 0, 0, 255], 2, "fixed b leading margin");
    assert_pixel_near(&base.frame, 85, 10, [0, 255, 0, 255], 2, "fixed b border box");
    assert_pixel_near(&base.frame, 105, 10, [0, 0, 0, 255], 2, "fixed b trailing margin");
    assert_pixel_near(&base.frame, 15, 30, [0, 0, 255, 255], 2, "percent c at cell start");
    assert_pixel_near(&base.frame, 45, 30, [0, 0, 0, 255], 2, "percent c not stretched");

    let variants = [
        "justify-items: normal; align-items: normal;",
        "place-items: stretch;",
        "justify-items: stretch; align-items: stretch;",
    ];
    for extra in variants {
        let (scene, _, variant) =
            render_markup(&cpu, "grid-item-default-variant", &markup(extra), size);
        assert_eq!(
            base.frame.pixels(),
            variant.frame.pixels(),
            "variant {extra} must be pixel-identical to default stretch output"
        );
        assert_gpu_parity(&scene, &variant.frame, extra);
    }

    let self_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 60px; grid-template-columns: 60px; grid-auto-rows: 20px; }
        #a { height: 20px; background: #ff0000; justify-self: auto; align-self: auto; }
        #b { width: 20px; height: 20px; background: #00ff00; justify-self: normal; align-self: normal; margin: 0 10px; }
    </style><body><div id="grid"><div id="a"></div><div id="b"></div></div></body>"#;
    let (self_scene, _, self_frame) =
        render_markup(&cpu, "grid-item-default-self", self_markup, size);
    assert_pixel_near(&self_frame.frame, 30, 10, [255, 0, 0, 255], 2, "auto self stretch a");
    assert_pixel_near(&self_frame.frame, 5, 30, [0, 0, 0, 255], 2, "normal self b margin");
    assert_pixel_near(&self_frame.frame, 15, 30, [0, 255, 0, 255], 2, "normal self fixed b cell start");
    assert_gpu_parity(&self_scene, &self_frame.frame, "grid-item-default-self");
}

#[test]
fn grid_item_align_inline_keyword_pixels_and_margin_boxes_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(120.0, 60.0);
    let template = |keyword: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: {keyword}; }}
                #a {{ width: 20px; height: 10px; margin: 5px 10px; background: #ff0000; }}
            </style><body><div id="grid"><div id="a"></div></div></body>"#
        )
    };
    let cases = [
        ("stretch", 10u32, 30u32, 0u32, 10u32, "stretch fixed starts at cell start"),
        ("normal", 10, 30, 0, 10, "normal fixed starts at cell start"),
        ("flex-start", 10, 30, 0, 10, "flex-start"),
        ("start", 10, 30, 0, 10, "start"),
        ("left", 10, 30, 0, 10, "left"),
        ("flex-end", 70, 90, 60, 70, "flex-end"),
        ("end", 70, 90, 60, 70, "end"),
        ("right", 70, 90, 60, 70, "right"),
        ("center", 40, 60, 30, 40, "center"),
    ];
    for (keyword, red_start, red_end, black_start, black_end, label) in cases {
        let name = format!("grid-item-justify-{keyword}");
        let (scene, _, frame) = render_markup(&cpu, &name, &template(keyword), size);
        assert_pixel_near(&frame.frame, red_start + 5, 10, [255, 0, 0, 255], 2, label);
        assert_pixel_near(&frame.frame, red_end - 5, 10, [255, 0, 0, 255], 2, label);
        assert_pixel_near(&frame.frame, black_start + 5, 10, [0, 0, 0, 255], 2, label);
        assert_pixel_near(&frame.frame, black_end - 5, 10, [0, 0, 0, 255], 2, label);
        assert_gpu_parity(&scene, &frame.frame, &name);
    }

    let block_size = Vec2::new(120.0, 60.0);
    let block_template = |keyword: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; align-items: {keyword}; }}
                #a {{ width: 20px; height: 10px; margin: 5px 0; background: #ff0000; }}
            </style><body><div id="grid"><div id="a"></div></div></body>"#
        )
    };
    for (keyword, red_start, red_end, black_start, black_end) in [
        ("stretch", 5u32, 15u32, 0u32, 5u32),
        ("normal", 5, 15, 0, 5),
        ("flex-start", 5, 15, 0, 5),
        ("start", 5, 15, 0, 5),
        ("flex-end", 25, 35, 15, 25),
        ("end", 25, 35, 15, 25),
        ("center", 15, 25, 5, 15),
    ] {
        let name = format!("grid-item-align-{keyword}");
        let (scene, _, frame) = render_markup(&cpu, &name, &block_template(keyword), block_size);
        assert_pixel_near(&frame.frame, 15, red_start + 3, [255, 0, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 15, red_end - 3, [255, 0, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 15, black_start + 2, [0, 0, 0, 255], 2, keyword);
        assert_pixel_near(&frame.frame, 15, black_end - 2, [0, 0, 0, 255], 2, keyword);
        assert_gpu_parity(&scene, &frame.frame, &name);
    }
}

#[test]
fn grid_auto_margins_override_item_alignment_per_axis_and_follow_forced_states() {
    let cpu = renderer();
    let size = Vec2::new(190.0, 150.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 160px; grid-template-columns: 80px 80px;
                grid-template-rows: 60px 60px; }
        #fit { margin: auto; }
        #fit:hover { margin: 0 auto auto 0; }
        #inner { width: 20px; height: 10px; background: #ff0000; }
        #box { width: 20px; height: 10px; padding: 3px; border: 2px solid #00ff00;
               background: #00ff00; place-self: start; margin: auto 6px 8px auto; }
        #axis { width: 20px; height: 10px; background: #0000ff;
                margin-left: auto; place-self: center start; }
        #over { width: 100px; height: 80px; background: #ffff00; margin: auto; place-self: end; }
    </style><body><div id="grid">
        <div id="fit"><div id="inner"></div></div><div id="box"></div>
        <div id="axis"></div><div id="over"></div>
    </div></body>"#;
    let (scene, host, rendered) = render_markup(&cpu, "grid-item-auto-margins", markup, size);
    let frame = &rendered.frame;
    let black = [0, 0, 0, 255];
    assert_pixel_near(frame, 40, 30, [255, 0, 0, 255], 2, "centered child");
    assert_pixel_near(frame, 10, 5, black, 2, "auto margins disable stretch");
    // The 30 x 20 border box ends 6px and 8px before the cell's right and bottom edges.
    assert_pixel_near(frame, 125, 33, [0, 255, 0, 255], 2, "border box start");
    assert_pixel_near(frame, 156, 40, black, 2, "fixed right margin");
    assert_pixel_near(frame, 140, 55, black, 2, "fixed bottom margin");
    assert_pixel_near(frame, 70, 90, [0, 0, 255, 255], 2, "block alignment preserved");
    assert_pixel_near(frame, 70, 65, black, 2, "overflow starts at cell origin");
    assert_pixel_near(frame, 175, 135, [255, 255, 0, 255], 2, "overflow extends past cell");
    assert_gpu_parity(&scene, frame, "grid-item-auto-margins");

    let mut forced = ForcedStates::new();
    forced.insert_state("fit", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, forced);
    assert_no_item_align_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 10, 5, [255, 0, 0, 255], 2, "child at start");
    assert_pixel_near(&hovered.frame, 40, 30, black, 2, "old center cleared");
}

#[test]
fn grid_item_align_self_overrides_spans_and_column_flow_pixels_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(120.0, 100.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; height: 80px; grid-template-columns: 50px 50px; grid-template-rows: 40px 40px; justify-items: center; align-items: flex-end; }
        #a { justify-self: flex-start; align-self: flex-start; width: 20px; height: 10px; background: #ff0000; }
        #b { justify-self: flex-end; align-self: flex-end; width: 20px; height: 10px; background: #00ff00; }
        #c { grid-column: span 2; justify-self: center; align-self: center; width: 20px; height: 10px; background: #0000ff; }
    </style><body><div id="grid"><div id="a"></div><div id="b"></div><div id="c"></div></div></body>"#;
    let (scene, _, frame) = render_markup(&cpu, "grid-item-self-span", markup, size);
    assert_pixel_near(&frame.frame, 10, 5, [255, 0, 0, 255], 2, "a self flex-start flex-start");
    assert_pixel_near(&frame.frame, 30, 5, [0, 0, 0, 255], 2, "a not centered");
    assert_pixel_near(&frame.frame, 90, 35, [0, 255, 0, 255], 2, "b self flex-end flex-end");
    assert_pixel_near(&frame.frame, 60, 35, [0, 0, 0, 255], 2, "b not at cell start");
    assert_pixel_near(&frame.frame, 50, 60, [0, 0, 255, 255], 2, "c span2 center both axes");
    assert_pixel_near(&frame.frame, 10, 60, [0, 0, 0, 255], 2, "c not at span start");
    assert_pixel_near(&frame.frame, 19, 9, [255, 0, 0, 255], 2, "a cell only");
    assert_gpu_parity(&scene, &frame.frame, "grid-item-self-span");

    let column_size = Vec2::new(130.0, 50.0);
    let column_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 120px; height: 30px; grid-template-rows: 30px; grid-template-columns: 40px; grid-auto-flow: column; grid-auto-columns: 30px; justify-items: center; align-items: center; }
        .item { width: 10px; height: 10px; }
        #a { background: #ff0000; }
        #b { background: #00ff00; }
    </style><body><div id="grid"><div id="a" class="item"></div><div id="b" class="item"></div></div></body>"#;
    let (column_scene, _, column_frame) =
        render_markup(&cpu, "grid-item-column-flow", column_markup, column_size);
    // Explicit column 0..40 centers a at x=15..25; implicit column 40..70 centers b at x=50..60.
    assert_pixel_near(&column_frame.frame, 20, 15, [255, 0, 0, 255], 2, "explicit column a centered");
    assert_pixel_near(&column_frame.frame, 5, 15, [0, 0, 0, 255], 2, "explicit column a leading space");
    assert_pixel_near(&column_frame.frame, 55, 15, [0, 255, 0, 255], 2, "implicit column b centered");
    assert_pixel_near(&column_frame.frame, 42, 15, [0, 0, 0, 255], 2, "implicit column b leading space");
    assert_gpu_parity(&column_scene, &column_frame.frame, "grid-item-column-flow");
}

#[test]
fn grid_percentage_heights_use_the_span_including_distributed_row_spacing() {
    let cpu = renderer();
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 60px; height: 140px; grid-template-columns: 20px 20px 20px;
                grid-template-rows: 20px 20px 20px; row-gap: 10px; align-content: space-between; }
        .item { grid-row: 1 / 3; align-self: end; }
        #half { grid-column: 1; height: 50%; background: #ff0000; }
        #min { grid-column: 2; height: 5px; min-height: 25%; background: #00ff00; }
        #max { grid-column: 3; height: 100px; max-height: 75%; background: #0000ff; }
    </style><body><div id="grid">
        <div class="item" id="half"></div><div class="item" id="min"></div>
        <div class="item" id="max"></div>
    </div></body>"#;
    let (scene, _, rendered) =
        render_markup(&cpu, "grid-cell-percent", markup, Vec2::new(60.0, 140.0));
    let export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("percentage height export");
    assert_no_export_item_align_warnings(&export);
    // Two 20px tracks, a 10px gap and 30px of distributed space form an 80px cell.
    for (name, x, height, color) in [
        ("html:half", 0, 40, [255, 0, 0, 255]),
        ("html:min", 20, 20, [0, 255, 0, 255]),
        ("html:max", 40, 60, [0, 0, 255, 255]),
    ] {
        let top = 80 - height;
        assert_pixel_near(&rendered.frame, x + 10, top - 3, [0, 0, 0, 255], 2, name);
        assert_pixel_near(&rendered.frame, x + 10, top + 3, color, 2, name);
        let style = element_style(&export.html, name);
        assert!(style.contains(&format!("height:{height}px;")), "{style}");
        assert!(style.contains(&format!("transform:matrix(1,0,0,1,{x},{top});")), "{style}");
    }
    assert_gpu_parity(&scene, &rendered.frame, "grid-cell-percent");
}

#[test]
fn grid_item_align_fit_content_and_content_sized_rows_match_gpu() {
    let cpu = renderer();
    let size = Vec2::new(120.0, 60.0);
    let fit_markup = |keyword: &str| {
        format!(
            r#"<style>
                html, body {{ margin: 0; }}
                #grid {{ display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: {keyword}; align-items: flex-start; }}
                #inner {{ width: 20px; height: 10px; background: #ff0000; }}
            </style><body><div id="grid"><div id="a"><div id="inner"></div></div></div></body>"#
        )
    };
    let (fit_scene, _, fit_frame) =
        render_markup(&cpu, "grid-item-fit-end", &fit_markup("flex-end"), size);
    assert_pixel_near(&fit_frame.frame, 90, 5, [255, 0, 0, 255], 2, "fit-content flex-end child");
    assert_pixel_near(&fit_frame.frame, 10, 5, [0, 0, 0, 255], 2, "fit-content flex-end empty start");
    assert_gpu_parity(&fit_scene, &fit_frame.frame, "grid-item-fit-end");

    let (_, _, stretch_frame) =
        render_markup(&cpu, "grid-item-fit-stretch", &fit_markup("stretch"), size);
    assert_pixel_near(&stretch_frame.frame, 10, 5, [255, 0, 0, 255], 2, "stretch child start");
    assert_pixel_near(&stretch_frame.frame, 90, 5, [0, 0, 0, 255], 2, "stretch child width not stretched");

    let size_rows = Vec2::new(120.0, 50.0);
    let rows_markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 50px 50px; align-items: center; }
        #tall { width: 10px; height: 30px; background: #0000ff; }
        #short { width: 10px; height: 10px; background: #00ff00; }
    </style><body><div id="grid"><div id="tall"></div><div id="short"></div></div></body>"#;
    let (rows_scene, _, rows_frame) = render_markup(&cpu, "grid-item-auto-row", rows_markup, size_rows);
    assert_pixel_near(&rows_frame.frame, 5, 15, [0, 0, 255, 255], 2, "tall row content");
    assert_pixel_near(&rows_frame.frame, 55, 15, [0, 255, 0, 255], 2, "short centered in content row");
    assert_pixel_near(&rows_frame.frame, 55, 5, [0, 0, 0, 255], 2, "short leading space in content row");
    assert_pixel_near(&rows_frame.frame, 55, 25, [0, 0, 0, 255], 2, "short trailing space in content row");
    assert_gpu_parity(&rows_scene, &rows_frame.frame, "grid-item-auto-row");
}

#[test]
fn grid_auto_row_sizes_wrapped_text_at_the_padded_item_width() {
    let cpu = renderer();
    let size = Vec2::new(320.0, 100.0);
    let narrow = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 320px; grid-template-columns: 128px;
                grid-template-rows: auto 16px; row-gap: 4px; }
        #copy { padding: 0 44px; font-family: 'Noto Sans'; font-size: 16px;
                line-height: 24px; color: #ffffff; background: #0000ff; }
        #next { background: #00ff00; }
    </style><body><div id="grid">
        <div id="copy">grid grid grid</div><div id="next"></div>
    </div></body>"#;
    let wide = narrow.replace("grid-template-columns: 128px", "grid-template-columns: 320px");
    let (_, _, single) = render_markup(&cpu, "grid-text-wide", &wide, size);
    let (mut scene, host, wrapped) = render_markup(&cpu, "grid-text-narrow", narrow, size);

    // Sample in the padding, away from glyphs. The 4px row gap follows one or three lines.
    let green = [0, 255, 0, 255];
    assert_pixel_near(&single.frame, 10, 36, green, 2, "next row after one line");
    assert_pixel_near(&wrapped.frame, 10, 36, [0, 0, 255, 255], 2, "second line");
    assert_pixel_near(&wrapped.frame, 10, 74, [0, 0, 0, 255], 2, "gap after third line");
    assert_pixel_near(&wrapped.frame, 10, 84, green, 2, "next row after wrapping");
    assert_gpu_parity(&scene, &wrapped.frame, "grid-text-narrow");

    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, _) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize wrapped grid");
    assert!(created.contains(&id("html:copy:text-2")));
    assert!(!created.contains(&id("html:copy:text-3")));
    let materialized = render_cpu(&cpu, &scene);
    assert_no_item_align_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 10, 84, green, 2, "materialized next row");
}

#[test]
fn materialized_grid_item_align_preserves_positions_order_and_matches_gpu() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 120.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row dense; width: 200px; height: 100px; grid-template-columns: 40px 40px 40px; column-gap: 10px; grid-auto-rows: 20px; row-gap: 10px; justify-items: center; align-items: flex-end; }
        #r { order: 2; justify-self: flex-start; align-self: flex-start; width: 10px; height: 10px; background: #0000ff; }
        #q { order: 1; grid-column: span 2; width: 10px; height: 10px; background: #00ff00; }
        #p { order: 0; grid-column: span 2; width: 10px; height: 10px; background: #ff0000; }
    </style><body><div id="grid">
        <div id="r"></div><div id="q"></div><div id="p"></div>
    </div></body>"#;
    let (appended_scene, _) = scene_with_html("grid-item-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_item_align_warnings(&appended);
    // p spans 0..90 centered => x 40..50, row0 flex-end => y 10..20.
    assert_pixel_near(&appended.frame, 45, 15, [255, 0, 0, 255], 2, "appended p centered row0");
    assert_pixel_near(&appended.frame, 5, 15, [0, 0, 0, 255], 2, "appended p not at span start");
    // q spans 0..90 centered => x 40..50, row1 flex-end => y 40..50.
    assert_pixel_near(&appended.frame, 45, 45, [0, 255, 0, 255], 2, "appended q centered row1");
    // r dense row0 col2 cell 100..140, flex-start/flex-start => x 100..110, y 0..10.
    assert_pixel_near(&appended.frame, 105, 5, [0, 0, 255, 255], 2, "appended r dense flex-start");
    assert_pixel_near(&appended.frame, 115, 5, [0, 0, 0, 255], 2, "appended r start not centered");
    assert_pixel_near(&appended.frame, 105, 15, [0, 0, 0, 255], 2, "appended r not flex-end");

    let (mut scene, host) = scene_with_html("grid-item-materialize-scene", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(created.iter().any(|node| node.as_str() == "html:p"));
    assert!(
        !warnings.iter().any(|warning| warning.code.contains("grid")
            || warning.code.contains("order")
            || warning.code.contains("align")),
        "{warnings:?}"
    );
    assert_eq!(
        child_ids(&scene, "html:grid"),
        vec!["html:p".to_string(), "html:q".to_string(), "html:r".to_string()],
        "materialized grid children follow order-modified sequence"
    );
    let materialized = render_cpu(&cpu, &scene);
    assert_no_item_align_warnings(&materialized);
    assert_pixel_near(&materialized.frame, 45, 15, [255, 0, 0, 255], 2, "materialized p");
    assert_pixel_near(&materialized.frame, 45, 45, [0, 255, 0, 255], 2, "materialized q");
    assert_pixel_near(&materialized.frame, 105, 5, [0, 0, 255, 255], 2, "materialized r");
    assert_gpu_parity(&appended_scene, &appended.frame, "grid-item-materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "grid-item-materialize scene");
}

#[test]
fn html_frame_semantic_export_and_forced_states_reflect_grid_item_align() {
    let cpu = renderer();
    let size = Vec2::new(220.0, 120.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; justify-items: center; align-items: flex-end; }
        #a { justify-self: flex-start; align-self: flex-start; width: 10px; height: 10px; background: #ff0000; }
        #b { width: 10px; height: 10px; background: #00ff00; }
        #c { justify-self: flex-end; align-self: center; width: 10px; height: 10px; background: #0000ff; }
        #d { width: 10px; height: 10px; background: #ffff00; }
        #grid:hover { justify-items: flex-start; align-items: center; }
        #b:hover { justify-self: flex-end; align-self: flex-start; }
    </style><body><div id="grid">
        <div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div>
    </div></body>"#;
    let (scene, host) = scene_with_html("grid-item-export", markup, size);
    let normal = render_cpu(&cpu, &scene);
    assert_no_item_align_warnings(&normal);
    assert_pixel_near(&normal.frame, 5, 5, [255, 0, 0, 255], 2, "normal a flex-start both");
    assert_pixel_near(&normal.frame, 70, 15, [0, 255, 0, 255], 2, "normal b centered/flex-end");
    assert_pixel_near(&normal.frame, 35, 40, [0, 0, 255, 255], 2, "normal c flex-end/center");
    assert_pixel_near(&normal.frame, 70, 45, [255, 255, 0, 255], 2, "normal d default center/flex-end");
    assert_pixel_near(&normal.frame, 20, 5, [0, 0, 0, 255], 2, "normal a old center cleared");
    assert_pixel_near(&normal.frame, 5, 15, [0, 0, 0, 255], 2, "normal b old start cleared");
    assert_gpu_parity(&scene, &normal.frame, "grid-item-export");

    let export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert_no_export_item_align_warnings(&export);
    for identifier in ["html:a", "html:b", "html:c", "html:d"] {
        let marker = format!("data-ninocut-id=\"{identifier}\"");
        assert!(export.html.contains(marker.as_str()), "{}", export.html);
    }
    for property in [
        "justify-items",
        "justify-self",
        "align-items",
        "align-self",
        "place-items",
        "place-self",
    ] {
        assert!(
            !export.html.contains(property),
            "semantic export must not emit grid item alignment CSS ({property}): {}",
            export.html
        );
    }
    let a_style = element_style(&export.html, "html:a");
    let b_style = element_style(&export.html, "html:b");
    let c_style = element_style(&export.html, "html:c");
    let d_style = element_style(&export.html, "html:d");
    assert!(
        a_style.contains("transform:matrix(1,0,0,1,0,0);"),
        "a at flex-start cell origin: {a_style}"
    );
    assert!(
        b_style.contains("transform:matrix(1,0,0,1,65,10);"),
        "b at centered/flex-end cell origin: {b_style}"
    );
    assert!(
        c_style.contains("transform:matrix(1,0,0,1,30,35);"),
        "c at flex-end/center cell origin: {c_style}"
    );
    assert!(
        d_style.contains("transform:matrix(1,0,0,1,65,40);"),
        "d at default centered/flex-end cell origin: {d_style}"
    );

    let mut forced = ForcedStates::new();
    forced.insert_state("grid", InteractionState::Hover);
    forced.insert_state("b", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, forced.clone());
    assert_no_item_align_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 5, 5, [255, 0, 0, 255], 2, "hover a self flex-start");
    assert_pixel_near(&hovered.frame, 85, 5, [0, 255, 0, 255], 2, "hover b self flex-end");
    assert_pixel_near(&hovered.frame, 35, 40, [0, 0, 255, 255], 2, "hover c self flex-end/center");
    assert_pixel_near(&hovered.frame, 55, 40, [255, 255, 0, 255], 2, "hover d container flex-start/center");
    assert_pixel_near(&hovered.frame, 20, 15, [0, 0, 0, 255], 2, "hover old b position cleared");

    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered_export = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hover export");
    assert_no_export_item_align_warnings(&hovered_export);
    for property in [
        "justify-items",
        "justify-self",
        "align-items",
        "align-self",
        "place-items",
        "place-self",
    ] {
        assert!(
            !hovered_export.html.contains(property),
            "forced-state export must not emit grid item alignment CSS ({property}): {}",
            hovered_export.html
        );
    }
    let hovered_a = element_style(&hovered_export.html, "html:a");
    let hovered_b = element_style(&hovered_export.html, "html:b");
    let hovered_c = element_style(&hovered_export.html, "html:c");
    let hovered_d = element_style(&hovered_export.html, "html:d");
    assert!(
        hovered_a.contains("transform:matrix(1,0,0,1,0,0);"),
        "hover a at self flex-start: {hovered_a}"
    );
    assert!(
        hovered_b.contains("transform:matrix(1,0,0,1,80,0);"),
        "hover b at self flex-end/flex-start: {hovered_b}"
    );
    assert!(
        hovered_c.contains("transform:matrix(1,0,0,1,30,35);"),
        "hover c at self flex-end/center: {hovered_c}"
    );
    assert!(
        hovered_d.contains("transform:matrix(1,0,0,1,50,35);"),
        "hover d at container flex-start/center: {hovered_d}"
    );
}
