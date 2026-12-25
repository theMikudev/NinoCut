//! M40 CSS word-spacing v1 engine integration: computed style to appended
//! rendering pixel geometry for positive/negative/zero spacing, forced
//! hover/focus inheritance, wrapped multi-line materialization warnings and
//! default parity, semantic export CSS/parity, typed diagnostics with fallback,
//! extreme-negative fallback, and CPU/GPU parity.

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

fn effective_word_spacing(
    renderer: &mut TextRenderer,
    native: &CrateTextStyle,
    word_spacing: f32,
) -> f32 {
    let word_spacing = finite_or_zero(word_spacing);
    if word_spacing >= 0.0 {
        return word_spacing;
    }
    let target = native.size.max(1.0) * 0.5;
    let mut base = native.clone();
    base.max_width = None;
    base.align = CrateTextAlign::Left;
    let base_space = renderer
        .layout(" ", &base)
        .ok()
        .map(|layout| layout.width)
        .filter(|width| width.is_finite() && *width > 0.0)
        .unwrap_or(target);
    let combined = base_space + word_spacing;
    if combined.is_finite() && combined > 0.0 {
        word_spacing
    } else {
        target - base_space
    }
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
        let word_spacing = finite_or_zero(style.word_spacing);
        let mut native = native_style(style, None);
        native.max_width = None;
        let mut renderer = lock_text(self.text);
        let effective_word_spacing = if word_spacing != 0.0 {
            effective_word_spacing(&mut renderer, &native, word_spacing)
        } else {
            0.0
        };
        let measured = if word_spacing != 0.0 {
            renderer.layout_with_word_spacing(text, &native, effective_word_spacing, &[])
        } else {
            renderer.layout(text, &native)
        };
        match measured {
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
            Err(_) => {
                let spaces = text.bytes().filter(|byte| *byte == b' ').count();
                TextMetrics {
                    width: (text.chars().count() as f32
                        * (style.font_size * 0.6 + finite_or_zero(style.letter_spacing))
                        + spaces as f32 * effective_word_spacing)
                        .max(1.0),
                    height: (style.font_size * 1.2).max(1.0),
                    ascent: style.font_size * 0.8,
                    descent: style.font_size * 0.2,
                }
            }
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

fn assert_no_word_spacing_diagnostics(rendered: &RenderedFrame) {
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
            "supported word-spacing must not diagnose: {:?}",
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

fn spacing_markup(declaration: &str) -> String {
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
fn default_normal_and_zero_word_spacing_render_pixel_identically() {
    let size = Vec2::new(280.0, 100.0);
    let cpu_renderer = renderer();
    let text = Mutex::new(TextRenderer::new(font_book()));
    let variants = [
        ("word-spacing-plain", ""),
        ("word-spacing-normal", "word-spacing: normal;"),
        ("word-spacing-zero-px", "word-spacing: 0px;"),
        ("word-spacing-zero-neg", "word-spacing: -0px;"),
    ];
    let mut baseline_pixels: Option<Vec<u8>> = None;
    let mut baseline_width = 0.0f32;
    for (name, declaration) in variants {
        let markup = spacing_markup(declaration);
        let compilation = compile_html(&markup, size, &ForcedStates::new(), &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{name}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let run = run_exact(&compilation, "Hello world");
        assert_eq!(run.style.word_spacing.to_bits(), 0, "{name}");
        assert_eq!(run.lines.len(), 1, "{name}");
        if baseline_pixels.is_none() {
            baseline_width = run.lines[0].rect.width;
        } else {
            approx(run.lines[0].rect.width, baseline_width);
        }
        let (scene, _) = scene_with_html(name, &markup, size);
        let rendered = render_cpu(&cpu_renderer, &scene);
        assert_no_word_spacing_diagnostics(&rendered);
        let pixels = rendered.frame.pixels().to_vec();
        match &baseline_pixels {
            Some(baseline) => assert_eq!(
                &pixels, baseline,
                "{name}: default/normal/zero word-spacing must render pixel-identically"
            ),
            None => baseline_pixels = Some(pixels),
        }
    }
}

#[test]
fn positive_and_negative_word_spacing_move_spaces_only_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 20px; width: 320px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: #ffffff; white-space: nowrap;
        }
        #base { top: 10px; word-spacing: normal; }
        #positive { top: 64px; word-spacing: 12px; }
        #negative { top: 118px; word-spacing: -8px; }
    </style><body><div id="base" class="line">AA BB</div><div id="positive" class="line">AA BB</div><div id="negative" class="line">AA BB</div></body>"#;
    let size = Vec2::new(360.0, 170.0);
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
        .find(|run| run.lines[0].rect.y >= 100.0)
        .expect("negative run");
    for (label, run, expected) in [
        ("base", base_run, 0.0),
        ("positive", positive_run, 12.0),
        ("negative", negative_run, -8.0),
    ] {
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "AA BB", "{label}");
        approx(run.style.word_spacing, expected);
    }
    let base_width = base_run.lines[0].rect.width;
    let positive_width = positive_run.lines[0].rect.width;
    let negative_width = negative_run.lines[0].rect.width;
    assert!(
        positive_width > base_width + 8.0,
        "positive word spacing must widen layout: {base_width} -> {positive_width}"
    );
    assert!(
        negative_width < base_width - 4.0,
        "negative word spacing must narrow layout: {base_width} -> {negative_width}"
    );

    let (scene, _) = scene_with_html("word-spacing-render", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_word_spacing_diagnostics(&rendered);
    let frame = &rendered.frame;
    let base_ink = ink_bounds(frame, Rect::new(0.0, 6.0, 360.0, 46.0));
    let positive_ink = ink_bounds(frame, Rect::new(0.0, 60.0, 360.0, 46.0));
    let negative_ink = ink_bounds(frame, Rect::new(0.0, 114.0, 360.0, 46.0));
    assert!(
        positive_ink.0.abs_diff(base_ink.0) <= 2,
        "positive word spacing must keep the first word fixed: {positive_ink:?} vs {base_ink:?}"
    );
    assert!(
        negative_ink.0.abs_diff(base_ink.0) <= 2,
        "negative word spacing must keep the first word fixed: {negative_ink:?} vs {base_ink:?}"
    );
    assert!(
        positive_ink.1 > base_ink.1 + 6,
        "positive word spacing must move the second word right: {positive_ink:?} vs {base_ink:?}"
    );
    assert!(
        base_ink.1 > negative_ink.1 + 3,
        "negative word spacing must pull the second word left: {base_ink:?} vs {negative_ink:?}"
    );
    assert_gpu_parity(&scene, frame, "word spacing positive/negative");
}

#[test]
fn forced_hover_and_focus_states_change_inherited_word_spacing_pixels() {
    let markup = r#"<style>
        body { margin: 0; }
        #card {
            position: absolute; left: 20px; top: 20px; width: 260px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap; word-spacing: normal;
        }
        #card:hover { word-spacing: 12px; }
        #card:focus { word-spacing: -5px; }
    </style><body><div id="card"><span id="label">AA BB</span></div></body>"#;
    let size = Vec2::new(300.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default_compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(default_compilation.diagnostics.is_empty());
    let default_run = run_exact(&default_compilation, "AA BB");
    assert_eq!(default_run.style.word_spacing.to_bits(), 0);
    let default_width = default_run.lines[0].rect.width;

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered_compilation = compile_html(markup, size, &hover, &text);
    let hovered_run = run_exact(&hovered_compilation, "AA BB");
    approx(hovered_run.style.word_spacing, 12.0);
    let hovered_width = hovered_run.lines[0].rect.width;
    assert!(
        hovered_width > default_width + 8.0,
        "hover word spacing must widen inherited text: {default_width} -> {hovered_width}"
    );

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused_compilation = compile_html(markup, size, &focus, &text);
    let focused_run = run_exact(&focused_compilation, "AA BB");
    approx(focused_run.style.word_spacing, -5.0);
    let focused_width = focused_run.lines[0].rect.width;
    assert!(
        focused_width < default_width - 4.0,
        "focus word spacing must narrow inherited text: {default_width} -> {focused_width}"
    );

    let (scene, host) = scene_with_html("word-spacing-hover", markup, size);
    let cpu_renderer = renderer();
    let default_render = render_cpu(&cpu_renderer, &scene);
    assert_no_word_spacing_diagnostics(&default_render);
    let hovered = render_forced(&cpu_renderer, &scene, &host, hover);
    assert_no_word_spacing_diagnostics(&hovered);
    let focused = render_forced(&cpu_renderer, &scene, &host, focus);
    assert_no_word_spacing_diagnostics(&focused);

    let region = Rect::new(0.0, 16.0, 300.0, 40.0);
    let default_ink = ink_bounds(&default_render.frame, region);
    let hover_ink = ink_bounds(&hovered.frame, region);
    let focus_ink = ink_bounds(&focused.frame, region);
    assert!(
        hover_ink.0.abs_diff(default_ink.0) <= 2,
        "hover must keep the first word fixed: {hover_ink:?} vs {default_ink:?}"
    );
    assert!(
        focus_ink.0.abs_diff(default_ink.0) <= 2,
        "focus must keep the first word fixed: {focus_ink:?} vs {default_ink:?}"
    );
    assert!(
        hover_ink.1 > default_ink.1 + 6,
        "hover word spacing must move the second word right: {hover_ink:?} vs {default_ink:?}"
    );
    assert!(
        default_ink.1 > focus_ink.1 + 2,
        "focus negative word spacing must pull the second word left: {default_ink:?} vs {focus_ink:?}"
    );
}

#[test]
fn materialized_nonzero_word_spacing_warns_once_and_omits_spacing() {
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 150px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            word-spacing: 6px; color: #ffffff;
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
    assert_eq!(wrap_run.lines.len(), 2, "{:?}", wrap_run.lines);
    assert_eq!(wrap_run.lines[0].text, "aaaa bbbb");
    assert_eq!(wrap_run.lines[1].text, "cccc");
    approx(wrap_run.style.word_spacing, 6.0);

    let wrap_box = compilation
        .layout_box(compilation.element_by_scene_id("html:wrap").expect("wrap element"))
        .expect("wrap layout box");
    let border = wrap_box.border_box();

    let (mut scene, host) = scene_with_html("word-spacing-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert_eq!(
        warnings.len(),
        1,
        "non-zero word-spacing must emit exactly one typed warning: {warnings:?}"
    );
    assert_eq!(
        warnings[0].code,
        "html_materialized_word_spacing_unsupported",
        "{warnings:?}"
    );
    assert!(
        warnings[0].message.contains("word-spacing"),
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

    let (appended_scene, _) = scene_with_html("word-spacing-appended", markup, size);
    let cpu_renderer = renderer();
    let appended = render_cpu(&cpu_renderer, &appended_scene);
    let materialized = render_cpu(&cpu_renderer, &scene);
    assert_no_word_spacing_diagnostics(&appended);
    assert_no_word_spacing_diagnostics(&materialized);
    let line0 = &wrap_run.lines[0];
    let line0_region = Rect::new(0.0, line0.rect.y - 2.0, 220.0, line0.rect.height + 4.0);
    let line1 = &wrap_run.lines[1];
    let line1_region = Rect::new(0.0, line1.rect.y - 2.0, 220.0, line1.rect.height + 4.0);
    let appended_line0 = ink_bounds(&appended.frame, line0_region);
    let materialized_line0 = ink_bounds(&materialized.frame, line0_region);
    assert!(
        materialized_line0.0.abs_diff(appended_line0.0) <= 1,
        "omitted word spacing must keep the first word fixed: {materialized_line0:?} vs {appended_line0:?}"
    );
    assert!(
        appended_line0.1 > materialized_line0.1 + 2,
        "materialization must omit non-zero word spacing on the spaced line: {materialized_line0:?} vs {appended_line0:?}"
    );
    let appended_line1 = ink_bounds(&appended.frame, line1_region);
    let materialized_line1 = ink_bounds(&materialized.frame, line1_region);
    assert_ink_bounds_close(
        materialized_line1,
        appended_line1,
        1,
        "omitted word spacing single-word line",
    );
    assert_gpu_parity(&scene, &materialized.frame, "materialized word spacing omitted");
}

#[test]
fn default_and_zero_word_spacing_materialize_without_warning_and_match_appended_parity() {
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let cpu_renderer = renderer();
    let variants = [
        ("default", ""),
        ("normal", "word-spacing: normal;"),
        ("zero", "word-spacing: 0px;"),
    ];
    let mut baseline_materialized: Option<Vec<u8>> = None;
    let mut baseline_appended: Option<Vec<u8>> = None;
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    for (label, declaration) in variants {
        let markup = spacing_markup(declaration);
        let compilation = compile_html(&markup, size, &ForcedStates::new(), &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{label}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let run = run_exact(&compilation, "Hello world");
        assert_eq!(run.style.word_spacing.to_bits(), 0, "{label}");
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "Hello world", "{label}");
        let line = &run.lines[0];

        let materialize_name = format!("word-spacing-default-{label}");
        let (mut scene, host) = scene_with_html(&materialize_name, &markup, size);
        let materialize_text = Mutex::new(TextRenderer::new(font_book()));
        let (created, warnings) = materialize_html_report(&mut scene, &host, &materialize_text)
            .expect("materialize HTML");
        assert!(
            warnings.is_empty(),
            "{label}: default/zero word-spacing must materialize without warnings: {warnings:?}"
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
        assert_no_word_spacing_diagnostics(&materialized);
        let appended_name = format!("word-spacing-default-{label}-appended");
        let (appended_scene, _) = scene_with_html(&appended_name, &markup, size);
        let appended = render_cpu(&cpu_renderer, &appended_scene);
        assert_no_word_spacing_diagnostics(&appended);
        let materialized_ink = ink_bounds(&materialized.frame, region);
        let appended_ink = ink_bounds(&appended.frame, region);
        assert_ink_bounds_close(
            materialized_ink,
            appended_ink,
            1,
            &format!("{label} materialized vs appended word-spacing default"),
        );
        let materialized_pixels = materialized.frame.pixels().to_vec();
        let appended_pixels = appended.frame.pixels().to_vec();
        match &baseline_materialized {
            Some(baseline) => assert_eq!(
                &materialized_pixels, baseline,
                "{label}: default/normal/zero word-spacing materialized pixels must match"
            ),
            None => baseline_materialized = Some(materialized_pixels),
        }
        match &baseline_appended {
            Some(baseline) => assert_eq!(
                &appended_pixels, baseline,
                "{label}: default/normal/zero word-spacing appended pixels must match"
            ),
            None => baseline_appended = Some(appended_pixels),
        }
    }
}

#[test]
fn html_frame_semantic_export_emits_word_spacing_css_and_parity() {
    let markup = r#"<style>
        body { margin: 0; }
        #parent {
            position: absolute; left: 0; top: 0; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); word-spacing: 4px;
        }
        #child { word-spacing: -2px; }
        #plain {
            position: absolute; left: 0; top: 90px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); word-spacing: normal;
        }
        #zero {
            position: absolute; left: 0; top: 120px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); word-spacing: 0px;
        }
        #hover {
            position: absolute; left: 0; top: 150px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); word-spacing: 2px;
        }
        #hover:hover { word-spacing: 8px; }
    </style><body><div id="parent"><div id="inherit">AA BB</div><div id="child">CC DD</div></div><div id="plain">EE FF</div><div id="zero">GG HH</div><div id="hover">II JJ</div></body>"#;
    let size = Vec2::new(260.0, 200.0);
    let (scene, host) = scene_with_html("word-spacing-export", markup, size);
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
    assert!(html.contains("word-spacing:4px;"), "{html}");
    assert!(html.contains("word-spacing:-2px;"), "{html}");
    assert!(
        html.matches("word-spacing:0px;").count() >= 2,
        "normal and 0px must emit word-spacing:0px;: {html}"
    );
    assert!(html.contains("word-spacing:2px;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "word-spacing-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.word_spacing")
        .expect("html.word_spacing feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    assert!(feature.detail.contains("flattened text lines"), "{}", feature.detail);
    assert!(
        feature.detail.contains("U+0020 word-separator space"),
        "{}",
        feature.detail
    );
    assert!(
        feature.detail.contains("excluding tab-generated spaces"),
        "{}",
        feature.detail
    );
    assert!(feature.detail.contains("browser shaping"), "{}", feature.detail);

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
        hovered.html.contains("word-spacing:8px;"),
        "{}",
        hovered.html
    );
    assert!(
        !hovered.html.contains("word-spacing:2px;"),
        "hover state must override base word-spacing: {}",
        hovered.html
    );

    let plain = r#"<style>
        body { margin: 0; }
        #a, #b { font-family: 'Noto Sans'; font-size: 20px; line-height: 28px; color: #000000; }
        #a { word-spacing: normal; }
        #b { word-spacing: 0px; }
    </style><body><div id="a">AA BB</div><div id="b">CC DD</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-word-spacing-export", plain, size);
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
        plain_export.html.matches("word-spacing:0px;").count() >= 2,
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
                .all(|feature| feature.feature != "html.word_spacing")),
        "zero/normal word-spacing must not claim an approximate word-spacing feature"
    );
}

