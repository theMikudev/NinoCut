//! M40 CSS `float` and `clear` v1 engine integration: default pixel
//! identity, appended and materialized float/clear geometry and float-avoiding
//! text line boxes, forced-state pixels, materialized layout-box positions,
//! semantic HTML frame export computed CSS and approximate parity features,
//! unsupported-context fallback warnings, and CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExport, HtmlFrameExportOptions,
    HtmlParity, HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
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

fn assert_no_float_diagnostics(rendered: &RenderedFrame) {
    for warning in &rendered.warnings {
        assert!(
            !matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_unsupported_property"
                    | "html_layout_fallback"
                    | "html_text_error"
            ),
            "supported float/clear must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_float_export_warnings(export: &HtmlFrameExport) {
    for warning in &export.report.warnings {
        assert!(
            !matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_unsupported_property"
                    | "html_layout_fallback"
                    | "html_text_error"
            ),
            "supported float/clear export must not diagnose: {:?}",
            export.report.warnings
        );
    }
}

fn assert_gpu_parity(scene: &Scene, cpu: &Frame, label: &str) {
    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let rendered = gpu
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("GPU render");
    assert_gpu_frame_parity(rendered, cpu, label);
}

fn assert_gpu_parity_with_states(
    scene: &Scene,
    state_map: &HtmlStates,
    cpu: &Frame,
    label: &str,
) {
    let Some(gpu) = gpu_renderer() else {
        return;
    };
    let rendered = gpu
        .render_with_states(
            scene,
            &AssetMap::new(),
            state_map,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("GPU render");
    assert_gpu_frame_parity(rendered, cpu, label);
}

fn assert_gpu_frame_parity(rendered: RenderedFrame, cpu: &Frame, label: &str) {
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

fn region_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = ((region.x + region.width).ceil().max(0.0) as u32).min(frame.width());
    let y1 = ((region.y + region.height).ceil().max(0.0) as u32).min(frame.height());
    assert!(x0 < x1 && y0 < y1, "empty region {region:?}");
    (x0, y0, x1, y1)
}

fn white_ink_count(frame: &Frame, region: Rect) -> u32 {
    let (x0, y0, x1, y1) = region_bounds(frame, region);
    let mut count = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 150 && pixel[1] > 150 && pixel[2] > 150 {
                count += 1;
            }
        }
    }
    count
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

