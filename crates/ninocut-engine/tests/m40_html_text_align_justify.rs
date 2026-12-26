//! M40 CSS text-align: justify v1 engine integration: layout geometry to
//! appended CPU/GPU rendering pixel geometry for soft-wrapped non-final lines,
//! last-line/hard-break/preserved-newline/preserved-whitespace exclusions,
//! text-indent, inline runs, letter/word-spacing, decorated lines, forced
//! hover/focus states, materialization warnings and baked line placement,
//! default/single-line parity, and semantic frame export CSS/parity.

use std::sync::{Mutex, MutexGuard};

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{BoxKind, TextMeasurer, TextMetrics};
use ninocut_html::style::TextStyle as HtmlTextStyle;
use ninocut_html::{Compilation, CompileOptions, Size, TextAlign as HtmlTextAlign};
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
                    width: layout.width,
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
                        + spaces as f32 * effective_word_spacing),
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

fn compile_plain(markup: &str, size: Vec2, text: &Mutex<TextRenderer>) -> Compilation {
    compile_html(markup, size, &ForcedStates::new(), text)
}

fn text_runs(compilation: &Compilation) -> Vec<&ninocut_html::layout::TextRun> {
    compilation
        .layout
        .iter()
        .filter(|(_, layout_box)| layout_box.kind == BoxKind::Text)
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect()
}

fn first_text_run<'a>(compilation: &'a Compilation) -> &'a ninocut_html::layout::TextRun {
    text_runs(compilation)
        .into_iter()
        .find(|run| !run.text.trim().is_empty())
        .expect("missing non-empty text run")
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

fn trimmed_run<'a>(
    compilation: &'a Compilation,
    text: &str,
) -> &'a ninocut_html::layout::TextRun {
    text_runs(compilation)
        .into_iter()
        .find(|run| run.text.trim() == text)
        .unwrap_or_else(|| panic!("missing trimmed text run {text:?}"))
}

fn line_texts(run: &ninocut_html::layout::TextRun) -> Vec<&str> {
    run.lines.iter().map(|line| line.text.as_str()).collect()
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

fn assert_no_justify_diagnostics(rendered: &RenderedFrame) {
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
            "supported text-align: justify must not diagnose: {:?}",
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

fn diff_bounds(frame_a: &Frame, frame_b: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    assert_eq!(frame_a.width(), frame_b.width());
    assert_eq!(frame_a.height(), frame_b.height());
    let x0 = region.x.floor().max(0.0) as u32;
    let y0 = region.y.floor().max(0.0) as u32;
    let x1 = ((region.x + region.width).ceil().max(0.0) as u32).min(frame_a.width());
    let y1 = ((region.y + region.height).ceil().max(0.0) as u32).min(frame_a.height());
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let a = frame_a.pixel(x, y).expect("pixel inside frame");
            let b = frame_b.pixel(x, y).expect("pixel inside frame");
            if a != b {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(
        min_x != u32::MAX,
        "expected visible pixel differences inside {region:?}"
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

fn line_region(line: &ninocut_html::layout::TextLine, frame_width: f32) -> Rect {
    Rect::new(
        0.0,
        (line.rect.y - 2.0).max(0.0),
        frame_width,
        line.rect.height + 4.0,
    )
}

fn preserved_markup(white_space: &str, width: f32, text: &str, align: &str) -> String {
    format!(
        r#"<style>
        body {{ margin: 0; }}
        #box {{
            position: absolute; left: 20px; top: 20px; width: {width}px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; white-space: {white_space}; text-align: {align};
        }}
    </style><body><div id="box">{text}</div></body>"#
    )
}

fn single_line_markup(declaration: &str) -> String {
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
fn justify_expands_soft_wrapped_non_final_lines_cpu_gpu() {
    let size = Vec2::new(260.0, 120.0);
    let left_markup = r#"<style>
        body { margin: 0; }
        #text {
            position: absolute; left: 20px; top: 20px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: left;
        }
    </style><body><div id="text">Hello world again</div></body>"#;
    let justify_markup = left_markup.replace("text-align: left", "text-align: justify");
    let text = Mutex::new(TextRenderer::new(font_book()));
    let left = compile_plain(left_markup, size, &text);
    let justify = compile_plain(&justify_markup, size, &text);
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    assert!(
        justify.diagnostics.is_empty(),
        "{:?}",
        justify.diagnostics.as_slice()
    );
    let left_run = run_containing(&left, "Hello");
    let justify_run = run_containing(&justify, "Hello");
    assert_eq!(line_texts(left_run), ["Hello world", "again"]);
    assert_eq!(line_texts(justify_run), line_texts(left_run));
    assert_eq!(justify_run.style.text_align, HtmlTextAlign::Justify);
    let left_box = element_box(&left, "html:text");
    let justify_box = element_box(&justify, "html:text");
    let natural = left_run.lines[0].rect.width;
    assert!(
        natural > 80.0 && natural < 145.0,
        "expected a fitting but non-full first line: {natural}"
    );
    approx(left_run.lines[0].justify_extra_space, 0.0);
    approx(justify_run.lines[0].justify_extra_space, 160.0 - natural);
    assert!(justify_run.lines[0].justify_extra_space > 5.0);
    approx(
        justify_run.lines[0].rect.x - justify_box.content.x,
        left_run.lines[0].rect.x - left_box.content.x,
    );
    approx(justify_run.lines[0].rect.width, 160.0);
    approx(justify_run.lines[1].justify_extra_space, 0.0);
    approx(justify_run.lines[1].rect.width, left_run.lines[1].rect.width);
    approx(
        justify_run.lines[1].rect.x - justify_box.content.x,
        left_run.lines[1].rect.x - left_box.content.x,
    );

    let (left_scene, _) = scene_with_html("justify-left", left_markup, size);
    let (justify_scene, _) = scene_with_html("justify-render", &justify_markup, size);
    let cpu_renderer = renderer();
    let left_rendered = render_cpu(&cpu_renderer, &left_scene);
    let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
    assert_no_justify_diagnostics(&left_rendered);
    assert_no_justify_diagnostics(&justify_rendered);
    let left_line0 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_run.lines[0], size.x),
    );
    let left_line1 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_run.lines[1], size.x),
    );
    let justify_line0 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_run.lines[0], size.x),
    );
    let justify_line1 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_run.lines[1], size.x),
    );
    assert!(
        justify_line0.0.abs_diff(left_line0.0) <= 2,
        "justification must keep the first word fixed: {justify_line0:?} vs {left_line0:?}"
    );
    assert!(
        justify_line0.1 > left_line0.1 + 10,
        "justification must move later words and line end right: {justify_line0:?} vs {left_line0:?}"
    );
    assert!(
        justify_line0.1 > justify_line1.1 + 30,
        "the final line must not be stretched: {justify_line0:?} vs {justify_line1:?}"
    );
    assert_ink_bounds_close(justify_line1, left_line1, 1, "justify final line");
    assert_gpu_parity(
        &justify_scene,
        &justify_rendered.frame,
        "justify soft-wrapped line",
    );
}

