//! M40 CSS `inset` shorthand v1 engine integration: appended rendering
//! geometry from one-to-four-value expansion, forced hover/focus states,
//! materialization with baked layout positions and no warnings, semantic HTML
//! frame export across forced states, determinism, and CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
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

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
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

fn scene_with_html(name: &str, markup: &str, size: Vec2) -> (Scene, NodeId) {
    let mut scene = Scene::new(size.x, size.y, Color::BLACK).expect("scene");
    let host = id(name);
    scene
        .add_node(Node::new(host.clone(), NodeKind::html(markup, size)))
        .expect("html node");
    (scene, host)
}

fn renderer() -> SceneRenderer {
    SceneRenderer::with_font_book(Backend::Cpu, font_book()).expect("CPU renderer")
}

fn render_cpu(renderer: &SceneRenderer, scene: &Scene) -> RenderedFrame {
    renderer
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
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

fn assert_no_inset_shorthand_warnings(rendered: &RenderedFrame) {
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
            "supported inset shorthand must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_inset_warnings(export: &ninocut_engine::HtmlFrameExport) {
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
            "supported inset shorthand export must not diagnose: {:?}",
            export.report.warnings
        );
    }
}

fn ink_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = ((region.x + region.width).ceil().max(0.0) as u32).min(frame.width());
    let y1 = ((region.y + region.height).ceil().max(0.0) as u32).min(frame.height());
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 32 || pixel[1] > 32 || pixel[2] > 32 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(
        min_x != u32::MAX,
        "expected visible ink inside {region:?}"
    );
    (min_x, max_x, min_y, max_y)
}

fn assert_ink_bounds_close(
    actual: (u32, u32, u32, u32),
    expected: (u32, u32, u32, u32),
    tolerance: u32,
    label: &str,
) {
    assert!(
        actual.0.abs_diff(expected.0) <= tolerance
            && actual.1.abs_diff(expected.1) <= tolerance
            && actual.2.abs_diff(expected.2) <= tolerance
            && actual.3.abs_diff(expected.3) <= tolerance,
        "{label}: expected bounds {expected:?}, got {actual:?}"
    );
}

#[test]
fn inset_shorthand_renders_one_to_four_values_cpu_gpu_deterministically() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #frame-a { position: absolute; left: 10px; top: 10px; width: 100px; height: 60px; background: #000000; }
        #fill { position: absolute; inset: 6px 10px; background: #ff0000; }
        #frame-b { position: absolute; left: 130px; top: 10px; width: 100px; height: 60px; background: #000000; }
        #inset-four { position: absolute; inset: 10px 20px 5px 15px; background: #00ff00; }
        #frame-c { position: absolute; left: 10px; top: 90px; width: 100px; height: 40px; background: #000000; }
        #rel { position: relative; inset: 4px 8px; width: 16px; height: 12px; background: #ffff00; }
    </style><body>
        <div id="frame-a"><div id="fill"></div></div>
        <div id="frame-b"><div id="inset-four"></div></div>
        <div id="frame-c"><div id="rel"></div></div>
    </body>"#;
    let (scene, _) = scene_with_html("inset-render", markup, Vec2::new(240.0, 140.0));
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    let second = render_cpu(&cpu, &scene);
    assert_no_inset_shorthand_warnings(&rendered);
    assert_no_inset_shorthand_warnings(&second);
    assert_eq!(
        rendered.frame.pixels(),
        second.frame.pixels(),
        "inset shorthand rendering must be deterministic"
    );

    let frame = &rendered.frame;
    assert_pixel_near(frame, 60, 40, [255, 0, 0, 255], 2, "two-value fill center");
    assert_pixel_near(frame, 25, 20, [255, 0, 0, 255], 2, "two-value fill top-left interior");
    assert_pixel_near(frame, 98, 62, [255, 0, 0, 255], 2, "two-value fill bottom-right interior");
    assert_pixel_near(frame, 12, 12, [0, 0, 0, 255], 2, "two-value fill top-left inset gap");
    assert_pixel_near(frame, 108, 68, [0, 0, 0, 255], 2, "two-value fill bottom-right inset gap");

    assert_pixel_near(frame, 170, 40, [0, 255, 0, 255], 2, "four-value fill center");
    assert_pixel_near(frame, 150, 25, [0, 255, 0, 255], 2, "four-value fill top-left interior");
    assert_pixel_near(frame, 205, 60, [0, 255, 0, 255], 2, "four-value fill bottom-right interior");
    assert_pixel_near(frame, 135, 15, [0, 0, 0, 255], 2, "four-value fill left/top gap");
    assert_pixel_near(frame, 220, 40, [0, 0, 0, 255], 2, "four-value fill right gap");

    assert_pixel_near(frame, 25, 100, [255, 255, 0, 255], 2, "relative inset shift");
    assert_pixel_near(frame, 12, 92, [0, 0, 0, 255], 2, "relative inset leaves original flow area");
    assert_gpu_parity(&scene, frame, "inset shorthand geometry");
}