#[test]
fn invalid_and_unsupported_word_spacing_warn_typed_and_keep_fallback_style() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 10px; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: #ffffff; white-space: nowrap;
        }
        #invalid { top: 10px; word-spacing: 2px; word-spacing: 10%; }
        #unsupported { top: 50px; word-spacing: 2px; word-spacing: auto; }
        #calc-percent { top: 90px; word-spacing: 4px; word-spacing: calc(25%); }
    </style><body><div id="invalid" class="line">AA BB</div><div id="unsupported" class="line">CC DD</div><div id="calc-percent" class="line">EE FF</div></body>"#;
    let size = Vec2::new(240.0, 130.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let style_word_spacing = |scene_id: &str| {
        compilation
            .style(
                compilation
                    .element_by_scene_id(scene_id)
                    .unwrap_or_else(|| panic!("missing element {scene_id}")),
            )
            .unwrap_or_else(|| panic!("missing style {scene_id}"))
            .word_spacing
    };
    approx(style_word_spacing("html:invalid"), 2.0);
    approx(style_word_spacing("html:unsupported"), 2.0);
    approx(style_word_spacing("html:calc-percent"), 4.0);
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::InvalidValue));
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedValue));
    assert!(!compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedProperty));

    let (scene, _) = scene_with_html("word-spacing-diagnostics", markup, size);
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
                && warning.message.contains("word-spacing")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_unsupported_value"
                && warning.message.contains("word-spacing")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered.warnings.iter().all(|warning| {
            !(warning.code == "html_unsupported_property"
                && warning.message.contains("word-spacing"))
        }),
        "{:?}",
        rendered.warnings
    );
}