#[test]
fn justify_hard_breaks_and_preserved_newlines_stay_left_cpu_gpu() {
    let size = Vec2::new(280.0, 240.0);
    let justify_markup = r#"<style>
        body { margin: 0; }
        .box {
            position: absolute; left: 20px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: justify;
        }
        #br { top: 10px; width: 84px; }
        #preline { top: 130px; width: 110px; white-space: pre-line; }
    </style><body><div id="br" class="box">AA BB<br>CC DD EE</div><div id="preline" class="box">AA BB
CC DD WWWWWW</div></body>"#;
    let left_markup = justify_markup.replace("text-align: justify", "text-align: left");
    let text = Mutex::new(TextRenderer::new(font_book()));

    let mut compilations = Vec::new();
    for (label, markup) in [("left", left_markup.as_str()), ("justify", justify_markup)] {
        let compilation = compile_plain(markup, size, &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{label}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let br_before = run_exact(&compilation, "AA BB");
        let br_after = run_containing(&compilation, "CC DD EE");
        let preline = run_containing(&compilation, "WWWWWW");
        assert_eq!(line_texts(br_before), ["AA BB"], "{label}");
        assert_eq!(line_texts(br_after), ["CC DD", "EE"], "{label}");
        assert_eq!(line_texts(preline), ["AA BB", "CC DD", "WWWWWW"], "{label}");
        let br_box = element_box(&compilation, "html:br");
        let preline_box = element_box(&compilation, "html:preline");
        assert_eq!(br_before.lines.len(), 1, "{label}");
        assert_eq!(preline.lines.len(), 3, "{label}");
        approx(br_before.lines[0].justify_extra_space, 0.0);
        approx(br_before.lines[0].rect.x - br_box.content.x, 0.0);
        assert!(br_before.lines[0].rect.width < 80.0, "{label}");
        approx(preline.lines[0].justify_extra_space, 0.0);
        approx(preline.lines[0].rect.x - preline_box.content.x, 0.0);
        assert!(preline.lines[0].rect.width < 106.0, "{label}");
        approx(preline.lines[2].justify_extra_space, 0.0);
        if label == "left" {
            approx(br_after.lines[0].justify_extra_space, 0.0);
            assert!(br_after.lines[0].rect.width < 80.0, "{label}");
            approx(preline.lines[1].justify_extra_space, 0.0);
            assert!(preline.lines[1].rect.width < 106.0, "{label}");
        } else {
            approx(br_after.lines[0].rect.width, 84.0);
            assert!(br_after.lines[0].justify_extra_space > 5.0);
            approx(preline.lines[1].rect.width, 110.0);
            assert!(preline.lines[1].justify_extra_space > 5.0);
        }
        approx(br_after.lines[1].justify_extra_space, 0.0);
        compilations.push(compilation);
    }

    let left = &compilations[0];
    let justify = &compilations[1];
    let left_br_before = run_exact(left, "AA BB");
    let left_br_after = run_containing(left, "CC DD EE");
    let left_preline = run_containing(left, "WWWWWW");
    let justify_br_before = run_exact(justify, "AA BB");
    let justify_br_after = run_containing(justify, "CC DD EE");
    let justify_preline = run_containing(justify, "WWWWWW");
    for (left_run, justify_run) in [
        (left_br_before, justify_br_before),
        (left_br_after, justify_br_after),
        (left_preline, justify_preline),
    ] {
        assert_eq!(line_texts(left_run), line_texts(justify_run));
    }

    let (left_scene, _) = scene_with_html("justify-exclusions-left", &left_markup, size);
    let (justify_scene, _) = scene_with_html("justify-exclusions", &justify_markup, size);
    let cpu_renderer = renderer();
    let left_rendered = render_cpu(&cpu_renderer, &left_scene);
    let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
    assert_no_justify_diagnostics(&left_rendered);
    assert_no_justify_diagnostics(&justify_rendered);

    for (label, left_line, justify_line, expect_expanded) in [
        (
            "br hard-break line",
            &left_br_before.lines[0],
            &justify_br_before.lines[0],
            false,
        ),
        (
            "br soft-wrapped line",
            &left_br_after.lines[0],
            &justify_br_after.lines[0],
            true,
        ),
        (
            "br final line",
            &left_br_after.lines[1],
            &justify_br_after.lines[1],
            false,
        ),
        (
            "pre-line preserved-newline line",
            &left_preline.lines[0],
            &justify_preline.lines[0],
            false,
        ),
        (
            "pre-line soft-wrapped line",
            &left_preline.lines[1],
            &justify_preline.lines[1],
            true,
        ),
        (
            "pre-line final line",
            &left_preline.lines[2],
            &justify_preline.lines[2],
            false,
        ),
    ] {
        let left_ink = ink_bounds(&left_rendered.frame, line_region(left_line, size.x));
        let justify_ink = ink_bounds(&justify_rendered.frame, line_region(justify_line, size.x));
        if expect_expanded {
            assert!(
                justify_ink.0.abs_diff(left_ink.0) <= 2,
                "{label}: first word must stay fixed: {justify_ink:?} vs {left_ink:?}"
            );
            assert!(
                justify_ink.1 > left_ink.1 + 5,
                "{label}: justified line must extend right: {justify_ink:?} vs {left_ink:?}"
            );
        } else {
            assert_ink_bounds_close(justify_ink, left_ink, 1, label);
        }
    }
    assert_gpu_parity(
        &justify_scene,
        &justify_rendered.frame,
        "justify hard-break/newline exclusions",
    );
}

#[test]
fn justify_preserved_whitespace_and_tabs_match_left_layout_and_pixels() {
    let size = Vec2::new(300.0, 140.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let cpu_renderer = renderer();
    let cases = [
        ("pre-wrap", "pre-wrap", 160.0, "Hello world again"),
        ("break-spaces", "break-spaces", 160.0, "Hello world again"),
        ("pre", "pre", 160.0, "Hello world\nagain"),
        ("pre-wrap-tab", "pre-wrap", 130.0, "AA\tBB CC DD"),
    ];
    for (label, white_space, width, content) in cases {
        let left_markup = preserved_markup(white_space, width, content, "left");
        let justify_markup = preserved_markup(white_space, width, content, "justify");
        let left = compile_plain(&left_markup, size, &text);
        let justify = compile_plain(&justify_markup, size, &text);
        assert!(
            left.diagnostics.is_empty(),
            "{label}: {:?}",
            left.diagnostics.as_slice()
        );
        assert!(
            justify.diagnostics.is_empty(),
            "{label}: {:?}",
            justify.diagnostics.as_slice()
        );
        let left_run = first_text_run(&left);
        let justify_run = first_text_run(&justify);
        let left_box = element_box(&left, "html:box");
        let justify_box = element_box(&justify, "html:box");
        assert_eq!(
            line_texts(justify_run),
            line_texts(left_run),
            "{label}: preserved whitespace must not change wrapping"
        );
        assert_eq!(justify_run.lines.len(), left_run.lines.len(), "{label}");
        match label {
            "pre-wrap" | "break-spaces" => {
                assert!(
                    justify_run.lines.len() >= 2,
                    "{label}: fixture must soft-wrap: {:?}",
                    justify_run.lines
                );
                assert!(
                    justify_run.lines[0].rect.width < width - 5.0,
                    "{label}: fixture must have leftover width on line 0"
                );
            }
            "pre" => {
                assert_eq!(line_texts(justify_run), ["Hello world", "again"], "{label}");
            }
            "pre-wrap-tab" => {
                assert!(
                    justify_run
                        .lines
                        .iter()
                        .any(|line| !line.tab_generated_space_offsets.is_empty()),
                    "{label}: tab must record generated space offsets: {:?}",
                    justify_run.lines
                );
            }
            _ => unreachable!(),
        }
        for (index, (left_line, justify_line)) in left_run
            .lines
            .iter()
            .zip(&justify_run.lines)
            .enumerate()
        {
            approx(left_line.justify_extra_space, 0.0);
            approx(justify_line.justify_extra_space, 0.0);
            approx(justify_line.rect.width, left_line.rect.width);
            approx(
                justify_line.rect.x - justify_box.content.x,
                left_line.rect.x - left_box.content.x,
            );
            assert!(
                justify_line.rect.width <= width + 0.05,
                "{label} line {index}: preserved whitespace must not exceed container width"
            );
        }

        let left_name = format!("justify-preserved-left-{label}");
        let justify_name = format!("justify-preserved-{label}");
        let (left_scene, _) = scene_with_html(&left_name, &left_markup, size);
        let (justify_scene, _) = scene_with_html(&justify_name, &justify_markup, size);
        let left_rendered = render_cpu(&cpu_renderer, &left_scene);
        let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
        assert_no_justify_diagnostics(&left_rendered);
        assert_no_justify_diagnostics(&justify_rendered);
        assert_eq!(
            justify_rendered.frame.pixels(),
            left_rendered.frame.pixels(),
            "{label}: preserved whitespace and tabs must render pixel-identically to left"
        );
        if label == "break-spaces" {
            assert_gpu_parity(
                &justify_scene,
                &justify_rendered.frame,
                "justify preserved whitespace",
            );
        }
    }
}

#[test]
fn justify_uses_reduced_indent_first_line_and_full_later_lines_cpu_gpu() {
    let size = Vec2::new(280.0, 150.0);
    let left_markup = r#"<style>
        body { margin: 0; }
        #indent {
            position: absolute; left: 20px; top: 10px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: left; text-indent: 20px;
        }
    </style><body><div id="indent">Hello world again more WWWWWW</div></body>"#;
    let justify_markup = left_markup.replace("text-align: left", "text-align: justify");
    let text = Mutex::new(TextRenderer::new(font_book()));
    let left = compile_plain(left_markup, size, &text);
    let justify = compile_plain(&justify_markup, size, &text);
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    assert!(
        justify.diagnostics.is_empty(),
        "{:?}",
        justify.diagnostics.as_slice()
    );
    let left_run = run_containing(&left, "Hello");
    let justify_run = run_containing(&justify, "Hello");
    assert_eq!(
        line_texts(justify_run),
        ["Hello world", "again more", "WWWWWW"]
    );
    assert_eq!(line_texts(justify_run), line_texts(left_run));
    let left_box = element_box(&left, "html:indent");
    let justify_box = element_box(&justify, "html:indent");
    approx(justify_run.style.text_indent, 20.0);
    // First line has 160 - 20 = 140 available; later lines use the full 160.
    approx(justify_run.lines[0].rect.x - justify_box.content.x, 20.0);
    approx(
        justify_run.lines[0].rect.x - justify_box.content.x,
        left_run.lines[0].rect.x - left_box.content.x,
    );
    approx(justify_run.lines[0].rect.width, 140.0);
    approx(
        justify_run.lines[0].justify_extra_space,
        140.0 - left_run.lines[0].rect.width,
    );
    assert!(justify_run.lines[0].justify_extra_space > 5.0);
    approx(justify_run.lines[1].rect.x - justify_box.content.x, 0.0);
    approx(justify_run.lines[1].rect.width, 160.0);
    approx(
        justify_run.lines[1].justify_extra_space,
        160.0 - left_run.lines[1].rect.width,
    );
    assert!(
        justify_run.lines[1].justify_extra_space > justify_run.lines[0].justify_extra_space + 5.0,
        "later line must expand across the full width: {:?}",
        justify_run.lines
    );
    approx(justify_run.lines[2].justify_extra_space, 0.0);
    approx(justify_run.lines[2].rect.width, left_run.lines[2].rect.width);

    let (left_scene, _) = scene_with_html("justify-indent-left", left_markup, size);
    let (justify_scene, _) = scene_with_html("justify-indent", &justify_markup, size);
    let cpu_renderer = renderer();
    let left_rendered = render_cpu(&cpu_renderer, &left_scene);
    let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
    assert_no_justify_diagnostics(&left_rendered);
    assert_no_justify_diagnostics(&justify_rendered);
    for (index, expect_expanded) in [(0usize, true), (1, true), (2, false)] {
        let left_ink = ink_bounds(
            &left_rendered.frame,
            line_region(&left_run.lines[index], size.x),
        );
        let justify_ink = ink_bounds(
            &justify_rendered.frame,
            line_region(&justify_run.lines[index], size.x),
        );
        if expect_expanded {
            assert!(
                justify_ink.0.abs_diff(left_ink.0) <= 2,
                "line {index}: justification must keep the line start fixed: {justify_ink:?} vs {left_ink:?}"
            );
            assert!(
                justify_ink.1 > left_ink.1 + 5,
                "line {index}: justified line must extend right: {justify_ink:?} vs {left_ink:?}"
            );
        } else {
            assert_ink_bounds_close(justify_ink, left_ink, 1, "indent final line");
        }
    }
    assert_gpu_parity(
        &justify_scene,
        &justify_rendered.frame,
        "justify text-indent",
    );
}

#[test]
fn justify_combines_with_letter_and_word_spacing_cpu_gpu() {
    let size = Vec2::new(260.0, 120.0);
    let left_markup = r#"<style>
        body { margin: 0; }
        #combo {
            position: absolute; left: 20px; top: 20px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: left;
            letter-spacing: 1px; word-spacing: 6px;
        }
    </style><body><div id="combo">Hello world again</div></body>"#;
    let justify_markup = left_markup.replace("text-align: left", "text-align: justify");
    let text = Mutex::new(TextRenderer::new(font_book()));
    let left = compile_plain(left_markup, size, &text);
    let justify = compile_plain(&justify_markup, size, &text);
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    assert!(
        justify.diagnostics.is_empty(),
        "{:?}",
        justify.diagnostics.as_slice()
    );
    let left_run = run_containing(&left, "Hello");
    let justify_run = run_containing(&justify, "Hello");
    assert_eq!(line_texts(justify_run), ["Hello world", "again"]);
    assert_eq!(line_texts(justify_run), line_texts(left_run));
    approx(justify_run.style.letter_spacing, 1.0);
    approx(justify_run.style.word_spacing, 6.0);
    approx(left_run.lines[0].justify_extra_space, 0.0);
    approx(
        justify_run.lines[0].justify_extra_space,
        160.0 - left_run.lines[0].rect.width,
    );
    assert!(justify_run.lines[0].justify_extra_space > 3.0);
    approx(justify_run.lines[0].rect.width, 160.0);
    approx(justify_run.lines[1].justify_extra_space, 0.0);

    let (left_scene, _) = scene_with_html("justify-spacing-left", left_markup, size);
    let (justify_scene, _) = scene_with_html("justify-spacing", &justify_markup, size);
    let cpu_renderer = renderer();
    let left_rendered = render_cpu(&cpu_renderer, &left_scene);
    let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
    assert_no_justify_diagnostics(&left_rendered);
    assert_no_justify_diagnostics(&justify_rendered);
    let left_line0 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_run.lines[0], size.x),
    );
    let justify_line0 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_run.lines[0], size.x),
    );
    let left_line1 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_run.lines[1], size.x),
    );
    let justify_line1 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_run.lines[1], size.x),
    );
    assert!(
        justify_line0.0.abs_diff(left_line0.0) <= 2,
        "spacing plus justification must keep the first word fixed: {justify_line0:?} vs {left_line0:?}"
    );
    assert!(
        justify_line0.1 > left_line0.1 + 4,
        "justification must add to letter/word spacing expansion: {justify_line0:?} vs {left_line0:?}"
    );
    assert!(
        left_line0.1 > justify_line1.1 + 5,
        "spaced wrapped line must remain wider than the final line: {left_line0:?} {justify_line0:?} {justify_line1:?}"
    );
    assert_ink_bounds_close(justify_line1, left_line1, 1, "spacing final line");
    assert_gpu_parity(
        &justify_scene,
        &justify_rendered.frame,
        "justify letter/word spacing",
    );
}