#[test]
fn inset_shorthand_forced_hover_and_focus_states_render_distinct_geometry() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #card { position: absolute; inset: 10px; width: 20px; height: 20px; background: #ffffff; }
        #card:hover { inset: 30px 40px; }
        #card:focus { inset: 5px 70px; }
    </style><body><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("inset-states", markup, Vec2::new(120.0, 80.0));
    let cpu = renderer();
    let default = render_cpu(&cpu, &scene);
    assert_no_inset_shorthand_warnings(&default);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host.clone(), hover);
    let hovered = cpu
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("hovered render");
    assert_no_inset_shorthand_warnings(&hovered);

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let mut states = HtmlStates::new();
    states.insert(host, focus);
    let focused = cpu
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("focused render");
    assert_no_inset_shorthand_warnings(&focused);

    assert_pixel_near(&default.frame, 15, 15, [255, 255, 255, 255], 2, "default inset position");
    assert_pixel_near(&default.frame, 45, 35, [0, 0, 0, 255], 2, "default hover position empty");
    assert_pixel_near(&default.frame, 75, 10, [0, 0, 0, 255], 2, "default focus position empty");

    assert_pixel_near(&hovered.frame, 45, 35, [255, 255, 255, 255], 2, "hover inset position");
    assert_pixel_near(&hovered.frame, 15, 15, [0, 0, 0, 255], 2, "hover default position empty");
    assert_pixel_near(&hovered.frame, 75, 10, [0, 0, 0, 255], 2, "hover focus position empty");

    assert_pixel_near(&focused.frame, 75, 10, [255, 255, 255, 255], 2, "focus inset position");
    assert_pixel_near(&focused.frame, 15, 15, [0, 0, 0, 255], 2, "focus default position empty");
    assert_pixel_near(&focused.frame, 45, 35, [0, 0, 0, 255], 2, "focus hover position empty");

    assert_ne!(default.frame.pixels(), hovered.frame.pixels());
    assert_ne!(default.frame.pixels(), focused.frame.pixels());
    assert_ne!(hovered.frame.pixels(), focused.frame.pixels());
    assert_gpu_parity(&scene, &default.frame, "inset shorthand default state");
}

#[test]
fn materialized_inset_shorthand_bakes_layout_position_without_warning() {
    let markup = r#"<style>
        html, body { margin: 0; }
        body { position: relative; width: 200px; height: 120px; }
        #box { position: absolute; inset: 12px 24px 6px 18px; background: #ff0000; }
    </style><body><div id="box"></div></body>"#;
    let size = Vec2::new(200.0, 120.0);
    let (mut scene, host) = scene_with_html("inset-materialize", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "inset shorthand materialization must not warn: {warnings:?}"
    );
    assert!(
        created.iter().any(|created_id| created_id.as_str() == "html:box"),
        "missing materialized box group: {created:?}"
    );
    assert!(
        created.iter().any(|created_id| created_id.as_str() == "html:box:bg"),
        "missing materialized box background: {created:?}"
    );

    let group = scene.node(&id("html:box")).expect("box group");
    approx(group.transform.position.x, 18.0);
    approx(group.transform.position.y, 12.0);
    let background = scene.node(&id("html:box:bg")).expect("box background");
    let NodeKind::Rect { size: rect_size, .. } = &background.kind else {
        panic!("expected materialized background rect");
    };
    approx(rect_size.x, 158.0);
    approx(rect_size.y, 102.0);

    let cpu = renderer();
    let materialized = render_cpu(&cpu, &scene);
    assert_no_inset_shorthand_warnings(&materialized);
    let frame = &materialized.frame;
    assert_pixel_near(frame, 25, 20, [255, 0, 0, 255], 2, "materialized inset interior");
    assert_pixel_near(frame, 160, 100, [255, 0, 0, 255], 2, "materialized inset bottom-right interior");
    assert_pixel_near(frame, 5, 5, [0, 0, 0, 255], 2, "materialized inset top-left gap");
    assert_pixel_near(frame, 190, 60, [0, 0, 0, 255], 2, "materialized inset right gap");
    assert_pixel_near(frame, 100, 5, [0, 0, 0, 255], 2, "materialized inset top gap");
    assert_pixel_near(frame, 100, 115, [0, 0, 0, 255], 2, "materialized inset bottom gap");

    let (appended_scene, _) = scene_with_html("inset-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_inset_shorthand_warnings(&appended);
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    assert_ink_bounds_close(
        ink_bounds(&materialized.frame, region),
        ink_bounds(&appended.frame, region),
        1,
        "materialized inset shorthand baked geometry",
    );
}

#[test]
fn html_frame_semantic_export_bakes_inset_shorthand_and_forced_states() {
    let size = Vec2::new(200.0, 120.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        body { position: relative; width: 200px; height: 120px; }
        #card { position: absolute; inset: 10px 20px; background: #ff0000; }
        #card:hover { inset: 30px 10px 5px 40px; }
        #card:focus { inset: 5px; }
    </style><body><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("inset-export", markup, size);
    let cpu = renderer();

    let default = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    assert_no_export_inset_warnings(&default);
    assert!(default.html.contains("data-ninocut-id=\"html:card\""));
    assert!(default.html.contains("matrix(1,0,0,1,20,10)"), "{}", default.html);
    assert!(default.html.contains("width:160px;"), "{}", default.html);
    assert!(default.html.contains("height:100px;"), "{}", default.html);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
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
        .expect("hovered export");
    assert_no_export_inset_warnings(&hovered);
    assert!(hovered.html.contains("matrix(1,0,0,1,40,30)"), "{}", hovered.html);
    assert!(hovered.html.contains("width:150px;"), "{}", hovered.html);
    assert!(hovered.html.contains("height:85px;"), "{}", hovered.html);
    assert!(!hovered.html.contains("matrix(1,0,0,1,20,10)"));

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let mut states = HtmlStates::new();
    states.insert(host, focus);
    let focused = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("focused export");
    assert_no_export_inset_warnings(&focused);
    assert!(focused.html.contains("matrix(1,0,0,1,5,5)"), "{}", focused.html);
    assert!(focused.html.contains("width:190px;"), "{}", focused.html);
    assert!(focused.html.contains("height:110px;"), "{}", focused.html);
    assert_ne!(default.html, hovered.html);
    assert_ne!(hovered.html, focused.html);
}
