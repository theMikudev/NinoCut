//! M40 CSS text-indent v1 engine integration: computed style to appended
//! rendering pixel geometry for positive/negative/zero indentation, wrapping
//! first-line geometry, forced hover/focus inheritance, materialization
//! warnings and baked line placement, semantic export CSS/parity, typed
//! diagnostics with fallback, and CPU/GPU parity.

use std::sync::{Mutex, MutexGuard};

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{BoxKind, TextMeasurer, TextMetrics};
use ninocut_html::style::TextStyle as HtmlTextStyle;
use ninocut_html::{Compilation, CompileOptions, Size};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene, TextBoxSize};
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
                    width: layout.width.max(1.0),
                    height,
                    ascent,
                    descent: (height - ascent).max(0.0),
                }
            }
            Err(_) => TextMetrics {
                width: (text.chars().count() as f32
                    * (style.font_size * 0.6 + finite_or_zero(style.letter_spacing)))
                    .max(1.0),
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

fn text_runs(compilation: &Compilation) -> Vec<&ninocut_html::layout::TextRun> {
    compilation
        .layout
        .iter()
        .filter(|(_, layout_box)| layout_box.kind == BoxKind::Text)
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect()
}

fn run_containing<'a>(
    compilation: &'a Compilation,
    needle: &str,
) -> &'a ninocut_html::layout::TextRun {
    text_runs(compilation)
        .into_iter()
        .find(|run| run.text.contains(needle))
        .unwrap_or_else(|| panic!("missing text run containing {needle:?}"))
}

fn run_exact<'a>(
    compilation: &'a Compilation,
    text: &str,
) -> &'a ninocut_html::layout::TextRun {
    text_runs(compilation)
        .into_iter()
        .find(|run| run.text == text)
        .unwrap_or_else(|| panic!("missing exact text run {text:?}"))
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

fn assert_no_text_indent_diagnostics(rendered: &RenderedFrame) {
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
            "supported text-indent must not diagnose: {:?}",
            rendered.warnings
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

/// Bounding box of visibly lit pixels (any RGB channel above 32) inside a region.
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
        "expected visible text ink inside {region:?}"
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

fn indent_markup(declaration: &str) -> String {
    format!(
        r#"<style>
        body {{ margin: 0; }}
        #text {{
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #00ff00; background: #000000; white-space: nowrap;
            {declaration}
        }}
    </style><body><div id="text">Hello world</div></body>"#
    )
}