#[test]
fn justify_inline_runs_shift_next_fragment_and_render_cpu_gpu() {
    let size = Vec2::new(260.0, 120.0);
    let left_markup = r#"<style>
        body { margin: 0; }
        #runs {
            position: absolute; left: 20px; top: 20px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: left;
        }
    </style><body><div id="runs">Hello <span id="inner">world again</span></div></body>"#;
    let justify_markup = left_markup.replace("text-align: left", "text-align: justify");
    let text = Mutex::new(TextRenderer::new(font_book()));
    let left = compile_plain(left_markup, size, &text);
    let justify = compile_plain(&justify_markup, size, &text);
    assert!(left.diagnostics.is_empty(), "{:?}", left.diagnostics.as_slice());
    assert!(
        justify.diagnostics.is_empty(),
        "{:?}",
        justify.diagnostics.as_slice()
    );
    let left_parent = trimmed_run(&left, "Hello");
    let left_inner = trimmed_run(&left, "world again");
    let justify_parent = trimmed_run(&justify, "Hello");
    let justify_inner = trimmed_run(&justify, "world again");
    assert_eq!(line_texts(left_parent), ["Hello"]);
    assert_eq!(line_texts(justify_parent), ["Hello"]);
    assert_eq!(line_texts(left_inner), ["world", "again"]);
    assert_eq!(line_texts(justify_inner), ["world", "again"]);
    let left_box = element_box(&left, "html:runs");
    let justify_box = element_box(&justify, "html:runs");
    approx(justify_parent.lines[0].justify_extra_space, 0.0);
    approx(
        justify_parent.lines[0].rect.x - justify_box.content.x,
        0.0,
    );
    approx(
        justify_parent.lines[0].rect.width,
        left_parent.lines[0].rect.width,
    );
    // The cross-owner separator before the span shifts the first inner
    // fragment to the expanded line end minus its own width without adding
    // an internal word gap to that fragment.
    approx(justify_inner.lines[0].justify_extra_space, 0.0);
    approx(
        justify_inner.lines[0].rect.width,
        left_inner.lines[0].rect.width,
    );
    let left_inner_shift = left_inner.lines[0].rect.x - left_box.content.x;
    let justify_inner_shift = justify_inner.lines[0].rect.x - justify_box.content.x;
    assert!(
        justify_inner_shift > left_inner_shift + 10.0,
        "expanded cross-owner gap must shift the nested fragment: {justify_inner_shift} vs {left_inner_shift}"
    );
    approx(
        justify_inner_shift,
        160.0 - left_inner.lines[0].rect.width,
    );
    approx(justify_inner.lines[1].justify_extra_space, 0.0);
    approx(justify_inner.lines[1].rect.x - justify_box.content.x, 0.0);
    approx(
        justify_inner.lines[1].rect.width,
        left_inner.lines[1].rect.width,
    );

    let (left_scene, _) = scene_with_html("justify-runs-left", left_markup, size);
    let (justify_scene, _) = scene_with_html("justify-runs", &justify_markup, size);
    let cpu_renderer = renderer();
    let left_rendered = render_cpu(&cpu_renderer, &left_scene);
    let justify_rendered = render_cpu(&cpu_renderer, &justify_scene);
    assert_no_justify_diagnostics(&left_rendered);
    assert_no_justify_diagnostics(&justify_rendered);
    let left_line0 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_inner.lines[0], size.x),
    );
    let justify_line0 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_inner.lines[0], size.x),
    );
    let left_line1 = ink_bounds(
        &left_rendered.frame,
        line_region(&left_inner.lines[1], size.x),
    );
    let justify_line1 = ink_bounds(
        &justify_rendered.frame,
        line_region(&justify_inner.lines[1], size.x),
    );
    assert!(
        justify_line0.0.abs_diff(left_line0.0) <= 2,
        "inline first word must stay fixed: {justify_line0:?} vs {left_line0:?}"
    );
    assert!(
        justify_line0.1 > left_line0.1 + 10,
        "inline later fragment must shift right with justification: {justify_line0:?} vs {left_line0:?}"
    );
    assert_ink_bounds_close(justify_line1, left_line1, 1, "inline final line");
    assert_gpu_parity(
        &justify_scene,
        &justify_rendered.frame,
        "justify inline runs",
    );
}

