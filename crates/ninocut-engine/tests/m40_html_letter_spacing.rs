//! M40 CSS letter-spacing v1 engine integration: computed style to native
//! `SceneTextStyle.letter_spacing` mapping, appended rendering pixel geometry
//! for positive/negative/zero spacing, forced hover/focus inheritance,
//! wrapped multi-line materialization parity, semantic export CSS/parity,
//! typed diagnostics with fallback, and CPU/GPU parity.

use std::sync::Mutex;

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
        let mut renderer = self
            .text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                    * (style.font_size * 0.6 + style.letter_spacing)),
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

fn assert_no_letter_spacing_diagnostics(rendered: &RenderedFrame) {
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
            "supported letter-spacing must not diagnose: {:?}",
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
    </style><body><div id="text">Hello</div></body>"#
    )
}

#[test]
fn default_normal_and_zero_letter_spacing_render_pixel_identically() {
    let size = Vec2::new(280.0, 100.0);
    let cpu_renderer = renderer();
    let text = Mutex::new(TextRenderer::new(font_book()));
    let variants = [
        ("plain", ""),
        ("normal", "letter-spacing: normal;"),
        ("zero-px", "letter-spacing: 0px;"),
        ("zero-neg", "letter-spacing: -0px;"),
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
        let run = run_exact(&compilation, "Hello");
        assert_eq!(run.style.letter_spacing.to_bits(), 0, "{name}");
        if baseline_pixels.is_none() {
            baseline_width = run.lines[0].rect.width;
        } else {
            approx(run.lines[0].rect.width, baseline_width);
        }
        let (scene, _) = scene_with_html(name, &markup, size);
        let rendered = render_cpu(&cpu_renderer, &scene);
        assert_no_letter_spacing_diagnostics(&rendered);
        let pixels = rendered.frame.pixels().to_vec();
        match &baseline_pixels {
            Some(baseline) => assert_eq!(
                &pixels, baseline,
                "{name}: default/normal/zero letter-spacing must render pixel-identically"
            ),
            None => baseline_pixels = Some(pixels),
        }
    }
}

#[test]
fn positive_and_negative_letter_spacing_widen_and_narrow_rendered_text_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 20px; width: 320px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: #ffffff; white-space: nowrap;
        }
        #base { top: 10px; letter-spacing: normal; }
        #positive { top: 64px; letter-spacing: 8px; }
        #negative { top: 118px; letter-spacing: -4px; }
    </style><body><div id="base" class="line">AAAA</div><div id="positive" class="line">AAAA</div><div id="negative" class="line">AAAA</div></body>"#;
    let size = Vec2::new(360.0, 170.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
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
        ("positive", positive_run, 8.0),
        ("negative", negative_run, -4.0),
    ] {
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "AAAA", "{label}");
        approx(run.style.letter_spacing, expected);
    }
    let base_width = base_run.lines[0].rect.width;
    let positive_width = positive_run.lines[0].rect.width;
    let negative_width = negative_run.lines[0].rect.width;
    assert!(
        positive_width > base_width + 20.0,
        "positive spacing must widen layout: {base_width} -> {positive_width}"
    );
    assert!(
        negative_width < base_width - 8.0,
        "negative spacing must narrow layout: {base_width} -> {negative_width}"
    );

    let (scene, _) = scene_with_html("letter-spacing-render", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_letter_spacing_diagnostics(&rendered);
    let frame = &rendered.frame;
    let base_ink = ink_bounds(frame, Rect::new(0.0, 6.0, 360.0, 46.0));
    let positive_ink = ink_bounds(frame, Rect::new(0.0, 60.0, 360.0, 46.0));
    let negative_ink = ink_bounds(frame, Rect::new(0.0, 114.0, 360.0, 46.0));
    assert!(
        positive_ink.0.abs_diff(base_ink.0) <= 2,
        "positive spacing must start at the same left edge: {positive_ink:?} vs {base_ink:?}"
    );
    assert!(
        negative_ink.0.abs_diff(base_ink.0) <= 2,
        "negative spacing must start at the same left edge: {negative_ink:?} vs {base_ink:?}"
    );
    assert!(
        positive_ink.1 > base_ink.1 + 16,
        "positive spacing must move later glyphs right: {positive_ink:?} vs {base_ink:?}"
    );
    assert!(
        base_ink.1 > negative_ink.1 + 8,
        "negative spacing must pull later glyphs left: {base_ink:?} vs {negative_ink:?}"
    );
    assert_gpu_parity(&scene, frame, "letter spacing positive/negative");
}