#[test]
fn extreme_negative_word_spacing_uses_deterministic_half_font_space_fallback_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 20px; width: 320px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap;
        }
        #base { top: 10px; word-spacing: normal; }
        #extreme { top: 64px; word-spacing: -100px; }
    </style><body><div id="base" class="line">AA BB</div><div id="extreme" class="line">AA BB</div></body>"#;
    let size = Vec2::new(360.0, 120.0);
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
    let extreme_run = runs
        .iter()
        .copied()
        .find(|run| run.lines[0].rect.y >= 50.0)
        .expect("extreme run");
    approx(base_run.style.word_spacing, 0.0);
    approx(extreme_run.style.word_spacing, -100.0);
    let base_width = base_run.lines[0].rect.width;
    let extreme_width = extreme_run.lines[0].rect.width;
    assert!(
        extreme_width.is_finite() && extreme_width > 0.0,
        "extreme negative word spacing must keep a finite positive width: {extreme_width}"
    );
    approx(extreme_width, base_width + 5.76);

    let (scene, _) = scene_with_html("word-spacing-extreme-negative", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_word_spacing_diagnostics(&rendered);
    let frame = &rendered.frame;
    let base_ink = ink_bounds(frame, Rect::new(0.0, 6.0, 360.0, 46.0));
    let extreme_ink = ink_bounds(frame, Rect::new(0.0, 60.0, 360.0, 46.0));
    assert!(
        extreme_ink.0.abs_diff(base_ink.0) <= 2,
        "extreme negative word spacing must keep the first word fixed: {extreme_ink:?} vs {base_ink:?}"
    );
    assert!(
        extreme_ink.1 > base_ink.1 + 2,
        "half-font fallback space must be wider than the base space: {extreme_ink:?} vs {base_ink:?}"
    );
    assert_gpu_parity(&scene, frame, "word spacing extreme negative");
}