#[test]
fn justify_propagates_text_decoration_across_expanded_line_cpu_gpu() {
    let size = Vec2::new(260.0, 120.0);
    let markup_for = |align: &str, decoration: &str| {
        format!(
            r#"<style>
        body {{ margin: 0; }}
        #deco {{
            position: absolute; left: 20px; top: 20px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: {align}; {decoration}
        }}
    </style><body><div id="deco">Hello world again</div></body>"#
        )
    };
    let left_plain = markup_for("left", "");
    let left_underlined = markup_for("left", "text-decoration: underline;");
    let justify_plain = markup_for("justify", "");
    let justify_underlined = markup_for("justify", "text-decoration: underline;");
    let text = Mutex::new(TextRenderer::new(font_book()));
    let left_compilation = compile_plain(&left_underlined, size, &text);
    let justify_compilation = compile_plain(&justify_underlined, size, &text);
    assert!(left_compilation.diagnostics.is_empty());
    assert!(justify_compilation.diagnostics.is_empty());
    let justify_run = run_containing(&justify_compilation, "Hello");
    assert_eq!(line_texts(justify_run), ["Hello world", "again"]);
    assert!(justify_run.lines[0].justify_extra_space > 3.0);
    approx(justify_run.lines[1].justify_extra_space, 0.0);

    let cpu_renderer = renderer();
    let render = |name: &str, markup: &str| {
        let (scene, _) = scene_with_html(name, markup, size);
        let rendered = render_cpu(&cpu_renderer, &scene);
        assert_no_justify_diagnostics(&rendered);
        (scene, rendered)
    };
    let (_, left_plain_rendered) = render("justify-deco-left-plain", &left_plain);
    let (_, left_underlined_rendered) = render("justify-deco-left", &left_underlined);
    let (_, justify_plain_rendered) = render("justify-deco-plain", &justify_plain);
    let (justify_scene, justify_underlined_rendered) =
        render("justify-deco", &justify_underlined);

    let left_region0 = line_region(&justify_run.lines[0], size.x);
    let left_region1 = line_region(&justify_run.lines[1], size.x);
    let justify_diff0 = diff_bounds(
        &justify_underlined_rendered.frame,
        &justify_plain_rendered.frame,
        left_region0,
    );
    let left_diff0 = diff_bounds(
        &left_underlined_rendered.frame,
        &left_plain_rendered.frame,
        left_region0,
    );
    assert!(
        justify_diff0.0.abs_diff(left_diff0.0) <= 2,
        "underline must start at the justified line start: {justify_diff0:?} vs {left_diff0:?}"
    );
    assert!(
        justify_diff0.1 > left_diff0.1 + 8,
        "underline must span the expanded justified line: {justify_diff0:?} vs {left_diff0:?}"
    );
    let justify_diff1 = diff_bounds(
        &justify_underlined_rendered.frame,
        &justify_plain_rendered.frame,
        left_region1,
    );
    let left_diff1 = diff_bounds(
        &left_underlined_rendered.frame,
        &left_plain_rendered.frame,
        left_region1,
    );
    assert_ink_bounds_close(justify_diff1, left_diff1, 1, "underline final line");
    assert_gpu_parity(
        &justify_scene,
        &justify_underlined_rendered.frame,
        "justify underline",
    );
}

