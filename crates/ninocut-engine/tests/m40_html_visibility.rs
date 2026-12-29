//! M40 CSS `visibility` v1 engine integration: static paint skipping own
//! decorations/text while keeping layout and painting visible descendants,
//! nested override directions, opacity/transform wrapping of visible
//! descendants, forced states, materialization without hidden children or
//! paint warnings, semantic HTML frame export, and CPU/GPU parity.

use std::sync::{Mutex, MutexGuard};

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlStates,
    InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{TextMeasurer, TextMetrics};
use ninocut_html::style::TextStyle as HtmlTextStyle;
use ninocut_html::{Compilation, CompileOptions, Size};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene};
use ninocut_text::{
    FontBook, FontStyle as TextFontStyle, FontWeight, TextAlign as CrateTextAlign, TextRenderer,
    TextStyle as CrateTextStyle,
};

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

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

fn lock_text(text: &Mutex<TextRenderer>) -> MutexGuard<'_, TextRenderer> {
    text.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn native_style(style: &HtmlTextStyle, max_width: Option<f32>) -> CrateTextStyle {
    let mut native = CrateTextStyle::new(
        style
            .font_family
            .first()
            .cloned()
            .unwrap_or_else(|| "sans-serif".to_string()),
        style.font_size,
    );
    native.weight = FontWeight::new(style.font_weight);
    native.style = match style.font_style {
        ninocut_html::style::FontStyle::Normal => TextFontStyle::Normal,
        ninocut_html::style::FontStyle::Italic => TextFontStyle::Italic,
        ninocut_html::style::FontStyle::Oblique => TextFontStyle::Oblique,
    };
    native.color = style.color;
    native.line_height = (style.line_height / style.font_size).max(0.01);
    native.letter_spacing = style.letter_spacing;
    native.align = match style.text_align {
        ninocut_html::style::TextAlign::Left => CrateTextAlign::Left,
        ninocut_html::style::TextAlign::Center => CrateTextAlign::Center,
        ninocut_html::style::TextAlign::Right => CrateTextAlign::Right,
        ninocut_html::style::TextAlign::Justify => CrateTextAlign::Justify,
    };
    native.max_width = max_width;
    native.max_lines = None;
    native
}

struct TestMeasurer<'a> {
    text: &'a Mutex<TextRenderer>,
}

impl TextMeasurer for TestMeasurer<'_> {
    fn measure(&self, text: &str, style: &HtmlTextStyle) -> TextMetrics {
        let mut native = native_style(style, None);
        native.max_width = None;
        let mut renderer = lock_text(self.text);
        match renderer.layout(text, &native) {
            Ok(layout) => {
                let height = layout.height.max(1.0);
                let ascent = layout
                    .lines
                    .first()
                    .map_or(style.font_size * 0.8, |line| line.baseline);
                TextMetrics {
                    width: layout.width,
                    height,
                    ascent,
                    descent: (height - ascent).max(0.0),
                }
            }
            Err(_) => TextMetrics {
                width: (text.chars().count() as f32
                    * (style.font_size * 0.6 + finite_or_zero(style.letter_spacing))),
                height: (style.font_size * 1.2).max(1.0),
                ascent: style.font_size * 0.8,
                descent: style.font_size * 0.2,
            },
        }
    }
}

fn compile_html(
    markup: &str,
    size: Vec2,
    states: &ForcedStates,
    text: &Mutex<TextRenderer>,
) -> Compilation {
    let options = CompileOptions {
        viewport: Size::new(size.x, size.y),
        ..CompileOptions::default()
    };
    ninocut_html::compile_with_measurer_and_states(
        markup,
        &[],
        &options,
        &TestMeasurer { text },
        states,
    )
    .expect("compile")
}

fn element_box<'a>(
    compilation: &'a Compilation,
    scene_id: &str,
) -> &'a ninocut_html::layout::LayoutBox {
    let node = compilation
        .element_by_scene_id(scene_id)
        .unwrap_or_else(|| panic!("missing element {scene_id}"));
    compilation
        .layout_box(node)
        .unwrap_or_else(|| panic!("missing layout box {scene_id}"))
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