#[test]
fn forced_hover_and_focus_states_change_inherited_letter_spacing_pixels() {
    let markup = r#"<style>
        body { margin: 0; }
        #card {
            position: absolute; left: 20px; top: 20px; width: 260px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: nowrap; letter-spacing: normal;
        }
        #card:hover { letter-spacing: 8px; }
        #card:focus { letter-spacing: -4px; }
    </style><body><div id="card"><span id="label">AAAA</span></div></body>"#;
    let size = Vec2::new(300.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default_compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(default_compilation.diagnostics.is_empty());
    assert_eq!(
        run_exact(&default_compilation, "AAAA").style.letter_spacing.to_bits(),
        0
    );
    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered_compilation = compile_html(markup, size, &hover, &text);
    approx(run_exact(&hovered_compilation, "AAAA").style.letter_spacing, 8.0);
    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused_compilation = compile_html(markup, size, &focus, &text);
    approx(run_exact(&focused_compilation, "AAAA").style.letter_spacing, -4.0);

    let (scene, host) = scene_with_html("letter-spacing-hover", markup, size);
    let cpu_renderer = renderer();
    let default_render = render_cpu(&cpu_renderer, &scene);
    assert_no_letter_spacing_diagnostics(&default_render);
    let hovered = render_forced(&cpu_renderer, &scene, &host, hover);
    assert_no_letter_spacing_diagnostics(&hovered);
    let focused = render_forced(&cpu_renderer, &scene, &host, focus);
    assert_no_letter_spacing_diagnostics(&focused);

    let region = Rect::new(0.0, 16.0, 300.0, 40.0);
    let default_ink = ink_bounds(&default_render.frame, region);
    let hover_ink = ink_bounds(&hovered.frame, region);
    let focus_ink = ink_bounds(&focused.frame, region);
    assert!(
        hover_ink.0.abs_diff(default_ink.0) <= 2,
        "hover must keep left edge: {hover_ink:?} vs {default_ink:?}"
    );
    assert!(
        focus_ink.0.abs_diff(default_ink.0) <= 2,
        "focus must keep left edge: {focus_ink:?} vs {default_ink:?}"
    );
    assert!(
        hover_ink.1 > default_ink.1 + 12,
        "hover spacing must widen inherited text: {hover_ink:?} vs {default_ink:?}"
    );
    assert!(
        default_ink.1 > focus_ink.1 + 6,
        "focus negative spacing must narrow inherited text: {default_ink:?} vs {focus_ink:?}"
    );
}