#[test]
fn default_normal_and_zero_text_indent_render_pixel_identically() {
    let size = Vec2::new(280.0, 100.0);
    let cpu_renderer = renderer();
    let text = Mutex::new(TextRenderer::new(font_book()));
    let variants = [
        ("text-indent-plain", ""),
        ("text-indent-normal", "text-indent: normal;"),
        ("text-indent-zero-px", "text-indent: 0px;"),
        ("text-indent-zero-neg", "text-indent: -0px;"),
    ];
    let mut baseline_pixels: Option<Vec<u8>> = None;
    let mut baseline_x = 0.0f32;
    for (name, declaration) in variants {
        let markup = indent_markup(declaration);
        let compilation = compile_html(&markup, size, &ForcedStates::new(), &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{name}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let run = run_exact(&compilation, "Hello world");
        assert_eq!(run.style.text_indent.to_bits(), 0, "{name}");
        assert_eq!(run.lines.len(), 1, "{name}");
        let parent = element_box(&compilation, "html:text");
        let line_x = run.lines[0].rect.x - parent.content.x;
        if baseline_pixels.is_none() {
            baseline_x = line_x;
        } else {
            approx(line_x, baseline_x);
        }
        let (scene, _) = scene_with_html(name, &markup, size);
        let rendered = render_cpu(&cpu_renderer, &scene);
        assert_no_text_indent_diagnostics(&rendered);
        let pixels = rendered.frame.pixels().to_vec();
        match &baseline_pixels {
            Some(baseline) => assert_eq!(
                &pixels, baseline,
                "{name}: default/normal/zero text-indent must render pixel-identically"
            ),
            None => baseline_pixels = Some(pixels),
        }
    }
}

#[test]
fn positive_and_negative_text_indent_shift_first_line_wrap_and_render_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 40px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap;
        }
        #base { top: 10px; text-indent: normal; }
        #positive { top: 64px; text-indent: 24px; }
        #negative { top: 118px; text-indent: -16px; }
        #wrap {
            position: absolute; left: 40px; top: 172px; width: 100px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-indent: 50px;
        }
    </style><body><div id="base" class="line">Hello world</div><div id="positive" class="line">Hello world</div><div id="negative" class="line">Hello world</div><div id="wrap">Hello world</div></body>"#;
    let size = Vec2::new(360.0, 240.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let runs = text_runs(&compilation);
    let base_run = runs
        .iter()
        .copied()
        .find(|run| run.lines[0].rect.y < 50.0)
        .expect("base run");
    let positive_run = runs
        .iter()
        .copied()
        .find(|run| run.lines[0].rect.y >= 50.0 && run.lines[0].rect.y < 100.0)
        .expect("positive run");
    let negative_run = runs
        .iter()
        .copied()
        .find(|run| run.lines[0].rect.y >= 100.0 && run.lines[0].rect.y < 160.0)
        .expect("negative run");
    for (label, id, run, expected_indent, expected_shift) in [
        ("base", "html:base", base_run, 0.0, 0.0),
        ("positive", "html:positive", positive_run, 24.0, 24.0),
        ("negative", "html:negative", negative_run, -16.0, -16.0),
    ] {
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "Hello world", "{label}");
        approx(run.style.text_indent, expected_indent);
        let parent = element_box(&compilation, id);
        approx(run.lines[0].rect.x - parent.content.x, expected_shift);
    }

    let wrap_run = runs
        .iter()
        .copied()
        .find(|run| run.lines.len() >= 2 && run.text.contains("Hello"))
        .expect("wrapped run");
    assert!(
        wrap_run.lines.len() >= 2,
        "text-indent must participate in wrapping: {:?}",
        wrap_run.lines
    );
    let wrap_box = element_box(&compilation, "html:wrap");
    approx(wrap_run.lines[0].rect.x - wrap_box.content.x, 50.0);
    for line in &wrap_run.lines[1..] {
        approx(line.rect.x - wrap_box.content.x, 0.0);
    }

    let (scene, _) = scene_with_html("text-indent-render", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_text_indent_diagnostics(&rendered);
    let frame = &rendered.frame;
    let base_ink = ink_bounds(frame, Rect::new(0.0, 6.0, 360.0, 46.0));
    let positive_ink = ink_bounds(frame, Rect::new(0.0, 60.0, 360.0, 46.0));
    let negative_ink = ink_bounds(frame, Rect::new(0.0, 114.0, 360.0, 46.0));
    assert!(
        positive_ink.0 > base_ink.0 + 18,
        "positive text-indent must move the first line right: {positive_ink:?} vs {base_ink:?}"
    );
    assert!(
        negative_ink.0 + 10 < base_ink.0,
        "negative text-indent must move the first line left: {negative_ink:?} vs {base_ink:?}"
    );
    let base_ink_height = base_ink.3 - base_ink.2;
    let positive_ink_height = positive_ink.3 - positive_ink.2;
    let negative_ink_height = negative_ink.3 - negative_ink.2;
    assert!(
        base_ink_height.abs_diff(positive_ink_height) <= 1
            && base_ink_height.abs_diff(negative_ink_height) <= 1,
        "text-indent must not change vertical glyph placement: base height {base_ink_height}, positive {positive_ink_height}, negative {negative_ink_height}"
    );
    assert_gpu_parity(&scene, frame, "text indent positive/negative");
}

