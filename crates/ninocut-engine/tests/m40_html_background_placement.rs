//! M40 HTML gradient background-position / background-size /
//! background-repeat v1 rendering, forced states, materialization, and
//! HTML-frame semantic export.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::TextRenderer;

const HARD_GRADIENT: &str =
    "linear-gradient(90deg,#ff0000 0%,#ff0000 50%,#0000ff 50%,#0000ff 100%)";
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

fn id(value: &str) -> NodeId {
    NodeId::new(value).expect("node id")
}

fn rate() -> FrameRate {
    FrameRate::new(30, 1).expect("rate")
}

fn scene_with_html(name: &str, markup: &str, size: Vec2) -> (Scene, NodeId) {
    let mut scene = Scene::new(size.x, size.y, Color::BLACK).expect("scene");
    let host = id(name);
    scene
        .add_node(Node::new(host.clone(), NodeKind::html(markup, size)))
        .expect("html node");
    (scene, host)
}

fn render_cpu(scene: &Scene) -> RenderedFrame {
    SceneRenderer::new(Backend::Cpu)
        .expect("CPU renderer")
        .render(scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("CPU render")
}

fn render_markup(name: &str, markup: &str, size: Vec2) -> RenderedFrame {
    let (scene, _) = scene_with_html(name, markup, size);
    render_cpu(&scene)
}

fn gpu_renderer() -> Option<SceneRenderer> {
    match SceneRenderer::new(Backend::Gpu) {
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

fn assert_no_placement_diagnostics(rendered: &RenderedFrame) {
    for warning in &rendered.warnings {
        assert!(
            !matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_background_repeat_capped"
            ),
            "unexpected background placement warning: {warning:?}"
        );
    }
}

fn box_markup(width: u32, height: u32, style: &str) -> String {
    format!(
        r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:{width}px;height:{height}px;{style}"></div></body>"#
    )
}

#[test]
fn default_gradient_rendering_is_unchanged_and_warning_free() {
    let markup = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:120px;height:60px;background-image:linear-gradient(90deg,#ff0000 0%,#0000ff 100%)"></div></body>"#;
    let rendered = render_markup("bg-default-unchanged", markup, Vec2::new(120.0, 60.0));
    assert_no_placement_diagnostics(&rendered);
    let left = rendered.frame.pixel(4, 30).expect("pixel");
    assert!(left[0] > 200 && left[2] < 100, "left pixel was {left:?}");
    let right = rendered.frame.pixel(115, 30).expect("pixel");
    assert!(right[2] > 200 && right[0] < 100, "right pixel was {right:?}");

    let rounded = r#"<body style="margin:0"><div style="position:absolute;left:0;top:0;width:80px;height:80px;border-radius:40px;background-image:linear-gradient(90deg,#ff0000,#0000ff)"></div></body>"#;
    let (scene, _) = scene_with_html("bg-default-rounded", rounded, Vec2::new(80.0, 80.0));
    let rendered = render_cpu(&scene);
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 1, 1, BLACK, 2, "default rounded corner");
    let center = rendered.frame.pixel(40, 40).expect("pixel");
    assert!(
        center[0] > 20 || center[2] > 20,
        "default rounded center was {center:?}"
    );
    assert_gpu_parity(&scene, &rendered.frame, "default rounded gradient");
}

#[test]
fn no_repeat_gradient_positions_by_keywords_percentages_lengths_edges_and_calc() {
    let cases = [
        ("left top", "left top", 0u32, 0u32),
        ("center", "center", 30, 10),
        ("right bottom", "right bottom", 60, 20),
        ("percentages", "25% 50%", 15, 10),
        ("lengths", "7px 5px", 7, 5),
        ("calc", "calc(50% - 5px) calc(25% + 2px)", 25, 7),
        ("edges", "right 4px bottom 6px", 56, 14),
        ("top left order", "top left", 0, 0),
    ];
    for (label, position, tile_x, tile_y) in cases {
        let style = format!(
            "background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:{position}"
        );
        let markup = box_markup(80, 40, &style);
        let rendered = render_markup(
            &format!("bg-pos-{}", label.replace(' ', "-")),
            &markup,
            Vec2::new(80.0, 40.0),
        );
        assert_no_placement_diagnostics(&rendered);
        let left = rendered
            .frame
            .pixel(tile_x + 4, tile_y + 8)
            .expect("left pixel");
        let right = rendered
            .frame
            .pixel(tile_x + 16, tile_y + 8)
            .expect("right pixel");
        assert!(
            left[0] > 200 && left[2] < 100,
            "{label}: left half was {left:?}"
        );
        assert!(
            right[2] > 200 && right[0] < 100,
            "{label}: right half was {right:?}"
        );
        if tile_x > 2 {
            assert_pixel_near(
                &rendered.frame,
                tile_x - 2,
                tile_y + 8,
                BLACK,
                2,
                &format!("{label}: left outside"),
            );
        }
        if tile_x + 20 < 78 {
            assert_pixel_near(
                &rendered.frame,
                tile_x + 22,
                tile_y + 8,
                BLACK,
                2,
                &format!("{label}: right outside"),
            );
        }
        if tile_y > 2 {
            assert_pixel_near(
                &rendered.frame,
                tile_x + 4,
                tile_y - 2,
                BLACK,
                2,
                &format!("{label}: top outside"),
            );
        }
        if tile_y + 20 < 38 {
            assert_pixel_near(
                &rendered.frame,
                tile_x + 4,
                tile_y + 22,
                BLACK,
                2,
                &format!("{label}: bottom outside"),
            );
        }
    }

    // Ground-truth check for calc placement: in a 100x40 box,
    // size calc(50% + 10px) 20px resolves to 60x20 and
    // position calc(50% - 10px) 10px resolves to x=10, y=10.
    let markup = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:calc(50% + 10px) 20px;background-repeat:no-repeat;background-position:calc(50% - 10px) 10px"
        ),
    );
    let rendered = render_markup("bg-calc-placement", &markup, Vec2::new(100.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 14, 18, RED, 4, "calc tile red");
    assert_pixel_near(&rendered.frame, 66, 18, BLUE, 4, "calc tile blue");
    assert_pixel_near(&rendered.frame, 4, 18, BLACK, 2, "calc left outside");
    assert_pixel_near(&rendered.frame, 14, 32, BLACK, 2, "calc bottom outside");
}

#[test]
fn repeat_modes_tile_gradients_deterministically() {
    // repeat-x: x tiles restart, bottom row stays unpainted.
    let markup = box_markup(
        80,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat-x;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-repeat-x", &markup, Vec2::new(80.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "repeat-x tile 0 left");
    assert_pixel_near(&rendered.frame, 16, 8, BLUE, 4, "repeat-x tile 0 right");
    assert_pixel_near(&rendered.frame, 24, 8, RED, 4, "repeat-x tile 1 left");
    assert_pixel_near(&rendered.frame, 36, 8, BLUE, 4, "repeat-x tile 1 right");
    assert_pixel_near(&rendered.frame, 64, 8, RED, 4, "repeat-x tile 3 left");
    assert_pixel_near(&rendered.frame, 4, 28, BLACK, 2, "repeat-x bottom gap");

    // repeat-y: y tiles restart, right columns stay unpainted.
    let markup = box_markup(
        80,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat-y;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-repeat-y", &markup, Vec2::new(80.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "repeat-y row 0");
    assert_pixel_near(&rendered.frame, 4, 28, RED, 4, "repeat-y row 1");
    assert_pixel_near(&rendered.frame, 16, 28, BLUE, 4, "repeat-y row 1 right");
    assert_pixel_near(&rendered.frame, 28, 8, BLACK, 2, "repeat-y right gap");

    // repeat: both axes tile; tile grid restarts at each tile edge.
    let markup = box_markup(
        80,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top"
        ),
    );
    let (scene, _) = scene_with_html("bg-repeat-both", &markup, Vec2::new(80.0, 40.0));
    let rendered = render_cpu(&scene);
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "repeat 0,0 left");
    assert_pixel_near(&rendered.frame, 16, 8, BLUE, 4, "repeat 0,0 right");
    assert_pixel_near(&rendered.frame, 24, 28, RED, 4, "repeat 1,1 left");
    assert_pixel_near(&rendered.frame, 36, 28, BLUE, 4, "repeat 1,1 right");
    assert_gpu_parity(&scene, &rendered.frame, "repeated gradient tiles");
}

#[test]
fn background_size_cover_contain_explicit_and_auto_aspect_resolution() {
    for keyword in ["cover", "contain", "auto", "auto auto"] {
        let markup = box_markup(
            120,
            60,
            &format!(
                "background-image:{HARD_GRADIENT};background-repeat:no-repeat;background-size:{keyword};background-position:left top"
            ),
        );
        let rendered = render_markup(
            &format!("bg-size-{}", keyword.replace(' ', "-")),
            &markup,
            Vec2::new(120.0, 60.0),
        );
        assert_no_placement_diagnostics(&rendered);
        assert_pixel_near(&rendered.frame, 4, 30, RED, 6, &format!("{keyword} left"));
        assert_pixel_near(&rendered.frame, 110, 30, BLUE, 6, &format!("{keyword} right"));
        assert_pixel_near(&rendered.frame, 4, 4, RED, 6, &format!("{keyword} top-left"));
    }

    // One explicit dimension preserves the positioning-area aspect ratio (2:1).
    let markup = box_markup(
        120,
        60,
        &format!(
            "background-image:{HARD_GRADIENT};background-repeat:no-repeat;background-size:40px;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-size-width-auto", &markup, Vec2::new(120.0, 60.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "40px left");
    assert_pixel_near(&rendered.frame, 36, 8, BLUE, 4, "40px right");
    assert_pixel_near(&rendered.frame, 4, 28, BLACK, 2, "40px auto height gap");
    assert_pixel_near(&rendered.frame, 44, 8, BLACK, 2, "40px width gap");

    let markup = box_markup(
        120,
        60,
        &format!(
            "background-image:{HARD_GRADIENT};background-repeat:no-repeat;background-size:auto 20px;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-size-height-auto", &markup, Vec2::new(120.0, 60.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "auto 20px left");
    assert_pixel_near(&rendered.frame, 36, 8, BLUE, 4, "auto 20px right");
    assert_pixel_near(&rendered.frame, 44, 8, BLACK, 2, "auto 20px width gap");

    let markup = box_markup(
        120,
        60,
        &format!(
            "background-image:{HARD_GRADIENT};background-repeat:no-repeat;background-size:50% 50%;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-size-percent", &markup, Vec2::new(120.0, 60.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 8, RED, 4, "50% left");
    assert_pixel_near(&rendered.frame, 56, 8, BLUE, 4, "50% right");
    assert_pixel_near(&rendered.frame, 4, 40, BLACK, 2, "50% height gap");
    assert_pixel_near(&rendered.frame, 70, 8, BLACK, 2, "50% width gap");

    let markup = box_markup(
        120,
        60,
        &format!(
            "background-image:{HARD_GRADIENT};background-repeat:no-repeat;background-size:120px 20px;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-size-explicit-both", &markup, Vec2::new(120.0, 60.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 110, 8, BLUE, 4, "explicit full-width blue");
    assert_pixel_near(&rendered.frame, 4, 28, BLACK, 2, "explicit height gap");
}

#[test]
fn padding_box_is_background_origin_and_border_box_is_paint_area() {
    // Border box 80x60, 5px transparent border, 10px padding -> padding box
    // (background positioning area) is 70x50 at (5,5). No-repeat keeps the
    // gradient inside the padding box; background color still fills the
    // border box (background-clip: border-box).
    let markup = box_markup(
        80,
        60,
        &format!(
            "box-sizing:border-box;padding:10px;border:5px solid transparent;background-color:#000000;background-image:{HARD_GRADIENT};background-size:auto;background-repeat:no-repeat;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-padding-origin-no-repeat", &markup, Vec2::new(100.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 2, 30, BLACK, 2, "border area outside padding box");
    assert_pixel_near(&rendered.frame, 38, 30, RED, 4, "padding box left half");
    assert_pixel_near(&rendered.frame, 42, 30, BLUE, 4, "padding box right half");
    assert_pixel_near(&rendered.frame, 72, 30, BLUE, 4, "padding box right edge");
    assert_pixel_near(&rendered.frame, 78, 30, BLACK, 2, "right border area outside padding box");

    // With repeat (the CSS default), tiles are anchored at the padding-box
    // origin and may paint into the border-box clipping area.
    let markup = box_markup(
        80,
        60,
        &format!(
            "box-sizing:border-box;padding:10px;border:5px solid transparent;background-color:#000000;background-image:{HARD_GRADIENT};background-size:auto;background-repeat:repeat;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-padding-origin-repeat", &markup, Vec2::new(120.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 2, 30, BLUE, 6, "repeat paints into left border area");
    assert_pixel_near(&rendered.frame, 82, 30, BLACK, 2, "repeat clipped to border box");
    assert_pixel_near(&rendered.frame, 38, 30, RED, 4, "padding box tile left");
    assert_pixel_near(&rendered.frame, 42, 30, BLUE, 4, "padding box tile right");
}

#[test]
fn rounded_corners_clip_positioned_and_repeated_gradient_tiles() {
    let markup = box_markup(
        80,
        80,
        &format!(
            "border-radius:40px;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:60px 60px"
        ),
    );
    let rendered = render_markup("bg-rounded-positioned", &markup, Vec2::new(80.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 62, 68, RED, 6, "rounded tile inside circle");
    assert_pixel_near(&rendered.frame, 76, 76, BLACK, 2, "rounded tile clipped outside circle");
    assert_pixel_near(&rendered.frame, 78, 62, BLACK, 2, "rounded tile right corner clipped");

    let markup = box_markup(
        80,
        80,
        &format!(
            "border-radius:40px;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top"
        ),
    );
    let (scene, _) = scene_with_html("bg-rounded-repeat", &markup, Vec2::new(80.0, 80.0));
    let rendered = render_cpu(&scene);
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 1, 1, BLACK, 2, "rounded repeated corner");
    assert_pixel_near(&rendered.frame, 4, 4, BLACK, 2, "rounded repeated outside circle");
    assert_pixel_near(&rendered.frame, 16, 10, BLUE, 6, "rounded repeated interior blue");
    assert_gpu_parity(&scene, &rendered.frame, "rounded repeated gradient tiles");
}

#[test]
fn background_tiles_compose_below_inset_shadow_and_border() {
    let markup = box_markup(
        80,
        80,
        &format!(
            "border-radius:20px;border:4px solid #00ff00;box-shadow:inset 0 0 0 6px #ffff00;background-color:#000000;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top"
        ),
    );
    let (scene, _) = scene_with_html("bg-compose", &markup, Vec2::new(80.0, 80.0));
    let rendered = render_cpu(&scene);
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 1, 1, BLACK, 2, "rounded outer corner");
    assert_pixel_near(&rendered.frame, 2, 40, [0, 255, 0, 255], 6, "border above tiles");
    assert_pixel_near(&rendered.frame, 5, 40, [255, 255, 0, 255], 10, "inset shadow above tiles");
    assert_pixel_near(&rendered.frame, 45, 40, RED, 6, "tile red under decorations center");
    assert_pixel_near(&rendered.frame, 55, 40, BLUE, 6, "tile blue under decorations center");
    assert_gpu_parity(&scene, &rendered.frame, "composed background tiles");
}

#[test]
fn forced_hover_state_changes_background_placement() {
    let markup = format!(
        r#"<style>#card{{position:absolute;left:0;top:0;width:80px;height:40px;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:left top}}#card:hover{{background-position:right bottom;background-repeat:repeat-x;background-size:20px 20px}}</style><body style="margin:0"><div id="card"></div></body>"#
    );
    let (scene, host) = scene_with_html("bg-hover", &markup, Vec2::new(80.0, 40.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("default render");
    assert_no_placement_diagnostics(&default);
    assert_pixel_near(&default.frame, 4, 8, RED, 4, "default top-left red");
    assert_pixel_near(&default.frame, 16, 8, BLUE, 4, "default top-left blue");
    assert_pixel_near(&default.frame, 64, 30, BLACK, 2, "default bottom-right unpainted");

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("hovered render");
    assert_no_placement_diagnostics(&hovered);
    assert_pixel_near(&hovered.frame, 4, 8, BLACK, 2, "hover top row unpainted");
    assert_pixel_near(&hovered.frame, 4, 30, RED, 4, "hover repeated tile red");
    assert_pixel_near(&hovered.frame, 16, 30, BLUE, 4, "hover repeated tile blue");
    assert_pixel_near(&hovered.frame, 64, 30, RED, 4, "hover right-bottom tile red");
    assert_pixel_near(&hovered.frame, 76, 30, BLUE, 4, "hover right-bottom tile blue");
}

#[test]
fn materialized_gradient_with_placement_warns_unsupported() {
    let markup = box_markup(
        60,
        40,
        &format!(
            "background-color:#112233;background-image:{HARD_GRADIENT};background-position:right 4px bottom 6px;background-size:20px 20px;background-repeat:repeat-x"
        ),
    );
    let (mut scene, host) = scene_with_html("bg-materialize", &markup, Vec2::new(80.0, 60.0));
    let text = Mutex::new(TextRenderer::with_system_fonts());
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(!created.is_empty());
    let warning = warnings
        .iter()
        .find(|warning| warning.code == "html_materialized_background_image_unsupported")
        .expect("materialized gradient warning");
    assert!(warning.message.contains("background-image"), "{warning:?}");
    assert!(!warnings
        .iter()
        .any(|warning| warning.code == "html_compile_error"));
}

#[test]
fn html_frame_semantic_export_emits_background_placement_css_and_parity() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:120px;height:80px;padding:10px;border:5px solid transparent;background-color:#000000;background-image:linear-gradient(90deg,#ff0000,#0000ff);background-position:right 10px bottom 20px;background-size:40px 20px;background-repeat:repeat-x}#card:hover{background-position:center;background-size:cover;background-repeat:no-repeat}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("bg-export", markup, Vec2::new(140.0, 100.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    let html = &default.html;
    assert!(html.contains("background-image:linear-gradient(90deg,"), "{html}");
    assert!(html.contains("background-origin:padding-box;"), "{html}");
    assert!(html.contains("background-clip:border-box;"), "{html}");
    assert!(html.contains("background-position:right 10px bottom 20px;"), "{html}");
    assert!(html.contains("background-size:40px 20px;"), "{html}");
    assert!(html.contains("background-repeat:repeat-x;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "bg-export")
        .expect("host parity");
    let gradient_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.gradient")
        .expect("html.gradient feature");
    assert_eq!(gradient_feature.parity, HtmlParity::Approximate);
    let placement_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.background_placement")
        .expect("html.background_placement feature");
    assert_eq!(placement_feature.parity, HtmlParity::Approximate);
    assert!(placement_feature.detail.contains("background-origin"), "{}", placement_feature.detail);
    assert!(placement_feature.detail.contains("background-position"), "{}", placement_feature.detail);
    assert!(placement_feature.detail.contains("256"), "{}", placement_feature.detail);

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(hovered.html.contains("background-position:50% 50%;"), "{}", hovered.html);
    assert!(hovered.html.contains("background-size:cover;"), "{}", hovered.html);
    assert!(hovered.html.contains("background-repeat:no-repeat;"), "{}", hovered.html);
    assert!(!hovered.html.contains("background-repeat:repeat-x;"), "{}", hovered.html);
}



#[test]
fn background_origin_boxes_move_the_positioning_area() {
    // Border box 80x60 with a 5px border and 10px padding:
    // border box 0,0 80x60, padding box 5,5 70x50, content box 15,15 50x30.
    // A 20x20 no-repeat tile at left top lands on each origin box start.
    for (origin, start) in [
        ("padding-box", (5u32, 5u32)),
        ("border-box", (0, 0)),
        ("content-box", (15, 15)),
    ] {
        let markup = box_markup(
            80,
            60,
            &format!(
                "box-sizing:border-box;padding:10px;border:5px solid transparent;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:left top;background-origin:{origin}"
            ),
        );
        let rendered = render_markup(
            &format!("bg-origin-{}", origin),
            &markup,
            Vec2::new(100.0, 80.0),
        );
        assert_no_placement_diagnostics(&rendered);
        let (x, y) = start;
        if x > 0 {
            assert_pixel_near(
                &rendered.frame,
                x - 2,
                y + 8,
                BLACK,
                2,
                &format!("{origin}: left of tile"),
            );
        }
        assert_pixel_near(
            &rendered.frame,
            x + 4,
            y + 8,
            RED,
            4,
            &format!("{origin}: tile left half"),
        );
        assert_pixel_near(
            &rendered.frame,
            x + 16,
            y + 8,
            BLUE,
            4,
            &format!("{origin}: tile right half"),
        );
        if y > 0 {
            assert_pixel_near(
                &rendered.frame,
                x + 4,
                y - 2,
                BLACK,
                2,
                &format!("{origin}: above tile"),
            );
        }
        if y + 22 < 78 {
            assert_pixel_near(
                &rendered.frame,
                x + 4,
                y + 22,
                BLACK,
                2,
                &format!("{origin}: below tile"),
            );
        }
    }

    // Percentages resolve against the selected origin box: 50% of the 50x30
    // content box for a 20x20 tile is (15, 5) inside it, i.e. (30, 20) local.
    let markup = box_markup(
        80,
        60,
        &format!(
            "box-sizing:border-box;padding:10px;border:5px solid transparent;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:center;background-origin:content-box"
        ),
    );
    let rendered = render_markup("bg-origin-content-center", &markup, Vec2::new(100.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 34, 24, RED, 4, "content-box centered red");
    assert_pixel_near(&rendered.frame, 46, 24, BLUE, 4, "content-box centered blue");
}

#[test]
fn background_clip_boxes_limit_painted_tiles() {
    // Full-area repeat paints every clip box; padding/content clips stop at
    // their edges while the border-box clip paints under the border.
    let cases = [
        // (clip box, probe x, expects a painted tile there)
        // Border box starts at 0, padding box at 5, content box at 15.
        ("border-box", 2u32, true),
        ("padding-box", 2, false),
        ("content-box", 12, false),
    ];
    for (clip, edge_x, paints_border) in cases {
        let markup = box_markup(
            80,
            60,
            &format!(
                "box-sizing:border-box;padding:10px;border:5px solid transparent;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top;background-origin:padding-box;background-clip:{clip}"
            ),
        );
        let rendered = render_markup(
            &format!("bg-clip-{}", clip),
            &markup,
            Vec2::new(100.0, 80.0),
        );
        assert_no_placement_diagnostics(&rendered);
        if paints_border {
            let pixel = rendered.frame.pixel(edge_x, 30).expect("pixel");
            assert!(
                pixel[0] > 150 || pixel[2] > 150,
                "{clip}: expected a painted tile at the border edge, got {pixel:?}"
            );
        } else {
            assert_pixel_near(
                &rendered.frame,
                edge_x,
                30,
                BLACK,
                2,
                &format!("{clip}: tile clipped at the box edge"),
            );
        }
    }

    // content-box clip inside the 10px padding: the padding ring stays black.
    let markup = box_markup(
        80,
        60,
        &format!(
            "box-sizing:border-box;padding:10px;border:5px solid transparent;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top;background-origin:padding-box;background-clip:content-box"
        ),
    );
    let rendered = render_markup("bg-clip-content-ring", &markup, Vec2::new(100.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 10, 30, BLACK, 2, "padding ring outside content box");
    // Tiles stay anchored at the padding-box origin (5) but clip to the
    // content box: 5..25 is blue-dominant at x=20, 25..45 red at x=32.
    assert_pixel_near(&rendered.frame, 20, 30, BLUE, 6, "content box tile blue half");
    assert_pixel_near(&rendered.frame, 32, 30, RED, 6, "content box next tile red half");
}

#[test]
fn background_clip_border_box_follows_border_radius() {
    // Border-box clip keeps the rounded outer corners; content-box clip is
    // square and starts inside the padding.
    let rounded = box_markup(
        80,
        80,
        &format!(
            "border-radius:40px;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top;background-clip:border-box"
        ),
    );
    let (scene, _) = scene_with_html("bg-clip-rounded-border", &rounded, Vec2::new(80.0, 80.0));
    let rendered = render_cpu(&scene);
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 1, 1, BLACK, 2, "border-box clip rounded corner");
    assert_pixel_near(&rendered.frame, 16, 10, BLUE, 6, "border-box clip interior");
    assert_gpu_parity(&scene, &rendered.frame, "rounded border-box background clip");

    let content = box_markup(
        80,
        80,
        &format!(
            "border-radius:40px;padding:20px;box-sizing:border-box;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:repeat;background-position:left top;background-clip:content-box"
        ),
    );
    let rendered = render_markup("bg-clip-rounded-content", &content, Vec2::new(80.0, 80.0));
    assert_no_placement_diagnostics(&rendered);
    // The content box is 40x40 at (20,20); its top-left corner is square even
    // though the border box is rounded.
    assert_pixel_near(&rendered.frame, 21, 21, RED, 6, "content clip square corner");
    assert_pixel_near(&rendered.frame, 4, 40, BLACK, 2, "padding ring outside content clip");
}

#[test]
fn repeat_space_distributes_equal_gaps_between_tiles() {
    // 100px wide box, 20px tiles -> 5 tiles, leftover 0: tiles stay flush.
    let markup = box_markup(
        100,
        20,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:space;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-space-flush", &markup, Vec2::new(100.0, 20.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 10, RED, 4, "space flush tile 0");
    assert_pixel_near(&rendered.frame, 24, 10, RED, 4, "space flush tile 1");

    // 100px wide box, 22px tiles -> 4 tiles, leftover 12px -> 4px gaps.
    let markup = box_markup(
        100,
        22,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:22px 22px;background-repeat:space;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-space-gaps", &markup, Vec2::new(100.0, 22.0));
    assert_no_placement_diagnostics(&rendered);
    // Tile 0: 0..22, gap 22..26, tile 1: 26..48, gap 48..52, ...
    assert_pixel_near(&rendered.frame, 2, 10, RED, 4, "space edge tile 0 red");
    assert_pixel_near(&rendered.frame, 18, 10, BLUE, 4, "space edge tile 0 blue");
    assert_pixel_near(&rendered.frame, 24, 10, BLACK, 2, "space gap 0");
    assert_pixel_near(&rendered.frame, 28, 10, RED, 4, "space tile 1 red");
    assert_pixel_near(&rendered.frame, 44, 10, BLUE, 4, "space tile 1 blue");
    assert_pixel_near(&rendered.frame, 50, 10, BLACK, 2, "space gap 1");
    // Last tile is flush with the right edge (78..100).
    assert_pixel_near(&rendered.frame, 80, 10, RED, 4, "space edge tile last red");
    assert_pixel_near(&rendered.frame, 96, 10, BLUE, 4, "space edge tile last blue");

    // One tile larger than the box: space paints a single image at its position.
    let markup = box_markup(
        40,
        20,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:60px 20px;background-repeat:space;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-space-oversize", &markup, Vec2::new(40.0, 20.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 10, RED, 4, "space oversize single image");
}

#[test]
fn repeat_round_rescales_tiles_to_a_whole_count() {
    // 100px wide box, 30px tiles -> round(100/30) = 3 tiles of 33.33px.
    let markup = box_markup(
        100,
        30,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:30px 30px;background-repeat:round;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-round-three", &markup, Vec2::new(100.0, 30.0));
    assert_no_placement_diagnostics(&rendered);
    // Tile boundaries at 0, 33.33, 66.67, 100.
    assert_pixel_near(&rendered.frame, 2, 10, RED, 4, "round tile 0 red");
    assert_pixel_near(&rendered.frame, 30, 10, BLUE, 4, "round tile 0 blue");
    assert_pixel_near(&rendered.frame, 36, 10, RED, 4, "round tile 1 red");
    assert_pixel_near(&rendered.frame, 62, 10, BLUE, 4, "round tile 1 blue");
    assert_pixel_near(&rendered.frame, 70, 10, RED, 4, "round tile 2 red");
    assert_pixel_near(&rendered.frame, 96, 10, BLUE, 4, "round tile 2 blue");

    // 100px wide box, 40px tiles -> round(2.5) = 3 (ties away from zero) so
    // each tile is 33.33px rather than 2 tiles of 50px.
    let markup = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:40px 40px;background-repeat:round;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-round-ties", &markup, Vec2::new(100.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 36, 10, RED, 4, "round tie tile 1 red");
    assert_pixel_near(&rendered.frame, 62, 10, BLUE, 4, "round tie tile 1 blue");

    // 100px wide box, 70px tiles -> round(1.43) = 1 tile scaled to the box.
    let markup = box_markup(
        100,
        20,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:70px 20px;background-repeat:round;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-round-one", &markup, Vec2::new(100.0, 20.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 4, 10, RED, 4, "round single tile red");
    assert_pixel_near(&rendered.frame, 94, 10, BLUE, 4, "round single tile blue");
}

#[test]
fn repeat_two_value_axes_combine_space_round_and_repeat() {
    // space horizontally, no-repeat vertically: one row of spaced tiles.
    let markup = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:22px 20px;background-repeat:space no-repeat;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-two-value-space", &markup, Vec2::new(100.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 2, 10, RED, 4, "two-value space row red");
    assert_pixel_near(&rendered.frame, 80, 10, RED, 4, "two-value space last tile");
    assert_pixel_near(&rendered.frame, 4, 30, BLACK, 2, "two-value space bottom row empty");

    // round horizontally, repeat vertically: integer columns and tiled rows.
    let markup = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:30px 20px;background-repeat:round repeat;background-position:left top"
        ),
    );
    let rendered = render_markup("bg-two-value-round", &markup, Vec2::new(100.0, 40.0));
    assert_no_placement_diagnostics(&rendered);
    assert_pixel_near(&rendered.frame, 2, 10, RED, 4, "two-value round row 0");
    assert_pixel_near(&rendered.frame, 2, 30, RED, 4, "two-value round row 1");
    assert_pixel_near(&rendered.frame, 36, 30, RED, 4, "two-value round column 1");

    // repeat-x legacy form is the (repeat, no-repeat) pair.
    let legacy = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:22px 20px;background-repeat:repeat-x;background-position:left top"
        ),
    );
    let pair = box_markup(
        100,
        40,
        &format!(
            "background-image:{HARD_GRADIENT};background-size:22px 20px;background-repeat:repeat no-repeat;background-position:left top"
        ),
    );
    let legacy_rendered = render_markup("bg-legacy-repeat-x", &legacy, Vec2::new(100.0, 40.0));
    let pair_rendered = render_markup("bg-pair-repeat-x", &pair, Vec2::new(100.0, 40.0));
    assert_eq!(
        legacy_rendered.frame.pixels(),
        pair_rendered.frame.pixels(),
        "repeat-x must match the repeat no-repeat pair"
    );
}

#[test]
fn forced_hover_state_changes_origin_clip_and_repeat() {
    let markup = format!(
        r#"<style>#card{{position:absolute;left:0;top:0;width:80px;height:60px;box-sizing:border-box;padding:10px;border:5px solid transparent;background-image:{HARD_GRADIENT};background-size:20px 20px;background-repeat:no-repeat;background-position:left top;background-origin:padding-box;background-clip:border-box}}#card:hover{{background-origin:content-box;background-clip:content-box;background-repeat:space}}</style><body style="margin:0"><div id="card"></div></body>"#
    );
    let (scene, host) = scene_with_html("bg-hover-origin", &markup, Vec2::new(100.0, 80.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .render(&scene, &AssetMap::new(), 0, rate(), RenderOptions::default())
        .expect("default render");
    assert_no_placement_diagnostics(&default);
    assert_pixel_near(&default.frame, 9, 13, RED, 4, "default padding-box origin");

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("hovered render");
    assert_no_placement_diagnostics(&hovered);
    assert_pixel_near(&hovered.frame, 9, 13, BLACK, 2, "hover padding ring clipped");
    assert_pixel_near(&hovered.frame, 19, 23, RED, 4, "hover content-box origin");
    assert_pixel_near(&hovered.frame, 4, 40, BLACK, 2, "hover border area clipped");
}

#[test]
fn html_frame_semantic_export_emits_origin_clip_and_two_value_repeat() {
    let markup = r#"<style>#card{position:absolute;left:0;top:0;width:120px;height:80px;padding:10px;border:5px solid transparent;background-image:linear-gradient(90deg,#ff0000,#0000ff);background-position:left top;background-size:22px 20px;background-repeat:space round;background-origin:content-box;background-clip:padding-box}#card:hover{background-repeat:repeat-x;background-origin:border-box;background-clip:border-box}</style><body style="margin:0"><div id="card"></div></body>"#;
    let (scene, host) = scene_with_html("bg-export-v2", markup, Vec2::new(140.0, 100.0));
    let renderer = SceneRenderer::new(Backend::Cpu).expect("CPU renderer");
    let default = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    let html = &default.html;
    assert!(html.contains("background-origin:content-box;"), "{html}");
    assert!(html.contains("background-clip:padding-box;"), "{html}");
    assert!(html.contains("background-repeat:space round;"), "{html}");
    assert!(html.contains("background-size:22px 20px;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "bg-export-v2")
        .expect("host parity");
    let placement = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.background_placement")
        .expect("html.background_placement feature");
    assert_eq!(placement.parity, HtmlParity::Approximate);
    assert!(placement.detail.contains("background-origin"), "{}", placement.detail);
    assert!(placement.detail.contains("background-clip"), "{}", placement.detail);
    assert!(placement.detail.contains("space/round"), "{}", placement.detail);

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(hovered.html.contains("background-repeat:repeat-x;"), "{}", hovered.html);
    assert!(hovered.html.contains("background-origin:border-box;"), "{}", hovered.html);
    assert!(hovered.html.contains("background-clip:border-box;"), "{}", hovered.html);
    assert!(!hovered.html.contains("space round"), "{}", hovered.html);
}

#[test]
fn default_background_placement_pixels_are_identical_with_explicit_defaults() {
    let markup = |extra: &str| {
        box_markup(
            120,
            60,
            &format!(
                "padding:6px;border:3px solid transparent;background-image:linear-gradient(90deg,#ff0000,#0000ff){extra}"
            ),
        )
    };
    let implicit = render_markup(
        "bg-default-identity-implicit",
        &markup(""),
        Vec2::new(140.0, 80.0),
    );
    let explicit = render_markup(
        "bg-default-identity-explicit",
        &markup(
            ";background-position:0% 0%;background-size:auto;background-repeat:repeat;background-origin:padding-box;background-clip:border-box",
        ),
        Vec2::new(140.0, 80.0),
    );
    assert_eq!(
        implicit.frame.pixels(),
        explicit.frame.pixels(),
        "explicit default origin/clip/repeat must be pixel-identical"
    );
    assert_no_placement_diagnostics(&implicit);
    assert_no_placement_diagnostics(&explicit);
}

#[test]
fn repeat_round_and_space_stay_bounded_and_warn_when_capped() {
    // round with a tiny tile still resolves to a bounded integer count.
    let markup = box_markup(
        64,
        64,
        "background-image:linear-gradient(#ff0000,#ff0000);background-size:2px 2px;background-repeat:round;background-position:left top",
    );
    let rendered = render_markup("bg-round-cap", &markup, Vec2::new(64.0, 64.0));
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_compile_error"),
        "{:?}",
        rendered.warnings
    );
    // 64 / 2 = 32 round tiles per axis (1024 tiles) is past the cap, so the
    // render stays bounded and only the first tiles near the origin paint.
    assert_eq!(
        rendered
            .warnings
            .iter()
            .filter(|warning| warning.code == "html_background_repeat_capped")
            .count(),
        1,
        "{:?}",
        rendered.warnings
    );
    // 2px round tiles paint the first 256 tiles (32 columns x 8 rows).
    assert_pixel_near(&rendered.frame, 0, 0, RED, 4, "round capped tile paints near origin");
    assert_pixel_near(&rendered.frame, 60, 60, BLACK, 2, "round capped tiles beyond the cap");

    // space with many small tiles across two axes is capped and warns once.
    let markup = box_markup(
        100,
        100,
        "background-image:linear-gradient(#ff0000,#ff0000);background-size:1px 1px;background-repeat:space;background-position:left top",
    );
    let rendered = render_markup("bg-space-cap", &markup, Vec2::new(100.0, 100.0));
    let cap_warnings = rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "html_background_repeat_capped")
        .count();
    assert_eq!(cap_warnings, 1, "{:?}", rendered.warnings);
    assert_pixel_near(&rendered.frame, 2, 2, RED, 4, "space capped tile paints");
}

#[test]
fn background_repeat_tile_cap_warns_and_stays_bounded() {
    let markup = box_markup(
        100,
        100,
        "background-image:linear-gradient(#ff0000,#ff0000);background-size:1px 1px;background-repeat:repeat;background-position:left top",
    );
    let rendered = render_markup("bg-tile-cap", &markup, Vec2::new(100.0, 100.0));
    let cap_warnings: Vec<_> = rendered
        .warnings
        .iter()
        .filter(|warning| warning.code == "html_background_repeat_capped")
        .collect();
    assert_eq!(cap_warnings.len(), 1, "{:?}", rendered.warnings);
    assert!(cap_warnings[0].message.contains("256"), "{:?}", cap_warnings[0]);
    assert_pixel_near(&rendered.frame, 5, 2, RED, 4, "capped tile painted near origin");
    assert_pixel_near(&rendered.frame, 80, 20, BLACK, 2, "capped tile beyond 256 unpainted");
}