#[test]
fn materialized_html_maps_letter_spacing_lines_and_renders_with_parity_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 80px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            letter-spacing: 3px; color: #ffffff;
        }
        #neg {
            position: absolute; left: 10px; top: 160px; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            letter-spacing: -1px; color: #ffffff; white-space: nowrap;
        }
    </style><body><div id="wrap">aaaa bbbb cccc</div><div id="neg">AAAA</div></body>"#;
    let size = Vec2::new(240.0, 220.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let wrap_run = run_containing(&compilation, "aaaa");
    assert!(
        wrap_run.lines.len() >= 2,
        "letter-spacing width must wrap the text: {:?}",
        wrap_run.lines
    );
    approx(wrap_run.style.letter_spacing, 3.0);
    let neg_run = run_exact(&compilation, "AAAA");
    assert_eq!(neg_run.lines.len(), 1);
    approx(neg_run.style.letter_spacing, -1.0);

    let wrap_box = compilation
        .layout_box(compilation.element_by_scene_id("html:wrap").expect("wrap element"))
        .expect("wrap layout box");
    let border = wrap_box.border_box();

    let (mut scene, host) = scene_with_html("letter-spacing-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "letter-spacing must materialize without warnings: {warnings:?}"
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
        approx(style.letter_spacing, 3.0);
        let box_size = match box_size {
            Some(TextBoxSize::Fixed(size)) => *size,
            other => panic!("expected fixed box size for {node_id}, got {other:?}"),
        };
        approx(box_size.x, line.rect.width.max(1.0));
        approx(box_size.y, line.rect.height.max(1.0));
        approx(node.transform.position.x, line.rect.x - border.x);
        approx(node.transform.position.y, line.rect.y - border.y);
    }
    let neg_node = scene.node(&id("html:neg:text-0")).expect("negative text node");
    let NodeKind::Text {
        content,
        style,
        box_size,
    } = &neg_node.kind
    else {
        panic!("expected text node html:neg:text-0");
    };
    assert_eq!(content, "AAAA");
    approx(style.letter_spacing, -1.0);
    let neg_box = match box_size {
        Some(TextBoxSize::Fixed(size)) => *size,
        other => panic!("expected fixed box size for html:neg:text-0, got {other:?}"),
    };
    approx(neg_box.x, neg_run.lines[0].rect.width.max(1.0));
    approx(neg_box.y, neg_run.lines[0].rect.height.max(1.0));

    let (appended_scene, _) = scene_with_html("letter-spacing-appended", markup, size);
    let cpu_renderer = renderer();
    let appended = render_cpu(&cpu_renderer, &appended_scene);
    let materialized = render_cpu(&cpu_renderer, &scene);
    assert_no_letter_spacing_diagnostics(&appended);
    assert_no_letter_spacing_diagnostics(&materialized);
    let wrap_region = Rect::new(0.0, 0.0, 140.0, 150.0);
    let neg_region = Rect::new(0.0, 150.0, 220.0, 70.0);
    for (label, region) in [("wrap", wrap_region), ("neg", neg_region)] {
        let expected = ink_bounds(&appended.frame, region);
        let actual = ink_bounds(&materialized.frame, region);
        assert_ink_bounds_close(actual, expected, 1, label);
    }
    assert_gpu_parity(&scene, &materialized.frame, "materialized letter spacing");
}

#[test]
fn html_frame_semantic_export_emits_letter_spacing_css_and_parity() {
    let markup = r#"<style>
        body { margin: 0; }
        #parent {
            position: absolute; left: 0; top: 0; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); letter-spacing: 2px;
        }
        #child { letter-spacing: -1px; }
        #plain {
            position: absolute; left: 0; top: 90px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); letter-spacing: normal;
        }
        #zero {
            position: absolute; left: 0; top: 120px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); letter-spacing: 0px;
        }
        #hover {
            position: absolute; left: 0; top: 150px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0); letter-spacing: 1px;
        }
        #hover:hover { letter-spacing: 6px; }
    </style><body><div id="parent"><div id="inherit">AAAA</div><div id="child">BBBB</div></div><div id="plain">CCCC</div><div id="zero">DDDD</div><div id="hover">EEEE</div></body>"#;
    let size = Vec2::new(260.0, 200.0);
    let (scene, host) = scene_with_html("letter-spacing-export", markup, size);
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
    assert!(html.contains("letter-spacing:2px;"), "{html}");
    assert!(html.contains("letter-spacing:-1px;"), "{html}");
    assert!(html.contains("letter-spacing:0px;"), "{html}");
    assert!(html.contains("letter-spacing:1px;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "letter-spacing-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.letter_spacing")
        .expect("html.letter_spacing feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    assert!(feature.detail.contains("flattened text lines"), "{}", feature.detail);
    assert!(feature.detail.contains("every shaped glyph advance"), "{}", feature.detail);
    assert!(feature.detail.contains("final glyph"), "{}", feature.detail);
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
    assert!(hovered.html.contains("letter-spacing:6px;"), "{}", hovered.html);
    assert!(!hovered.html.contains("letter-spacing:1px;"), "{}", hovered.html);

    let plain = r#"<style>
        body { margin: 0; }
        #a, #b { font-family: 'Noto Sans'; font-size: 20px; line-height: 28px; color: #000000; }
        #a { letter-spacing: normal; }
        #b { letter-spacing: 0px; }
    </style><body><div id="a">AAAA</div><div id="b">BBBB</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-letter-spacing-export", plain, size);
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
        plain_export.html.matches("letter-spacing:0px;").count() >= 2,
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
                .all(|feature| feature.feature != "html.letter_spacing")),
        "zero/normal letter-spacing must not claim an approximate letter-spacing feature"
    );
}