#[test]
fn forced_hover_and_focus_states_change_inherited_text_indent_pixels() {
    let markup = r#"<style>
        body { margin: 0; }
        #card {
            position: absolute; left: 60px; top: 20px; width: 260px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap; text-indent: normal;
        }
        #card:hover { text-indent: 24px; }
        #card:focus { text-indent: -12px; }
    </style><body><div id="card"><span id="label">Hello world</span></div></body>"#;
    let size = Vec2::new(360.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default_compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(default_compilation.diagnostics.is_empty());
    let default_run = run_exact(&default_compilation, "Hello world");
    assert_eq!(default_run.style.text_indent.to_bits(), 0);
    let default_card = element_box(&default_compilation, "html:card");
    let default_x = default_run.lines[0].rect.x - default_card.content.x;
    approx(default_x, 0.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered_compilation = compile_html(markup, size, &hover, &text);
    let hovered_run = run_exact(&hovered_compilation, "Hello world");
    approx(hovered_run.style.text_indent, 24.0);
    let hover_card = element_box(&hovered_compilation, "html:card");
    approx(hovered_run.lines[0].rect.x - hover_card.content.x, 24.0);
    approx(
        hovered_run.lines[0].rect.x - default_run.lines[0].rect.x,
        24.0,
    );

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused_compilation = compile_html(markup, size, &focus, &text);
    let focused_run = run_exact(&focused_compilation, "Hello world");
    approx(focused_run.style.text_indent, -12.0);
    let focus_card = element_box(&focused_compilation, "html:card");
    approx(focused_run.lines[0].rect.x - focus_card.content.x, -12.0);
    approx(
        focused_run.lines[0].rect.x - default_run.lines[0].rect.x,
        -12.0,
    );

    let (scene, host) = scene_with_html("text-indent-hover", markup, size);
    let cpu_renderer = renderer();
    let default_render = render_cpu(&cpu_renderer, &scene);
    assert_no_text_indent_diagnostics(&default_render);
    let hovered = render_forced(&cpu_renderer, &scene, &host, hover);
    assert_no_text_indent_diagnostics(&hovered);
    let focused = render_forced(&cpu_renderer, &scene, &host, focus);
    assert_no_text_indent_diagnostics(&focused);

    let region = Rect::new(0.0, 16.0, 360.0, 40.0);
    let default_ink = ink_bounds(&default_render.frame, region);
    let hover_ink = ink_bounds(&hovered.frame, region);
    let focus_ink = ink_bounds(&focused.frame, region);
    assert!(
        hover_ink.0 > default_ink.0 + 18,
        "hover text-indent must move inherited text right: {hover_ink:?} vs {default_ink:?}"
    );
    assert!(
        focus_ink.0 + 8 < default_ink.0,
        "focus negative text-indent must move inherited text left: {focus_ink:?} vs {default_ink:?}"
    );
}

#[test]
fn materialized_nonzero_text_indent_warns_once_and_bakes_line_placement() {
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 150px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            color: #ffffff; text-indent: 20px;
        }
    </style><body><div id="wrap">aaaa bbbb cccc</div></body>"#;
    let size = Vec2::new(240.0, 220.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let wrap_run = run_containing(&compilation, "aaaa");
    assert!(
        wrap_run.lines.len() >= 2,
        "expected wrapped lines for materialization test: {:?}",
        wrap_run.lines
    );
    approx(wrap_run.style.text_indent, 20.0);
    let wrap_box = element_box(&compilation, "html:wrap");
    approx(wrap_run.lines[0].rect.x - wrap_box.content.x, 20.0);
    for line in &wrap_run.lines[1..] {
        approx(line.rect.x - wrap_box.content.x, 0.0);
    }
    let border = wrap_box.border_box();

    let (mut scene, host) = scene_with_html("text-indent-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert_eq!(
        warnings.len(),
        1,
        "non-zero effective block text-indent must emit exactly one typed warning: {warnings:?}"
    );
    assert_eq!(
        warnings[0].code,
        "html_materialized_text_indent_unsupported",
        "{warnings:?}"
    );
    assert!(
        warnings[0].message.contains("text-indent"),
        "{:?}",
        warnings[0]
    );
    assert!(
        warnings[0]
            .message
            .contains("materialized HTML scene nodes cannot paint it"),
        "{:?}",
        warnings[0]
    );
    assert!(!created.is_empty());
    for (index, line) in wrap_run.lines.iter().enumerate() {
        let node_id = format!("html:wrap:text-{index}");
        assert!(
            created.iter().any(|id| id.as_str() == node_id),
            "missing materialized text node {node_id}: {created:?}"
        );
        let node = scene.node(&id(&node_id)).expect("materialized text node");
        let NodeKind::Text {
            content,
            style,
            box_size,
        } = &node.kind
        else {
            panic!("expected text node {node_id}");
        };
        assert_eq!(content, &line.text, "{node_id}");
        approx(style.letter_spacing, 0.0);
        let max_width = style.max_width.expect("materialized text max_width");
        approx(max_width, line.rect.width.max(1.0));
        let box_size = match box_size {
            Some(TextBoxSize::Fixed(size)) => *size,
            other => panic!("expected fixed box size for {node_id}, got {other:?}"),
        };
        approx(box_size.x, line.rect.width.max(1.0));
        approx(box_size.y, line.rect.height.max(1.0));
        approx(node.transform.position.x, line.rect.x - border.x);
        approx(node.transform.position.y, line.rect.y - border.y);
    }

    let (appended_scene, _) = scene_with_html("text-indent-appended", markup, size);
    let cpu_renderer = renderer();
    let appended = render_cpu(&cpu_renderer, &appended_scene);
    let materialized = render_cpu(&cpu_renderer, &scene);
    assert_no_text_indent_diagnostics(&appended);
    assert_no_text_indent_diagnostics(&materialized);
    for (index, line) in wrap_run.lines.iter().enumerate() {
        let region = Rect::new(0.0, line.rect.y - 2.0, 240.0, line.rect.height + 4.0);
        let appended_ink = ink_bounds(&appended.frame, region);
        let materialized_ink = ink_bounds(&materialized.frame, region);
        assert_ink_bounds_close(
            materialized_ink,
            appended_ink,
            1,
            &format!("materialized text-indent baked line {index}"),
        );
    }
    assert_gpu_parity(&scene, &materialized.frame, "materialized text indent baked");
}

#[test]
fn default_and_zero_text_indent_materialize_without_warning_and_match_appended_parity() {
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let cpu_renderer = renderer();
    let variants = [
        ("default", ""),
        ("normal", "text-indent: normal;"),
        ("zero", "text-indent: 0px;"),
    ];
    let mut baseline_materialized: Option<Vec<u8>> = None;
    let mut baseline_appended: Option<Vec<u8>> = None;
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    for (label, declaration) in variants {
        let markup = indent_markup(declaration);
        let compilation = compile_html(&markup, size, &ForcedStates::new(), &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{label}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let run = run_exact(&compilation, "Hello world");
        assert_eq!(run.style.text_indent.to_bits(), 0, "{label}");
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "Hello world", "{label}");
        let line = &run.lines[0];

        let materialize_name = format!("text-indent-default-{label}");
        let (mut scene, host) = scene_with_html(&materialize_name, &markup, size);
        let materialize_text = Mutex::new(TextRenderer::new(font_book()));
        let (created, warnings) = materialize_html_report(&mut scene, &host, &materialize_text)
            .expect("materialize HTML");
        assert!(
            warnings.is_empty(),
            "{label}: default/zero text-indent must materialize without warnings: {warnings:?}"
        );
        let node_id = id("html:text:text-0");
        assert!(
            created.iter().any(|created_id| created_id == &node_id),
            "{label}: missing materialized text node: {created:?}"
        );
        let node = scene.node(&node_id).expect("materialized text node");
        let NodeKind::Text {
            content,
            style,
            box_size,
        } = &node.kind
        else {
            panic!("expected text node html:text:text-0");
        };
        assert_eq!(content, "Hello world", "{label}");
        approx(style.letter_spacing, 0.0);
        let max_width = style.max_width.expect("materialized max width");
        approx(max_width, line.rect.width.max(1.0));
        let box_size = match box_size {
            Some(TextBoxSize::Fixed(box_size)) => *box_size,
            other => panic!("expected fixed box size for {label}, got {other:?}"),
        };
        approx(box_size.x, line.rect.width.max(1.0));
        approx(box_size.y, line.rect.height.max(1.0));

        let materialized = render_cpu(&cpu_renderer, &scene);
        assert_no_text_indent_diagnostics(&materialized);
        let appended_name = format!("text-indent-default-{label}-appended");
        let (appended_scene, _) = scene_with_html(&appended_name, &markup, size);
        let appended = render_cpu(&cpu_renderer, &appended_scene);
        assert_no_text_indent_diagnostics(&appended);
        let materialized_ink = ink_bounds(&materialized.frame, region);
        let appended_ink = ink_bounds(&appended.frame, region);
        assert_ink_bounds_close(
            materialized_ink,
            appended_ink,
            1,
            &format!("{label} materialized vs appended text-indent default"),
        );
        let materialized_pixels = materialized.frame.pixels().to_vec();
        let appended_pixels = appended.frame.pixels().to_vec();
        match &baseline_materialized {
            Some(baseline) => assert_eq!(
                &materialized_pixels, baseline,
                "{label}: default/normal/zero text-indent materialized pixels must match"
            ),
            None => baseline_materialized = Some(materialized_pixels),
        }
        match &baseline_appended {
            Some(baseline) => assert_eq!(
                &appended_pixels, baseline,
                "{label}: default/normal/zero text-indent appended pixels must match"
            ),
            None => baseline_appended = Some(appended_pixels),
        }
    }
}

#[test]
fn html_frame_semantic_export_emits_text_indent_zero_css_and_parity() {
    let markup = r#"<style>
        body { margin: 0; }
        #parent {
            position: absolute; left: 0; top: 0; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); text-indent: 12px;
        }
        #child { text-indent: -4px; }
        #plain {
            position: absolute; left: 0; top: 90px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); text-indent: normal;
        }
        #zero {
            position: absolute; left: 0; top: 120px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); text-indent: 0px;
        }
        #hover {
            position: absolute; left: 0; top: 150px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); text-indent: 2px;
        }
        #hover:hover { text-indent: 14px; }
    </style><body><div id="parent"><div id="inherit">AA BB</div><div id="child">CC DD</div></div><div id="plain">EE FF</div><div id="zero">GG HH</div><div id="hover">II JJ</div></body>"#;
    let size = Vec2::new(260.0, 200.0);
    let (scene, host) = scene_with_html("text-indent-export", markup, size);
    let cpu_renderer = renderer();
    let default = cpu_renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    let html = &default.html;
    assert!(
        html.matches("text-indent:0px;").count() >= 5,
        "every flattened text line must emit text-indent:0px;: {html}"
    );
    for forbidden in ["text-indent:12px;", "text-indent:-4px;", "text-indent:2px;"] {
        assert!(
            !html.contains(forbidden),
            "flattened text lines must not re-apply {forbidden}: {html}"
        );
    }
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "text-indent-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.text_indent")
        .expect("html.text_indent feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    assert!(feature.detail.contains("text-indent:0px"), "{}", feature.detail);
    assert!(
        feature.detail.contains("flattened text-line placement"),
        "{}",
        feature.detail
    );
    assert!(feature.detail.contains("first-line wrapping width"), "{}", feature.detail);
    assert!(feature.detail.contains("inline span overrides"), "{}", feature.detail);
    assert!(feature.detail.contains("browser"), "{}", feature.detail);

    let mut forced = ForcedStates::new();
    forced.insert_state("hover", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = cpu_renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(
        hovered.html.matches("text-indent:0px;").count() >= 5,
        "{}",
        hovered.html
    );
    assert!(
        !hovered.html.contains("text-indent:14px;") && !hovered.html.contains("text-indent:2px;"),
        "hover state must not emit nonzero text-indent on flattened lines: {}",
        hovered.html
    );

    let plain = r#"<style>
        body { margin: 0; }
        #a, #b { font-family: 'Noto Sans'; font-size: 20px; line-height: 28px; color: #000000; }
        #a { text-indent: normal; }
        #b { text-indent: 0px; }
    </style><body><div id="a">AA BB</div><div id="b">CC DD</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-text-indent-export", plain, size);
    let plain_export = cpu_renderer
        .export_html_frame(
            &plain_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("plain export");
    assert!(
        plain_export.html.matches("text-indent:0px;").count() >= 2,
        "{}",
        plain_export.html
    );
    assert!(
        plain_export
            .report
            .node_parity
            .iter()
            .all(|entry| entry
                .features
                .iter()
                .all(|feature| feature.feature != "html.text_indent")),
        "zero/normal text-indent must not claim an approximate text-indent feature"
    );
}

#[test]
fn inline_text_indent_override_does_not_apply_or_warn_when_block_has_none() {
    let markup = r#"<style>
        body { margin: 0; }
        #block {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap; text-indent: normal;
        }
        #inner { text-indent: 80px; }
    </style><body><div id="block"><span id="inner">Hello world</span></div></body>"#;
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(compilation.diagnostics.is_empty());
    let run = run_exact(&compilation, "Hello world");
    approx(run.style.text_indent, 80.0);
    let block = element_box(&compilation, "html:block");
    approx(run.lines[0].rect.x - block.content.x, 0.0);

    let (mut scene, host) = scene_with_html("text-indent-inline-override", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (_created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "inline text-indent override without block-container indent must not warn: {warnings:?}"
    );
    let rendered = render_cpu(&renderer(), &scene);
    assert_no_text_indent_diagnostics(&rendered);
}

#[test]
fn invalid_and_unsupported_text_indent_warn_typed_and_keep_fallback_style() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 10px; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: #ffffff; white-space: nowrap;
        }
        #invalid { top: 10px; text-indent: 2px; text-indent: 10%; }
        #unsupported { top: 50px; text-indent: 2px; text-indent: auto; }
        #calc-percent { top: 90px; text-indent: 4px; text-indent: calc(25%); }
    </style><body><div id="invalid" class="line">AA BB</div><div id="unsupported" class="line">CC DD</div><div id="calc-percent" class="line">EE FF</div></body>"#;
    let size = Vec2::new(240.0, 130.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let style_indent = |scene_id: &str| {
        compilation
            .style(
                compilation
                    .element_by_scene_id(scene_id)
                    .unwrap_or_else(|| panic!("missing element {scene_id}")),
            )
            .unwrap_or_else(|| panic!("missing style {scene_id}"))
            .text_indent
    };
    approx(style_indent("html:invalid"), 2.0);
    approx(style_indent("html:unsupported"), 2.0);
    approx(style_indent("html:calc-percent"), 4.0);
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::InvalidValue));
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedValue));
    assert!(!compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedProperty));

    let (scene, _) = scene_with_html("text-indent-diagnostics", markup, size);
    let rendered = render_cpu(&renderer(), &scene);
    assert!(
        !rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_compile_error"),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_invalid_value"
                && warning.message.contains("text-indent")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_unsupported_value"
                && warning.message.contains("text-indent")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered.warnings.iter().all(|warning| {
            !(warning.code == "html_unsupported_property"
                && warning.message.contains("text-indent"))
        }),
        "{:?}",
        rendered.warnings
    );
}