fn assert_no_visibility_warnings(rendered: &RenderedFrame) {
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
            "supported visibility must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_export_visibility_warnings(export: &ninocut_engine::HtmlFrameExport) {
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
            "supported visibility export must not diagnose: {:?}",
            export.report.warnings
        );
    }
    for entry in &export.report.node_parity {
        for feature in &entry.features {
            assert!(
                !feature.feature.contains("visibility"),
                "visibility must not report a parity feature: {feature:?}"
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

fn region_pixel_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = ((region.x + region.width).ceil().max(0.0) as u32).min(frame.width());
    let y1 = ((region.y + region.height).ceil().max(0.0) as u32).min(frame.height());
    assert!(x0 < x1 && y0 < y1, "empty region {region:?}");
    (x0, y0, x1, y1)
}

fn region_is_dark(frame: &Frame, region: Rect, label: &str) {
    let (x0, y0, x1, y1) = region_pixel_bounds(frame, region);
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            assert!(
                pixel[0] <= 8 && pixel[1] <= 8 && pixel[2] <= 8,
                "{label}: pixel ({x},{y}) expected dark, got {pixel:?}"
            );
        }
    }
}

fn has_white_pixel(frame: &Frame) -> bool {
    frame
        .pixels()
        .chunks_exact(4)
        .any(|pixel| pixel[0] > 180 && pixel[1] > 180 && pixel[2] > 180)
}

fn has_yellow_text_pixel(frame: &Frame, region: Rect) -> bool {
    let (x0, y0, x1, y1) = region_pixel_bounds(frame, region);
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 160 && pixel[1] > 150 && pixel[2] < 100 {
                return true;
            }
        }
    }
    false
}

/// Bounding box of visibly lit pixels (any RGB channel above 32) inside a region.
fn ink_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let (x0, y0, x1, y1) = region_pixel_bounds(frame, region);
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
        "{label}: ink bounds {actual:?} vs {expected:?} (tolerance {tolerance})"
    );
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

fn text_line_markup<'a>(html: &'a str, text: &str) -> &'a str {
    let end_marker = format!(">{text}</div>");
    let end = html
        .find(&end_marker)
        .unwrap_or_else(|| panic!("missing text line {text:?} in {html}"));
    let start = html[..end]
        .rfind("<div data-part=\"html-text\"")
        .unwrap_or_else(|| panic!("missing text line markup for {text:?}"));
    &html[start..end + end_marker.len()]
}