#[test]
fn invalid_and_unsupported_letter_spacing_warn_typed_and_keep_fallback_style() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 10px; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: #ffffff; white-space: nowrap;
        }
        #invalid { top: 10px; letter-spacing: 2px; letter-spacing: 10%; }
        #unsupported { top: 50px; letter-spacing: 2px; letter-spacing: auto; }
        #calc-percent { top: 90px; letter-spacing: 4px; letter-spacing: calc(25%); }
    </style><body><div id="invalid" class="line">AAAA</div><div id="unsupported" class="line">BBBB</div><div id="calc-percent" class="line">CCCC</div></body>"#;
    let size = Vec2::new(240.0, 130.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let style_letter_spacing = |scene_id: &str| {
        compilation
            .style(
                compilation
                    .element_by_scene_id(scene_id)
                    .unwrap_or_else(|| panic!("missing element {scene_id}")),
            )
            .unwrap_or_else(|| panic!("missing style {scene_id}"))
            .letter_spacing
    };
    approx(style_letter_spacing("html:invalid"), 2.0);
    approx(style_letter_spacing("html:unsupported"), 2.0);
    approx(style_letter_spacing("html:calc-percent"), 4.0);
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::InvalidValue));
    assert!(compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedValue));
    assert!(!compilation
        .diagnostics
        .contains_code(ninocut_html::DiagnosticCode::UnsupportedProperty));

    let (scene, _) = scene_with_html("letter-spacing-diagnostics", markup, size);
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
                && warning.message.contains("letter-spacing")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered
            .warnings
            .iter()
            .any(|warning| warning.code == "html_unsupported_value"
                && warning.message.contains("letter-spacing")),
        "{:?}",
        rendered.warnings
    );
    assert!(
        rendered.warnings.iter().all(|warning| {
            !(warning.code == "html_unsupported_property"
                && warning.message.contains("letter-spacing"))
        }),
        "{:?}",
        rendered.warnings
    );
}

#[test]
fn space_width_fallback_uses_unfloored_html_measurer_width() {
    let font_size = 24.0;
    let mut renderer = TextRenderer::new(font_book());
    let mut base_native = CrateTextStyle::new("Noto Sans", font_size);
    base_native.line_height = 32.0 / font_size;
    let base_space = renderer
        .layout(" ", &base_native)
        .expect("base space layout")
        .width;
    let letter_spacing = -(base_space + 1.0);
    let mut native = CrateTextStyle::new("Noto Sans", font_size);
    native.line_height = 32.0 / font_size;
    native.letter_spacing = letter_spacing;
    let space_width = renderer
        .layout(" ", &native)
        .expect("collapsed space layout")
        .width;
    assert_eq!(space_width, 0.0);
    let word_width = renderer
        .layout("WW", &native)
        .expect("word layout")
        .width;
    assert!(word_width > 0.0);
    let fallback_space = font_size * 0.5;
    let container_width = 2.0 * word_width + 0.5 * (1.0 + fallback_space);
    let markup = format!(
        r#"<style>
            body {{ margin: 0; }}
            #target {{
                position: absolute; left: 10px; top: 10px;
                width: {container_width:.6}px;
                font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
                color: #ffffff; white-space: normal;
                letter-spacing: {letter_spacing:.6}px;
            }}
        </style><body><div id="target">WW WW</div></body>"#
    );
    let size = Vec2::new(300.0, 120.0);
    let (mut scene, host) = scene_with_html("letter-spacing-space-fallback", &markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, _) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(scene.node(&id("html:target:text-0")).is_some());
    assert!(
        scene.node(&id("html:target:text-1")).is_some(),
        "fallback space width must force a second line: {created:?}"
    );
    assert_eq!(
        created
            .iter()
            .filter(|created_id| created_id.as_str().contains(":text-"))
            .count(),
        2
    );
}