#[test]
fn forced_states_toggle_justification_layout_and_pixels() {
    let size = Vec2::new(260.0, 120.0);
    let markup = r#"<style>
        body { margin: 0; }
        #card {
            position: absolute; left: 20px; top: 20px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: left;
        }
        #card:hover { text-align: justify; }
        #card:focus { text-align: right; }
    </style><body><div id="card">Hello world again</div></body>"#;
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default = compile_plain(markup, size, &text);
    assert!(default.diagnostics.is_empty());
    let default_run = run_containing(&default, "Hello");
    assert_eq!(default_run.style.text_align, HtmlTextAlign::Left);
    assert_eq!(line_texts(default_run), ["Hello world", "again"]);
    approx(default_run.lines[0].justify_extra_space, 0.0);
    let natural = default_run.lines[0].rect.width;

    let mut hover_state = ForcedStates::new();
    hover_state.insert_state("card", InteractionState::Hover);
    let hovered = compile_html(markup, size, &hover_state, &text);
    assert!(hovered.diagnostics.is_empty());
    let hover_run = run_containing(&hovered, "Hello");
    assert_eq!(hover_run.style.text_align, HtmlTextAlign::Justify);
    assert_eq!(line_texts(hover_run), line_texts(default_run));
    approx(hover_run.lines[0].rect.width, 160.0);
    approx(hover_run.lines[0].justify_extra_space, 160.0 - natural);
    assert!(hover_run.lines[0].justify_extra_space > 5.0);
    approx(hover_run.lines[1].justify_extra_space, 0.0);

    let mut focus_state = ForcedStates::new();
    focus_state.insert_state("card", InteractionState::Focus);
    let focused = compile_html(markup, size, &focus_state, &text);
    assert!(focused.diagnostics.is_empty());
    let focus_run = run_containing(&focused, "Hello");
    assert_eq!(focus_run.style.text_align, HtmlTextAlign::Right);
    assert_eq!(line_texts(focus_run), line_texts(default_run));
    let focus_box = element_box(&focused, "html:card");
    for line in &focus_run.lines {
        approx(line.justify_extra_space, 0.0);
    }
    approx(
        focus_run.lines[0].rect.x - focus_box.content.x,
        160.0 - natural,
    );
    approx(
        focus_run.lines[1].rect.x - focus_box.content.x,
        160.0 - focus_run.lines[1].rect.width,
    );

    let (scene, host) = scene_with_html("justify-forced", markup, size);
    let cpu_renderer = renderer();
    let default_rendered = render_cpu(&cpu_renderer, &scene);
    let hovered_rendered = render_forced(&cpu_renderer, &scene, &host, hover_state);
    let focused_rendered = render_forced(&cpu_renderer, &scene, &host, focus_state);
    assert_no_justify_diagnostics(&default_rendered);
    assert_no_justify_diagnostics(&hovered_rendered);
    assert_no_justify_diagnostics(&focused_rendered);
    let region0 = line_region(&default_run.lines[0], size.x);
    let region1 = line_region(&default_run.lines[1], size.x);
    let default_line0 = ink_bounds(&default_rendered.frame, region0);
    let hover_line0 = ink_bounds(&hovered_rendered.frame, region0);
    let focus_line0 = ink_bounds(&focused_rendered.frame, region0);
    let default_line1 = ink_bounds(&default_rendered.frame, region1);
    let hover_line1 = ink_bounds(&hovered_rendered.frame, region1);
    let focus_line1 = ink_bounds(&focused_rendered.frame, region1);
    assert!(
        hover_line0.0.abs_diff(default_line0.0) <= 2,
        "hover justification must keep the first word fixed: {hover_line0:?} vs {default_line0:?}"
    );
    assert!(
        hover_line0.1 > default_line0.1 + 10,
        "hover justification must extend the line right: {hover_line0:?} vs {default_line0:?}"
    );
    assert_ink_bounds_close(hover_line1, default_line1, 1, "forced justify final line");
    assert!(
        focus_line0.0 > default_line0.0 + 10,
        "focus right alignment must shift the first line right: {focus_line0:?} vs {default_line0:?}"
    );
    assert!(
        focus_line0.1 > default_line0.1 + 10,
        "focus right alignment must extend to the right edge: {focus_line0:?} vs {default_line0:?}"
    );
    assert!(
        focus_line1.0 > default_line1.0 + 20,
        "focus right alignment must shift the final line right: {focus_line1:?} vs {default_line1:?}"
    );
    assert!(
        hover_line0.1.abs_diff(focus_line0.1) <= 2,
        "justified and right-aligned first lines share the right edge: {hover_line0:?} vs {focus_line0:?}"
    );
}