#[test]
fn hidden_boxes_keep_layout_space_and_skip_own_paint_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #column { position: absolute; left: 10px; top: 10px; width: 60px; }
        #flow-before { width: 60px; height: 20px; background: #ffffff; }
        #flow-hidden { width: 60px; height: 40px; background: #ff0000; border: 4px solid #00ff00; visibility: hidden; }
        #flow-after { width: 60px; height: 20px; background: #00ffff; }
        #card { position: absolute; left: 100px; top: 20px; width: 100px; height: 60px; background: #ff0000; border: 5px solid #00ff00; outline: 4px solid #0000ff; color: #ffffff; font-family: 'Noto Sans'; font-size: 20px; line-height: 24px; visibility: hidden; }
        #visible-neighbor { position: absolute; left: 230px; top: 20px; width: 40px; height: 40px; background: #ffff00; }
    </style><body>
        <div id="column">
            <div id="flow-before"></div>
            <div id="flow-hidden">Hidden</div>
            <div id="flow-after"></div>
        </div>
        <div id="card">Secret</div>
        <div id="visible-neighbor"></div>
    </body>"#;
    let size = Vec2::new(300.0, 160.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let no_states = ForcedStates::new();
    let hidden_compilation = compile_html(markup, size, &no_states, &text);
    let visible_markup = markup.replace("visibility: hidden", "visibility: visible");
    let visible_compilation = compile_html(&visible_markup, size, &no_states, &text);
    assert!(
        hidden_compilation.diagnostics.is_empty(),
        "{:?}",
        hidden_compilation.diagnostics.as_slice()
    );
    assert!(
        visible_compilation.diagnostics.is_empty(),
        "{:?}",
        visible_compilation.diagnostics.as_slice()
    );
    for scene_id in [
        "html:flow-hidden",
        "html:flow-after",
        "html:card",
        "html:visible-neighbor",
    ] {
        assert_eq!(
            element_box(&hidden_compilation, scene_id).border_box(),
            element_box(&visible_compilation, scene_id).border_box(),
            "{scene_id}: visibility must not change layout geometry"
        );
    }

    let (scene, _) = scene_with_html("visibility-static", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    let second = render_cpu(&cpu, &scene);
    assert_no_visibility_warnings(&rendered);
    assert_no_visibility_warnings(&second);
    assert_eq!(
        rendered.frame.pixels(),
        second.frame.pixels(),
        "visibility rendering must be deterministic"
    );
    let frame = &rendered.frame;
    assert_pixel_near(frame, 30, 20, [255, 255, 255, 255], 2, "flow before paints");
    assert_pixel_near(frame, 12, 40, [0, 0, 0, 255], 2, "hidden flow border skipped");
    assert_pixel_near(frame, 30, 50, [0, 0, 0, 255], 2, "hidden flow keeps layout space");
    assert_pixel_near(
        frame,
        30,
        88,
        [0, 255, 255, 255],
        2,
        "flow after hidden box stays shifted by hidden height",
    );
    region_is_dark(
        frame,
        Rect::new(96.0, 16.0, 118.0, 78.0),
        "hidden card background, border, outline, and text are skipped",
    );
    assert_pixel_near(
        frame,
        250,
        40,
        [255, 255, 0, 255],
        2,
        "visible neighbor unaffected",
    );
    assert_gpu_parity(&scene, frame, "visibility hidden own paint");
}

#[test]
fn visibility_descendants_override_hidden_ancestors_at_laid_out_positions_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #hidden-parent { position: absolute; left: 20px; top: 20px; width: 180px; height: 100px; background: #ff0000; border: 4px solid #ff0000; visibility: hidden; font-family: 'Noto Sans'; font-size: 18px; line-height: 24px; color: #ffffff; }
        #visible-child { position: absolute; left: 16px; top: 14px; width: 100px; height: 50px; background: #00ff00; visibility: visible; font-family: 'Noto Sans'; font-size: 16px; line-height: 20px; color: #ffff00; }
        #rehidden { position: absolute; left: 70px; top: 20px; width: 20px; height: 20px; background: #0000ff; visibility: hidden; }
        #visible-grandchild { position: absolute; left: 4px; top: 4px; width: 12px; height: 12px; background: #00ffff; visibility: visible; }
    </style><body>
        <div id="hidden-parent">Hidden parent text
            <div id="visible-child">Hi<div id="rehidden"><div id="visible-grandchild"></div></div></div>
        </div>
    </body>"#;
    let size = Vec2::new(240.0, 150.0);
    let (scene, _) = scene_with_html("visibility-descendants", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_visibility_warnings(&rendered);
    let frame = &rendered.frame;
    assert_pixel_near(frame, 170, 100, [0, 0, 0, 255], 2, "hidden parent background skipped");
    assert_pixel_near(frame, 206, 60, [0, 0, 0, 255], 2, "hidden parent border skipped");
    assert!(!has_white_pixel(frame), "hidden parent text must not paint");
    region_is_dark(
        frame,
        Rect::new(24.0, 24.0, 15.0, 24.0),
        "hidden parent text region stays dark",
    );
    assert_pixel_near(
        frame,
        130,
        80,
        [0, 255, 0, 255],
        2,
        "visible child paints at its laid-out position inside hidden parent",
    );
    assert!(
        has_yellow_text_pixel(frame, Rect::new(40.0, 38.0, 100.0, 20.0)),
        "visible child text must paint at its laid-out position"
    );
    assert_pixel_near(
        frame,
        112,
        76,
        [0, 255, 0, 255],
        2,
        "rehidden box own background skipped while visible child background shows",
    );
    assert_pixel_near(
        frame,
        120,
        68,
        [0, 255, 255, 255],
        2,
        "visible grandchild inside rehidden box paints",
    );
    assert_gpu_parity(&scene, frame, "visibility descendant overrides");
}

#[test]
fn visibility_hidden_ancestor_wraps_visible_descendant_opacity_and_transform_once_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #hidden-parent { position: absolute; left: 20px; top: 20px; width: 100px; height: 60px; background: #00ff00; opacity: 0.5; visibility: hidden; transform: translate(30px, 10px); }
        #visible-child { position: absolute; left: 10px; top: 10px; width: 40px; height: 30px; background: #ff0000; visibility: visible; }
    </style><body><div id="hidden-parent"><div id="visible-child"></div></div></body>"#;
    let size = Vec2::new(200.0, 120.0);
    let (scene, _) = scene_with_html("visibility-opacity-transform", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_visibility_warnings(&rendered);
    let frame = &rendered.frame;
    assert_pixel_near(
        frame,
        80,
        55,
        [188, 0, 0, 255],
        8,
        "visible descendant receives hidden ancestor opacity once over black",
    );
    assert_pixel_near(
        frame,
        35,
        45,
        [0, 0, 0, 255],
        2,
        "visible descendant paints only at transformed position",
    );
    assert_pixel_near(
        frame,
        130,
        50,
        [0, 0, 0, 255],
        2,
        "hidden ancestor own background skipped despite opacity and transform",
    );
    assert_gpu_parity(&scene, frame, "visibility opacity and transform");
}

#[test]
fn forced_visibility_states_hide_and_reveal_boxes_and_keep_visible_descendants() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #wrap { position: absolute; left: 10px; top: 10px; width: 100px; height: 60px; background: #00ff00; }
        #wrap:hover { visibility: hidden; }
        #wrap:focus { visibility: hidden; }
        #wrap:active { visibility: hidden; }
        #inner { position: absolute; left: 10px; top: 10px; width: 30px; height: 30px; background: #ff0000; visibility: visible; }
        #reveal { position: absolute; left: 130px; top: 10px; width: 40px; height: 30px; background: #00ffff; visibility: hidden; }
        #reveal:hover { visibility: visible; }
    </style><body><div id="wrap"><div id="inner"></div></div><div id="reveal"></div></body>"#;
    let size = Vec2::new(200.0, 100.0);
    let (scene, host) = scene_with_html("visibility-states", markup, size);
    let cpu = renderer();
    let default = render_cpu(&cpu, &scene);
    assert_no_visibility_warnings(&default);
    assert_pixel_near(&default.frame, 90, 50, [0, 255, 0, 255], 2, "default wrap paints");
    assert_pixel_near(&default.frame, 35, 35, [255, 0, 0, 255], 2, "default inner paints");
    assert_pixel_near(&default.frame, 150, 25, [0, 0, 0, 255], 2, "default reveal hidden");

    let mut hover = ForcedStates::new();
    hover.insert_state("wrap", InteractionState::Hover);
    hover.insert_state("reveal", InteractionState::Hover);
    let hovered = render_forced(&cpu, &scene, &host, hover);
    assert_no_visibility_warnings(&hovered);
    assert_pixel_near(&hovered.frame, 90, 50, [0, 0, 0, 255], 2, "hover hides wrap own box");
    assert_pixel_near(
        &hovered.frame,
        35,
        35,
        [255, 0, 0, 255],
        2,
        "hover keeps explicit visible descendant",
    );
    assert_pixel_near(
        &hovered.frame,
        150,
        25,
        [0, 255, 255, 255],
        2,
        "hover reveals default-hiding box",
    );

    let mut focus = ForcedStates::new();
    focus.insert_state("wrap", InteractionState::Focus);
    let focused = render_forced(&cpu, &scene, &host, focus);
    assert_no_visibility_warnings(&focused);
    assert_pixel_near(&focused.frame, 90, 50, [0, 0, 0, 255], 2, "focus hides wrap own box");
    assert_pixel_near(
        &focused.frame,
        35,
        35,
        [255, 0, 0, 255],
        2,
        "focus keeps explicit visible descendant",
    );
    assert_pixel_near(&focused.frame, 150, 25, [0, 0, 0, 255], 2, "focus keeps reveal hidden");

    let mut active = ForcedStates::new();
    active.insert_state("wrap", InteractionState::Active);
    let active = render_forced(&cpu, &scene, &host, active);
    assert_no_visibility_warnings(&active);
    assert_pixel_near(&active.frame, 90, 50, [0, 0, 0, 255], 2, "active hides wrap own box");
    assert_pixel_near(
        &active.frame,
        35,
        35,
        [255, 0, 0, 255],
        2,
        "active keeps explicit visible descendant",
    );
    assert_pixel_near(&active.frame, 150, 25, [0, 0, 0, 255], 2, "active keeps reveal hidden");

    assert_ne!(default.frame.pixels(), hovered.frame.pixels());
    assert_ne!(default.frame.pixels(), focused.frame.pixels());
    assert_ne!(
        hovered.frame.pixels(),
        focused.frame.pixels(),
        "hover reveal state must differ from focus"
    );
    assert_ne!(default.frame.pixels(), active.frame.pixels());
    assert_gpu_parity(&scene, &default.frame, "visibility forced states");
}