fn assert_frames_identical(left: &Frame, right: &Frame, label: &str) {
    assert_eq!(left.width(), right.width(), "{label}: width");
    assert_eq!(left.height(), right.height(), "{label}: height");
    assert_eq!(left.pixels(), right.pixels(), "{label}: pixels");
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

fn node_position(scene: &Scene, node_id: &str) -> (f32, f32) {
    let node = scene
        .node(&id(node_id))
        .unwrap_or_else(|| panic!("missing scene node {node_id}"));
    (node.transform.position.x, node.transform.position.y)
}

fn node_rect_size(scene: &Scene, node_id: &str) -> (f32, f32) {
    let node = scene
        .node(&id(node_id))
        .unwrap_or_else(|| panic!("missing scene node {node_id}"));
    match &node.kind {
        NodeKind::Rect { size, .. } => (size.x, size.y),
        other => panic!("expected rect node {node_id}, got {other:?}"),
    }
}

#[test]
fn float_clear_render_defaults_and_layout_geometry_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #wrap { position: absolute; left: 20px; top: 20px; width: 220px; height: 120px; }
        #left { float: left; width: 70px; height: 60px; background: #ff0000; }
        #right { float: right; width: 50px; height: 40px; background: #00ff00; }
        #below { clear: both; height: 20px; background: #0000ff; }
        #flow {
            position: absolute; left: 20px; top: 150px; width: 220px; height: 110px;
            background: #000000; color: #ffffff; font-family: 'Noto Sans';
            font-size: 18px; line-height: 26px;
        }
        #flow-float { float: left; width: 60px; height: 52px; background: #ff0000; }
    </style><body>
        <div id="wrap"><div id="left"></div><div id="right"></div><div id="below"></div></div>
        <div id="flow"><div id="flow-float"></div><div id="flow-text">alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi alpha beta gamma delta epsilon zeta eta theta</div></div>
    </body>"#;
    let size = Vec2::new(260.0, 270.0);
    let (scene, _) = scene_with_html("float-render", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_float_diagnostics(&rendered);

    assert_pixel_near(&rendered.frame, 40, 40, [255, 0, 0, 255], 2, "left float");
    assert_pixel_near(&rendered.frame, 220, 40, [0, 255, 0, 255], 2, "right float");
    assert_pixel_near(&rendered.frame, 150, 40, [0, 0, 0, 255], 2, "gap between floats");
    assert_pixel_near(&rendered.frame, 40, 90, [0, 0, 255, 255], 2, "cleared block left");
    assert_pixel_near(&rendered.frame, 220, 90, [0, 0, 255, 255], 2, "cleared block right");
    assert_pixel_near(&rendered.frame, 220, 110, [0, 0, 0, 255], 2, "below cleared block");
    assert_pixel_near(&rendered.frame, 40, 170, [255, 0, 0, 255], 2, "text flow float");

    assert_eq!(
        white_ink_count(&rendered.frame, Rect::new(20.0, 150.0, 60.0, 52.0)),
        0,
        "text lines overlapping the left float must start after it"
    );
    assert!(
        white_ink_count(&rendered.frame, Rect::new(82.0, 152.0, 156.0, 48.0)) > 0,
        "narrowed text lines beside the left float must contain white ink"
    );
    assert!(
        white_ink_count(&rendered.frame, Rect::new(20.0, 204.0, 216.0, 50.0)) > 0,
        "text lines below the float must use the full width"
    );
    assert_gpu_parity(&scene, &rendered.frame, "float render");

    let baseline = r#"<style>
        html, body { margin: 0; }
        #a {
            position: absolute; left: 10px; top: 10px; width: 140px; padding: 6px;
            border: 2px solid #336699; background: #102030; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 16px; line-height: 22px;
        }
        #b { position: absolute; left: 10px; top: 90px; width: 80px; height: 30px; background: #00aa00; }
    </style><body><div id="a">aa bb cc dd</div><div id="b"></div></body>"#;
    let explicit = r#"<style>
        html, body { margin: 0; }
        #a {
            position: absolute; left: 10px; top: 10px; width: 140px; padding: 6px;
            border: 2px solid #336699; background: #102030; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 16px; line-height: 22px;
            float: none; clear: none;
        }
        #b {
            position: absolute; left: 10px; top: 90px; width: 80px; height: 30px;
            background: #00aa00; float: none; clear: none;
        }
    </style><body><div id="a">aa bb cc dd</div><div id="b"></div></body>"#;
    let default_size = Vec2::new(200.0, 140.0);
    let (default_scene, _) = scene_with_html("float-default", baseline, default_size);
    let (explicit_scene, _) = scene_with_html("float-explicit-none", explicit, default_size);
    let default_frame = render_cpu(&cpu, &default_scene);
    let explicit_frame = render_cpu(&cpu, &explicit_scene);
    assert_no_float_diagnostics(&default_frame);
    assert_no_float_diagnostics(&explicit_frame);
    assert_frames_identical(
        &default_frame.frame,
        &explicit_frame.frame,
        "float: none; clear: none must render pixel-identically to defaults",
    );
    assert_gpu_parity(&explicit_scene, &explicit_frame.frame, "float explicit none");
}