#[test]
fn materialized_justify_warns_once_and_omits_expansion_cpu_gpu() {
    let size = Vec2::new(240.0, 160.0);
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; text-align: justify;
        }
    </style><body><div id="wrap">Hello world again more WWWWWW</div></body>"#;
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_plain(markup, size, &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let wrap_run = run_containing(&compilation, "Hello");
    assert_eq!(
        line_texts(wrap_run),
        ["Hello world", "again more", "WWWWWW"]
    );
    let wrap_box = element_box(&compilation, "html:wrap");
    let border = wrap_box.border_box();
    assert!(wrap_run.lines[0].justify_extra_space > 3.0);
    assert!(wrap_run.lines[1].justify_extra_space > 3.0);
    approx(wrap_run.lines[2].justify_extra_space, 0.0);

    let (mut scene, host) = scene_with_html("justify-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert_eq!(
        warnings.len(),
        1,
        "multiple justified lines must emit one warning per text box: {warnings:?}"
    );
    assert_eq!(
        warnings[0].code, "html_materialized_justify_unsupported",
        "{warnings:?}"
    );
    assert!(
        warnings[0].message.contains("text-align: justify"),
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

    let (appended_scene, _) = scene_with_html("justify-appended", markup, size);
    let cpu_renderer = renderer();
    let appended = render_cpu(&cpu_renderer, &appended_scene);
    let materialized = render_cpu(&cpu_renderer, &scene);
    assert_no_justify_diagnostics(&appended);
    assert_no_justify_diagnostics(&materialized);
    for (index, expect_omitted) in [(0usize, true), (1, true), (2, false)] {
        let region = line_region(&wrap_run.lines[index], size.x);
        let appended_ink = ink_bounds(&appended.frame, region);
        let materialized_ink = ink_bounds(&materialized.frame, region);
        if expect_omitted {
            assert!(
                materialized_ink.0.abs_diff(appended_ink.0) <= 1,
                "line {index}: materialized line keeps the first word fixed: {materialized_ink:?} vs {appended_ink:?}"
            );
            assert!(
                appended_ink.1 > materialized_ink.1 + 8,
                "line {index}: materialized justify omits per-gap expansion: {materialized_ink:?} vs {appended_ink:?}"
            );
        } else {
            assert_ink_bounds_close(materialized_ink, appended_ink, 1, "justify materialized final line");
        }
    }
    assert_gpu_parity(
        &scene,
        &materialized.frame,
        "materialized justify omitted",
    );
}

#[test]
fn default_single_line_justify_materialize_without_warning_and_match_left_pixels() {
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let cpu_renderer = renderer();
    let variants = [
        ("plain", "", HtmlTextAlign::Left),
        ("left", "text-align: left;", HtmlTextAlign::Left),
        ("justify-single", "text-align: justify;", HtmlTextAlign::Justify),
    ];
    let mut baseline_materialized: Option<Vec<u8>> = None;
    let mut baseline_appended: Option<Vec<u8>> = None;
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    for (label, declaration, expected_align) in variants {
        let markup = single_line_markup(declaration);
        let compilation = compile_plain(&markup, size, &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{label}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let run = run_exact(&compilation, "Hello world");
        assert_eq!(run.style.text_align, expected_align, "{label}");
        assert_eq!(run.lines.len(), 1, "{label}");
        assert_eq!(run.lines[0].text, "Hello world", "{label}");
        approx(run.lines[0].justify_extra_space, 0.0);
        let line = &run.lines[0];

        let materialize_name = format!("justify-default-{label}");
        let (mut scene, host) = scene_with_html(&materialize_name, &markup, size);
        let materialize_text = Mutex::new(TextRenderer::new(font_book()));
        let (created, warnings) = materialize_html_report(&mut scene, &host, &materialize_text)
            .expect("materialize HTML");
        assert!(
            warnings.is_empty(),
            "{label}: default/single-line justify must materialize without warnings: {warnings:?}"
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
        let max_width = style.max_width.expect("materialized max width");
        approx(max_width, line.rect.width.max(1.0));
        let box_size = match box_size {
            Some(TextBoxSize::Fixed(box_size)) => *box_size,
            other => panic!("expected fixed box size for {label}, got {other:?}"),
        };
        approx(box_size.x, line.rect.width.max(1.0));
        approx(box_size.y, line.rect.height.max(1.0));

        let materialized = render_cpu(&cpu_renderer, &scene);
        assert_no_justify_diagnostics(&materialized);
        let appended_name = format!("justify-default-{label}-appended");
        let (appended_scene, _) = scene_with_html(&appended_name, &markup, size);
        let appended = render_cpu(&cpu_renderer, &appended_scene);
        assert_no_justify_diagnostics(&appended);
        let materialized_ink = ink_bounds(&materialized.frame, region);
        let appended_ink = ink_bounds(&appended.frame, region);
        assert_ink_bounds_close(
            materialized_ink,
            appended_ink,
            1,
            &format!("{label} materialized vs appended"),
        );
        let materialized_pixels = materialized.frame.pixels().to_vec();
        let appended_pixels = appended.frame.pixels().to_vec();
        match &baseline_materialized {
            Some(baseline) => assert_eq!(
                &materialized_pixels, baseline,
                "{label}: default/left/single-line justify materialized pixels must match"
            ),
            None => baseline_materialized = Some(materialized_pixels),
        }
        match &baseline_appended {
            Some(baseline) => assert_eq!(
                &appended_pixels, baseline,
                "{label}: default/left/single-line justify appended pixels must match"
            ),
            None => baseline_appended = Some(appended_pixels),
        }
    }
}

#[test]
fn html_frame_semantic_export_emits_justify_css_and_parity() {
    let size = Vec2::new(260.0, 240.0);
    let markup = r#"<style>
        body { margin: 0; }
        .box {
            position: absolute; left: 0; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: rgb(255, 255, 255);
        }
        #justify { top: 0; text-align: justify; }
        #left { top: 70px; text-align: left; }
        #hover { top: 140px; text-align: left; }
        #hover:hover { text-align: justify; }
        #hover:focus { text-align: right; }
    </style><body><div id="justify" class="box">Hello world again</div><div id="left" class="box">Hello world again</div><div id="hover" class="box">Hello world again</div></body>"#;
    let (scene, host) = scene_with_html("justify-export", markup, size);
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
    assert_eq!(
        html.matches("text-align:justify;").count(),
        2,
        "default export must justify the two flattened lines of #justify: {html}"
    );
    assert_eq!(
        html.matches("text-align:left;").count(),
        4,
        "default export must keep #left and unhovered #hover left aligned: {html}"
    );
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "justify-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.text_align_justify")
        .expect("html.text_align_justify feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    for needle in [
        "text-align: justify is emitted from computed style on flattened text lines",
        "non-final soft-wrapped lines",
        "hard breaks",
        "preserved newlines",
        "the final line",
        "preserved whitespace",
        "tab-generated spaces",
        "flattened line placement",
        "white-space: pre",
    ] {
        assert!(
            feature.detail.contains(needle),
            "parity detail must mention {needle:?}: {}",
            feature.detail
        );
    }

    let mut hover_state = ForcedStates::new();
    hover_state.insert_state("hover", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(host.clone(), hover_state);
    let hovered = cpu_renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert_eq!(
        hovered.html.matches("text-align:justify;").count(),
        4,
        "hovered #hover must justify both flattened lines: {}",
        hovered.html
    );
    assert_eq!(
        hovered.html.matches("text-align:left;").count(),
        2,
        "hovered export must keep #left only left aligned: {}",
        hovered.html
    );

    let mut focus_state = ForcedStates::new();
    focus_state.insert_state("hover", InteractionState::Focus);
    states.insert(host.clone(), focus_state);
    let focused = cpu_renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("focused export");
    assert_eq!(
        focused.html.matches("text-align:justify;").count(),
        2,
        "focused export must keep only #justify justified: {}",
        focused.html
    );
    assert_eq!(
        focused.html.matches("text-align:right;").count(),
        2,
        "focused #hover must emit right alignment for both lines: {}",
        focused.html
    );

    let plain_markup = r#"<style>
        body { margin: 0; }
        .box {
            position: absolute; left: 0; width: 160px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: rgb(255, 255, 255);
        }
        #left { top: 0; text-align: left; }
        #center { top: 70px; text-align: center; }
        #right { top: 140px; text-align: right; }
    </style><body><div id="left" class="box">Hello world again</div><div id="center" class="box">Hello world again</div><div id="right" class="box">Hello world again</div></body>"#;
    let plain_size = Vec2::new(260.0, 220.0);
    let (plain_scene, _) = scene_with_html("plain-align-export", plain_markup, plain_size);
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
        plain_export.html.contains("text-align:left;")
            && plain_export.html.contains("text-align:center;")
            && plain_export.html.contains("text-align:right;"),
        "{}",
        plain_export.html
    );
    assert!(
        !plain_export.html.contains("text-align:justify;"),
        "non-justify export must not emit justify CSS: {}",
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
                .all(|feature| feature.feature != "html.text_align_justify")),
        "non-justify export must not claim an html.text_align_justify feature"
    );

    let single_markup = r#"<style>
        body { margin: 0; }
        #single {
            position: absolute; left: 0; top: 0; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: rgb(255, 255, 255); white-space: nowrap; text-align: justify;
        }
    </style><body><div id="single">Hello world</div></body>"#;
    let (single_scene, _) = scene_with_html("single-justify-export", single_markup, size);
    let single_export = cpu_renderer
        .export_html_frame(
            &single_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("single-line justify export");
    assert_eq!(
        single_export.html.matches("text-align:justify;").count(),
        1,
        "{}",
        single_export.html
    );
    let single_parity = single_export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "single-justify-export")
        .expect("single justify parity");
    assert!(single_parity
        .features
        .iter()
        .any(|feature| feature.feature == "html.text_align_justify"
            && feature.parity == HtmlParity::Approximate));
}