#[test]
fn materialized_visibility_omits_hidden_paint_and_matches_appended_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #root { position: relative; width: 220px; height: 120px; }
        #hidden { position: absolute; left: 20px; top: 20px; width: 120px; height: 60px; background: #ff0000; border: 4px solid #00ff00; outline: 3px solid #0000ff; box-shadow: 0 0 6px #ffffff; background-image: linear-gradient(#ff0000, #0000ff); visibility: hidden; font-family: 'Noto Sans'; font-size: 18px; line-height: 22px; color: #ffffff; text-shadow: 1px 1px 0 #000000; }
        #child-visible { position: absolute; left: 10px; top: 10px; width: 80px; height: 40px; background: #00ff00; visibility: visible; font-family: 'Noto Sans'; font-size: 16px; line-height: 20px; color: #ffff00; }
    </style><body><div id="root">
        <div id="hidden">Hidden text<div id="child-visible">Shown</div></div>
    </div></body>"#;
    let size = Vec2::new(220.0, 120.0);
    let (mut scene, host) = scene_with_html("visibility-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "hidden own background-image, box-shadow, outline, border, hidden text-shadow, and hidden text must materialize without warnings: {warnings:?}"
    );
    let created_strings: Vec<&str> = created.iter().map(|node| node.as_str()).collect();
    assert!(
        created_strings.contains(&"html:root"),
        "missing root group: {created_strings:?}"
    );
    assert!(
        created_strings.contains(&"html:hidden"),
        "hidden element group must stay addressable: {created_strings:?}"
    );
    assert!(
        !created_strings
            .iter()
            .any(|node| node.starts_with("html:hidden:bg")),
        "hidden element must not materialize background: {created_strings:?}"
    );
    assert!(
        !created_strings
            .iter()
            .any(|node| node.starts_with("html:hidden:border")),
        "hidden element must not materialize border: {created_strings:?}"
    );
    assert!(
        !created_strings
            .iter()
            .any(|node| node.starts_with("html:hidden:outline")),
        "hidden element must not materialize outline: {created_strings:?}"
    );
    assert!(
        !created_strings
            .iter()
            .any(|node| node.starts_with("html:hidden:text-")),
        "hidden text must not materialize text or decoration nodes: {created_strings:?}"
    );
    assert!(
        created_strings.contains(&"html:child-visible"),
        "missing visible descendant group: {created_strings:?}"
    );
    assert!(
        created_strings.contains(&"html:child-visible:bg"),
        "visible descendant background must materialize: {created_strings:?}"
    );
    assert!(
        created_strings.contains(&"html:child-visible:text-0"),
        "visible descendant text must materialize: {created_strings:?}"
    );
    let shown = scene
        .node(&id("html:child-visible:text-0"))
        .expect("visible descendant text node");
    let NodeKind::Text { content, .. } = &shown.kind else {
        panic!("expected materialized text node");
    };
    assert_eq!(content.as_str(), "Shown");

    let cpu = renderer();
    let materialized = render_cpu(&cpu, &scene);
    let second = render_cpu(&cpu, &scene);
    assert_no_visibility_warnings(&materialized);
    assert_eq!(
        materialized.frame.pixels(),
        second.frame.pixels(),
        "materialized visibility rendering must be deterministic"
    );
    let (appended_scene, _) = scene_with_html("visibility-materialize-appended", markup, size);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_visibility_warnings(&appended);

    for (label, frame) in [("appended", &appended.frame), ("materialized", &materialized.frame)] {
        assert_pixel_near(frame, 18, 60, [0, 0, 0, 255], 2, &format!("{label}: hidden outline skipped"));
        assert_pixel_near(frame, 22, 60, [0, 0, 0, 255], 2, &format!("{label}: hidden border skipped"));
        assert_pixel_near(frame, 140, 80, [0, 0, 0, 255], 2, &format!("{label}: hidden background skipped"));
        assert_pixel_near(
            frame,
            105,
            65,
            [0, 255, 0, 255],
            2,
            &format!("{label}: visible descendant background paints"),
        );
        assert!(
            has_yellow_text_pixel(frame, Rect::new(34.0, 34.0, 80.0, 20.0)),
            "{label}: visible descendant text paints"
        );
        assert!(
            !has_white_pixel(frame),
            "{label}: hidden element text must not paint"
        );
    }
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    assert_ink_bounds_close(
        ink_bounds(&materialized.frame, region),
        ink_bounds(&appended.frame, region),
        1,
        "materialized visibility matches appended",
    );
    assert_gpu_parity(&appended_scene, &appended.frame, "visibility materialized appended");
    assert_gpu_parity(&scene, &materialized.frame, "visibility materialized scene");
}