#[test]
fn forced_float_and_clear_states_change_rendered_geometry_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #state-wrap {
            position: absolute; left: 20px; top: 20px; width: 180px; height: 80px;
            background: #000000;
        }
        #pre { float: left; width: 60px; height: 30px; background: #ff0000; }
        #state { float: left; width: 60px; height: 30px; background: #ff00ff; }
        #state:hover { float: right; }
        #state:focus { clear: left; }
    </style><body><div id="state-wrap"><div id="pre"></div><div id="state"></div></div></body>"#;
    let size = Vec2::new(220.0, 120.0);
    let (scene, host) = scene_with_html("float-forced", markup, size);
    let cpu = renderer();

    let default_frame = render_cpu(&cpu, &scene);
    assert_no_float_diagnostics(&default_frame);
    assert_pixel_near(&default_frame.frame, 40, 35, [255, 0, 0, 255], 2, "default pre");
    assert_pixel_near(&default_frame.frame, 100, 35, [255, 0, 255, 255], 2, "default state");

    let mut hover = ForcedStates::new();
    hover.insert_state("state", InteractionState::Hover);
    let hover_frame = render_forced(&cpu, &scene, &host, hover.clone());
    assert_no_float_diagnostics(&hover_frame);
    assert_pixel_near(&hover_frame.frame, 100, 35, [0, 0, 0, 255], 2, "hover state moved away");
    assert_pixel_near(&hover_frame.frame, 170, 35, [255, 0, 255, 255], 2, "hover floated right");
    let mut hover_states = HtmlStates::new();
    hover_states.insert(host.clone(), hover);
    assert_gpu_parity_with_states(&scene, &hover_states, &hover_frame.frame, "hover float");

    let mut focus = ForcedStates::new();
    focus.insert_state("state", InteractionState::Focus);
    let focus_frame = render_forced(&cpu, &scene, &host, focus.clone());
    assert_no_float_diagnostics(&focus_frame);
    assert_pixel_near(&focus_frame.frame, 100, 35, [0, 0, 0, 255], 2, "focus state cleared down");
    assert_pixel_near(&focus_frame.frame, 40, 65, [255, 0, 255, 255], 2, "focus state below pre");
    let mut focus_states = HtmlStates::new();
    focus_states.insert(host, focus);
    assert_gpu_parity_with_states(&scene, &focus_states, &focus_frame.frame, "focus clear");
}

#[test]
fn materialized_float_clear_uses_layout_box_positions_and_matches_appended_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #wrap { position: absolute; left: 10px; top: 10px; width: 200px; }
        #f1 { float: left; width: 60px; height: 50px; background: #ff0000; }
        #f2 { float: left; width: 70px; height: 30px; background: #00ff00; }
        #f3 { float: left; width: 90px; height: 20px; background: #0000ff; }
        #clr { clear: left; height: 15px; background: #ffff00; }
        #after { height: 10px; background: #00ffff; }
    </style><body><div id="wrap"><div id="f1"></div><div id="f2"></div><div id="f3"></div><div id="clr"></div><div id="after"></div></div></body>"#;
    let size = Vec2::new(260.0, 130.0);
    let (mut scene, host) = scene_with_html("float-materialize", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "supported float/clear materialization must not warn: {warnings:?}"
    );
    for expected in [
        "html:wrap",
        "html:f1",
        "html:f2",
        "html:f3",
        "html:clr",
        "html:after",
        "html:f1:bg",
    ] {
        assert!(
            created.iter().any(|node_id| node_id.as_str() == expected),
            "missing materialized node {expected}: {created:?}"
        );
    }

    approx(node_position(&scene, "html:wrap").0, 10.0);
    approx(node_position(&scene, "html:wrap").1, 10.0);
    for (node_id, x, y) in [
        ("html:f1", 0.0, 0.0),
        ("html:f2", 60.0, 0.0),
        ("html:f3", 0.0, 50.0),
        ("html:clr", 0.0, 70.0),
        ("html:after", 0.0, 85.0),
    ] {
        let (actual_x, actual_y) = node_position(&scene, node_id);
        approx(actual_x, x);
        approx(actual_y, y);
    }
    for (node_id, width, height) in [
        ("html:f1:bg", 60.0, 50.0),
        ("html:f2:bg", 70.0, 30.0),
        ("html:f3:bg", 90.0, 20.0),
        ("html:clr:bg", 200.0, 15.0),
        ("html:after:bg", 200.0, 10.0),
    ] {
        let (actual_width, actual_height) = node_rect_size(&scene, node_id);
        approx(actual_width, width);
        approx(actual_height, height);
    }

    let (appended_scene, _) = scene_with_html("float-materialize-appended", markup, size);
    let cpu = renderer();
    let materialized = render_cpu(&cpu, &scene);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_float_diagnostics(&materialized);
    assert_no_float_diagnostics(&appended);
    for (label, frame) in [
        ("appended", &appended.frame),
        ("materialized", &materialized.frame),
    ] {
        assert_pixel_near(frame, 30, 30, [255, 0, 0, 255], 2, &format!("{label} f1"));
        assert_pixel_near(frame, 100, 25, [0, 255, 0, 255], 2, &format!("{label} f2"));
        assert_pixel_near(frame, 50, 70, [0, 0, 255, 255], 2, &format!("{label} f3"));
        assert_pixel_near(frame, 150, 70, [0, 0, 0, 255], 2, &format!("{label} beside f3"));
        assert_pixel_near(frame, 150, 88, [255, 255, 0, 255], 2, &format!("{label} clear"));
        assert_pixel_near(frame, 150, 100, [0, 255, 255, 255], 2, &format!("{label} after"));
    }
    assert_gpu_parity(&appended_scene, &appended.frame, "float materialize appended");
    assert_gpu_parity(&scene, &materialized.frame, "float materialize scene");
}