#[test]
fn html_frame_semantic_export_emits_visibility_and_forced_states_without_parity_feature() {
    let size = Vec2::new(240.0, 140.0);
    let markup = r#"<style>
        html, body { margin: 0; }
        #card { position: absolute; left: 10px; top: 10px; width: 120px; height: 60px; background: #ff0000; visibility: hidden; font-family: 'Noto Sans'; font-size: 16px; line-height: 20px; color: #ffffff; }
        #child { position: absolute; left: 10px; top: 10px; width: 80px; height: 30px; background: #00ff00; visibility: visible; }
    </style><body><div id="card">Hidden text<div id="child">Shown</div></div></body>"#;
    let (scene, _) = scene_with_html("visibility-export", markup, size);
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
    assert_no_export_visibility_warnings(&export);
    assert!(export.html.contains("data-ninocut-id=\"html:card\""), "{}", export.html);
    assert!(export.html.contains("data-ninocut-id=\"html:child\""), "{}", export.html);
    let card_style = element_style(&export.html, "html:card");
    assert!(
        card_style.contains("visibility:hidden;"),
        "hidden element CSS must carry visibility:hidden: {card_style}"
    );
    let child_style = element_style(&export.html, "html:child");
    assert!(
        child_style.contains("visibility:visible;"),
        "visible descendant CSS must carry visibility:visible: {child_style}"
    );
    let hidden_text = text_line_markup(&export.html, "Hidden text");
    assert!(
        hidden_text.contains("visibility:hidden;"),
        "hidden text line CSS must carry visibility:hidden: {hidden_text}"
    );
    let shown_text = text_line_markup(&export.html, "Shown");
    assert!(
        shown_text.contains("visibility:visible;"),
        "visible descendant text line CSS must carry visibility:visible: {shown_text}"
    );

    let forced_markup = r#"<style>
        html, body { margin: 0; }
        #target { position: absolute; left: 10px; top: 10px; width: 100px; height: 40px; background: #ff0000; visibility: visible; font-family: 'Noto Sans'; font-size: 16px; line-height: 20px; color: #ffffff; }
        #target:hover { visibility: hidden; }
        #target:focus { visibility: hidden; }
    </style><body><div id="target">Visible text</div></body>"#;
    let (forced_scene, forced_host) =
        scene_with_html("forced-visibility-export", forced_markup, size);
    let default_forced = cpu
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default forced export");
    assert_no_export_visibility_warnings(&default_forced);
    let default_target_style = element_style(&default_forced.html, "html:target");
    assert!(
        default_target_style.contains("visibility:visible;"),
        "{default_target_style}"
    );
    let default_text = text_line_markup(&default_forced.html, "Visible text");
    assert!(default_text.contains("visibility:visible;"), "{default_text}");

    let mut hover = ForcedStates::new();
    hover.insert_state("target", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(forced_host.clone(), hover);
    let hovered = cpu
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert_no_export_visibility_warnings(&hovered);
    let hovered_target_style = element_style(&hovered.html, "html:target");
    assert!(
        hovered_target_style.contains("visibility:hidden;"),
        "{hovered_target_style}"
    );
    let hovered_text = text_line_markup(&hovered.html, "Visible text");
    assert!(hovered_text.contains("visibility:hidden;"), "{hovered_text}");

    let mut focus = ForcedStates::new();
    focus.insert_state("target", InteractionState::Focus);
    states.insert(forced_host, focus);
    let focused = cpu
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("focused export");
    assert_no_export_visibility_warnings(&focused);
    let focused_target_style = element_style(&focused.html, "html:target");
    assert!(
        focused_target_style.contains("visibility:hidden;"),
        "{focused_target_style}"
    );
    let focused_text = text_line_markup(&focused.html, "Visible text");
    assert!(
        focused_text.contains("visibility:hidden;"),
        "{focused_text}"
    );
    assert_ne!(
        default_forced.html, hovered.html,
        "forced hover hidden state must change exported visibility CSS"
    );
    assert_eq!(
        hovered_target_style, focused_target_style,
        "hover and focus both hide the target with identical exported element CSS"
    );
    assert_eq!(
        hovered_text, focused_text,
        "hover and focus both hide the target with identical exported text CSS"
    );
}