#[test]
fn html_frame_semantic_export_emits_float_clear_css_geometry_and_parity() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 200px; height: 120px;
            background: #000000;
        }
        #left { float: left; width: 60px; height: 40px; background: #ff0000; }
        #right { float: right; width: 50px; height: 30px; background: #00ff00; }
        #clear { clear: both; height: 15px; background: #0000ff; }
        #none { float: none; clear: none; height: 10px; background: #00ffff; }
        #hover { float: left; width: 30px; height: 20px; background: #ffff00; }
        #hover:hover { float: right; clear: left; }
    </style><body><div id="wrap">
        <div id="left"></div><div id="right"></div><div id="clear"></div>
        <div id="none"></div><div id="hover"></div>
    </div></body>"#;
    let size = Vec2::new(240.0, 150.0);
    let (scene, host) = scene_with_html("float-export", markup, size);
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
    assert_no_float_export_warnings(&default);

    let left_style = element_style(&default.html, "html:left");
    assert!(left_style.contains("float:left;"), "{left_style}");
    assert!(!left_style.contains("clear:"), "{left_style}");
    assert!(left_style.contains("width:60px;height:40px;"), "{left_style}");
    assert!(
        left_style.contains("transform:matrix(1,0,0,1,10,10)"),
        "{left_style}"
    );
    let right_style = element_style(&default.html, "html:right");
    assert!(right_style.contains("float:right;"), "{right_style}");
    assert!(
        right_style.contains("transform:matrix(1,0,0,1,160,10)"),
        "{right_style}"
    );
    let clear_style = element_style(&default.html, "html:clear");
    assert!(clear_style.contains("clear:both;"), "{clear_style}");
    assert!(!clear_style.contains("float:"), "{clear_style}");
    assert!(
        clear_style.contains("width:200px;height:15px;"),
        "{clear_style}"
    );
    assert!(
        clear_style.contains("transform:matrix(1,0,0,1,10,50)"),
        "{clear_style}"
    );
    let none_style = element_style(&default.html, "html:none");
    assert!(!none_style.contains("float:"), "{none_style}");
    assert!(!none_style.contains("clear:"), "{none_style}");
    assert!(
        none_style.contains("transform:matrix(1,0,0,1,10,65)"),
        "{none_style}"
    );
    let hover_style = element_style(&default.html, "html:hover");
    assert!(hover_style.contains("float:left;"), "{hover_style}");
    assert!(!hover_style.contains("clear:"), "{hover_style}");
    assert!(
        hover_style.contains("transform:matrix(1,0,0,1,10,75)"),
        "{hover_style}"
    );

    let order = [
        "data-ninocut-id=\"html:wrap\"",
        "data-ninocut-id=\"html:left\"",
        "data-ninocut-id=\"html:right\"",
        "data-ninocut-id=\"html:clear\"",
        "data-ninocut-id=\"html:none\"",
        "data-ninocut-id=\"html:hover\"",
    ];
    let mut last = 0usize;
    for marker in order {
        let position = default
            .html
            .find(marker)
            .unwrap_or_else(|| panic!("missing export marker {marker} in {}", default.html));
        assert!(
            position >= last,
            "export element order changed at {marker}: {}",
            default.html
        );
        last = position;
    }

    assert!(
        !default
            .report
            .node_parity
            .iter()
            .any(|entry| entry.node != "float-export"
                && entry
                    .features
                    .iter()
                    .any(|feature| feature.feature == "html.float" || feature.feature == "html.clear")),
        "parity features belong to the host node: {:?}",
        default.report.node_parity
    );
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "float-export")
        .expect("host parity");
    let float_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.float")
        .expect("html.float feature");
    assert_eq!(float_feature.parity, HtmlParity::Approximate);
    for needle in [
        "float is emitted from computed CSS on flattened elements",
        "shrink-to-fit auto width",
        "Display::Block normal block formatting contexts",
        "same-side stacking",
        "float-avoiding following inline line boxes",
        "browser float interactions",
    ] {
        assert!(
            float_feature.detail.contains(needle),
            "html.float parity detail missing {needle:?}: {}",
            float_feature.detail
        );
    }
    let clear_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.clear")
        .expect("html.clear feature");
    assert_eq!(clear_feature.parity, HtmlParity::Approximate);
    for needle in [
        "clear is emitted from computed CSS on flattened elements",
        "moves block-level boxes (and floats with clear)",
        "same supported normal block formatting context",
        "browser clearance",
    ] {
        assert!(
            clear_feature.detail.contains(needle),
            "html.clear parity detail missing {needle:?}: {}",
            clear_feature.detail
        );
    }

    let mut forced = ForcedStates::new();
    forced.insert_state("hover", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = cpu
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert_no_float_export_warnings(&hovered);
    let hovered_hover_style = element_style(&hovered.html, "html:hover");
    assert!(
        hovered_hover_style.contains("float:right;"),
        "{hovered_hover_style}"
    );
    assert!(
        hovered_hover_style.contains("clear:left;"),
        "{hovered_hover_style}"
    );
    assert!(
        hovered_hover_style.contains("transform:matrix(1,0,0,1,180,75)"),
        "{hovered_hover_style}"
    );
    assert_ne!(default.html, hovered.html);
}

#[test]
fn unsupported_float_in_flex_warns_with_layout_fallback_and_keeps_flex_flow() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #flex {
            display: flex; position: absolute; left: 10px; top: 10px;
            width: 180px; height: 40px; background: #000000;
        }
        #first { width: 30px; height: 30px; background: #00ff00; }
        #item {
            float: left; clear: both; width: 40px; height: 30px; background: #ff0000;
        }
    </style><body><div id="flex"><div id="first"></div><div id="item"></div></div></body>"#;
    let size = Vec2::new(220.0, 80.0);
    let (scene, _) = scene_with_html("float-flex-fallback", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    for expected in [
        "float: left inside a flex container is ignored",
        "clear: both inside a flex container is ignored",
    ] {
        assert!(
            rendered
                .warnings
                .iter()
                .any(|warning| warning.code == "html_layout_fallback"
                    && warning.message.contains(expected)),
            "missing layout fallback warning {expected:?}: {:?}",
            rendered.warnings
        );
    }
    assert_pixel_near(&rendered.frame, 20, 25, [0, 255, 0, 255], 2, "flex first item");
    assert_pixel_near(&rendered.frame, 55, 25, [255, 0, 0, 255], 2, "flex item normal flow");
}
