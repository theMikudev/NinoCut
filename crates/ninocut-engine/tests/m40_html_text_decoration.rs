//! M40 HTML CSS text-decoration v1: deterministic per-line underline,
//! overline, and line-through rendering (position, thickness, offset, color,
//! linear alpha), wrapped lines, inline propagation, forced states, semantic
//! export CSS/parity, and materialized child rect layers with CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{
    BoxKind, TextLine, TextMeasurer, TextMetrics,
};
use ninocut_html::style::TextStyle as HtmlTextStyle;
use ninocut_html::{
    Compilation, CompileOptions, Size, TextDecorationLine, TextDecorationStyle,
    TextDecorationThickness, TextUnderlineOffset,
};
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
    native.letter_spacing = 0.0;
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
                    width: layout.width.max(1.0),
                    height,
                    ascent,
                    descent: (height - ascent).max(0.0),
                }
            }
            Err(_) => TextMetrics {
                width: (text.chars().count() as f32 * style.font_size * 0.6).max(1.0),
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

fn line_ascent(text: &Mutex<TextRenderer>, line: &TextLine, style: &HtmlTextStyle) -> f32 {
    let native = native_style(style, Some(line.rect.width.max(1.0)));
    let mut renderer = text
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    renderer
        .layout(&line.text, &native)
        .ok()
        .and_then(|layout| layout.lines.first().map(|laid_out| laid_out.baseline))
        .unwrap_or(line.rect.height * 0.8)
}

fn underline_rect(line: &TextLine, ascent: f32, thickness: f32, offset: f32) -> Rect {
    Rect::new(
        line.rect.x,
        line.rect.y + ascent + offset,
        line.rect.width,
        thickness,
    )
}

fn overline_rect(line: &TextLine, thickness: f32) -> Rect {
    Rect::new(line.rect.x, line.rect.y, line.rect.width, thickness)
}

fn line_through_rect(line: &TextLine, thickness: f32) -> Rect {
    Rect::new(
        line.rect.x,
        line.rect.y + line.rect.height * 0.5 - thickness * 0.5,
        line.rect.width,
        thickness,
    )
}

fn probe_x(rect: Rect) -> u32 {
    (rect.x + rect.width * 0.5).floor().max(0.0) as u32
}

fn probe_y(rect: Rect) -> u32 {
    (rect.y + rect.height * 0.5).floor().max(0.0) as u32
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

fn assert_rect_pixel(frame: &Frame, rect: Rect, expected: [u8; 4], label: &str) {
    assert_pixel_near(frame, probe_x(rect), probe_y(rect), expected, 2, label);
}

fn assert_rect_interior(frame: &Frame, rect: Rect, expected: [u8; 4], label: &str) {
    let x = probe_x(rect);
    let top = (rect.y + 1.0).floor().max(0.0) as u32;
    let bottom = (rect.y + rect.height - 1.0).floor().max(0.0) as u32;
    assert_pixel_near(frame, x, top, expected, 2, &format!("{label} top interior"));
    assert_pixel_near(frame, x, bottom, expected, 2, &format!("{label} bottom interior"));
}

fn assert_rect_outside_above_and_below(
    frame: &Frame,
    rect: Rect,
    label: &str,
) {
    let x = probe_x(rect);
    let above = (rect.y - 1.0).floor().max(0.0) as u32;
    // Pixel centers are at +0.5; coverage antialiases 0.5px beyond the band.
    // The first fully uncovered row below a fractional band bottom is its ceil.
    let below = (rect.y + rect.height).ceil().max(0.0) as u32;
    assert_pixel_near(frame, x, above, [0, 0, 0, 255], 1, &format!("{label} above band"));
    assert_pixel_near(frame, x, below, [0, 0, 0, 255], 1, &format!("{label} below band"));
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

fn assert_no_decoration_diagnostics(rendered: &RenderedFrame) {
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
            "supported text-decoration must not diagnose: {:?}",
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

#[test]
fn underline_renders_color_thickness_offset_and_linear_alpha_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        #title {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: transparent; background: #000000;
            text-decoration: underline #ff0000;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
        #alpha {
            position: absolute; left: 20px; top: 100px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            color: transparent; background: #000000;
            text-decoration: underline rgba(255, 0, 0, 0.5);
            text-decoration-thickness: 4px;
            text-underline-offset: 4px;
        }
    </style><body><div id="title">AAAA</div><div id="alpha">AAAA</div></body>"#;
    let size = Vec2::new(280.0, 170.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let runs = text_runs(&compilation);
    let title_run = runs
        .iter()
        .copied()
        .find(|run| run.text == "AAAA" && run.lines[0].rect.y < 80.0)
        .expect("title run");
    let alpha_run = runs
        .iter()
        .copied()
        .find(|run| run.text == "AAAA" && run.lines[0].rect.y >= 80.0)
        .expect("alpha run");
    assert_eq!(title_run.decorations.len(), 1);
    assert_eq!(title_run.decorations[0].line, TextDecorationLine::UNDERLINE);
    assert_eq!(title_run.decorations[0].style, TextDecorationStyle::Solid);
    assert_eq!(title_run.decorations[0].thickness, TextDecorationThickness::Px(4.0));
    assert_eq!(title_run.decorations[0].underline_offset, TextUnderlineOffset::Px(6.0));

    let (scene, _) = scene_with_html("underline", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_decoration_diagnostics(&rendered);
    let frame = &rendered.frame;

    let title_line = &title_run.lines[0];
    let title_ascent = line_ascent(&text, title_line, &title_run.style);
    let title_rect = underline_rect(title_line, title_ascent, 4.0, 6.0);
    assert_rect_pixel(frame, title_rect, [255, 0, 0, 255], "underline center");
    assert_rect_interior(frame, title_rect, [255, 0, 0, 255], "underline thickness");
    assert_rect_outside_above_and_below(frame, title_rect, "underline");

    let alpha_line = &alpha_run.lines[0];
    let alpha_ascent = line_ascent(&text, alpha_line, &alpha_run.style);
    let alpha_rect = underline_rect(alpha_line, alpha_ascent, 4.0, 4.0);
    assert_rect_pixel(frame, alpha_rect, [188, 0, 0, 255], "half-alpha underline linear compositing");
    assert_gpu_parity(&scene, frame, "underline decoration");
}

#[test]
fn underline_offset_moves_the_band_and_auto_defaults_use_font_size() {
    let markup = r#"<style>
        body { margin: 0; }
        .line {
            position: absolute; left: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: transparent; background: #000000;
            text-decoration: underline #ff0000;
            text-decoration-thickness: 4px;
        }
        #near { top: 20px; text-underline-offset: 6px; }
        #far { top: 100px; text-underline-offset: 14px; }
        #auto {
            top: 170px;
            text-decoration-thickness: auto;
            text-underline-offset: auto;
        }
    </style><body><div id="near" class="line">AAAA</div><div id="far" class="line">AAAA</div><div id="auto" class="line">AAAA</div></body>"#;
    let size = Vec2::new(280.0, 240.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let runs: Vec<&ninocut_html::layout::TextRun> =
        text_runs(&compilation).into_iter().filter(|run| run.text == "AAAA").collect();
    assert_eq!(runs.len(), 3);
    let near_run = runs.iter().copied().find(|run| run.lines[0].rect.y < 80.0).expect("near run");
    let far_run = runs.iter().copied().find(|run| run.lines[0].rect.y >= 80.0 && run.lines[0].rect.y < 150.0).expect("far run");
    let auto_run = runs.iter().copied().find(|run| run.lines[0].rect.y >= 150.0).expect("auto run");
    assert_eq!(near_run.decorations[0].underline_offset, TextUnderlineOffset::Px(6.0));
    assert_eq!(far_run.decorations[0].underline_offset, TextUnderlineOffset::Px(14.0));
    assert_eq!(auto_run.decorations[0].thickness, TextDecorationThickness::Auto);
    assert_eq!(auto_run.decorations[0].underline_offset, TextUnderlineOffset::Auto);

    let (scene, _) = scene_with_html("offset", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    let frame = &rendered.frame;

    let near_line = &near_run.lines[0];
    let near_ascent = line_ascent(&text, near_line, &near_run.style);
    let near_rect = underline_rect(near_line, near_ascent, 4.0, 6.0);
    assert_rect_pixel(frame, near_rect, [255, 0, 0, 255], "offset 6 underline");

    let far_line = &far_run.lines[0];
    let far_ascent = line_ascent(&text, far_line, &far_run.style);
    let far_rect = underline_rect(far_line, far_ascent, 4.0, 14.0);
    assert_rect_pixel(frame, far_rect, [255, 0, 0, 255], "offset 14 underline");
    assert!(
        (far_rect.y - far_line.rect.y) - (near_rect.y - near_line.rect.y) > 7.9,
        "offset difference must move the band by 8px"
    );
    // At the 6px offset position under #far there must be no decoration band.
    let far_old = underline_rect(far_line, far_ascent, 4.0, 6.0);
    assert_rect_outside_above_and_below(frame, far_old, "far old position");

    // 32px font: auto thickness = max(1, 32/16) = 2px; auto offset = 2px.
    let auto_line = &auto_run.lines[0];
    let auto_ascent = line_ascent(&text, auto_line, &auto_run.style);
    let auto_rect = underline_rect(auto_line, auto_ascent, 2.0, 2.0);
    assert_rect_pixel(frame, auto_rect, [255, 0, 0, 255], "auto underline");
    assert_gpu_parity(&scene, frame, "underline offsets");
}

#[test]
fn combined_underline_overline_line_through_positions_and_current_color_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        #multi {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: transparent; background: #000000;
            text-decoration-line: underline overline line-through;
            text-decoration-color: #ff0000;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
        #current {
            position: absolute; left: 20px; top: 110px; width: 240px;
            font-family: 'Noto Sans'; font-size: 32px; line-height: 40px;
            color: #00ff00; background: #000000;
            text-decoration-line: underline;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
    </style><body><div id="multi">AAAA</div><div id="current">AAAA</div></body>"#;
    let size = Vec2::new(280.0, 190.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let multi_run = text_runs(&compilation)
        .into_iter()
        .find(|run| run.text == "AAAA" && run.lines[0].rect.y < 100.0)
        .expect("multi run");
    let current_run = text_runs(&compilation)
        .into_iter()
        .find(|run| run.text == "AAAA" && run.lines[0].rect.y >= 100.0)
        .expect("current run");
    assert_eq!(
        multi_run.decorations[0].line,
        TextDecorationLine::UNDERLINE
            .union(TextDecorationLine::OVERLINE)
            .union(TextDecorationLine::LINE_THROUGH)
    );
    assert_eq!(current_run.decorations[0].line, TextDecorationLine::UNDERLINE);

    let (scene, _) = scene_with_html("combined", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_decoration_diagnostics(&rendered);
    let frame = &rendered.frame;

    let line = &multi_run.lines[0];
    let ascent = line_ascent(&text, line, &multi_run.style);
    let underline = underline_rect(line, ascent, 4.0, 6.0);
    let overline = overline_rect(line, 4.0);
    let through = line_through_rect(line, 4.0);
    assert!(overline.y < through.y, "overline must be above line-through");
    assert!(through.y < underline.y, "line-through must be above underline");
    assert_rect_pixel(frame, overline, [255, 0, 0, 255], "overline");
    assert_rect_pixel(frame, through, [255, 0, 0, 255], "line-through");
    assert_rect_pixel(frame, underline, [255, 0, 0, 255], "underline");

    let current_line = &current_run.lines[0];
    let current_ascent = line_ascent(&text, current_line, &current_run.style);
    let current_underline = underline_rect(current_line, current_ascent, 4.0, 6.0);
    assert_rect_pixel(frame, current_underline, [0, 255, 0, 255], "currentColor underline");
    assert_gpu_parity(&scene, frame, "combined decorations");
}

#[test]
fn wrapped_text_decorates_every_line_across_the_line_width() {
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 20px; top: 20px; width: 70px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            color: transparent; background: #000000;
            text-decoration: underline #ff0000;
            text-decoration-thickness: 3px;
            text-underline-offset: 5px;
        }
    </style><body><div id="wrap">aaaa bbbb cccc</div></body>"#;
    let size = Vec2::new(180.0, 160.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let run = run_containing(&compilation, "aaaa");
    assert!(run.lines.len() >= 2, "expected wrapped lines: {:?}", run.lines);
    let (scene, _) = scene_with_html("wrapped", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    let frame = &rendered.frame;
    for (index, line) in run.lines.iter().enumerate() {
        let ascent = line_ascent(&text, line, &run.style);
        let rect = underline_rect(line, ascent, 3.0, 5.0);
        assert_rect_pixel(frame, rect, [255, 0, 0, 255], &format!("wrapped line {index} center"));
        let y = probe_y(rect);
        let left = (line.rect.x + 1.5).floor().max(0.0) as u32;
        let right = (line.rect.x + line.rect.width - 1.5).floor().max(0.0) as u32;
        assert_pixel_near(frame, left, y, [255, 0, 0, 255], 2, &format!("line {index} left edge"));
        assert_pixel_near(frame, right, y, [255, 0, 0, 255], 2, &format!("line {index} right edge"));
    }
    assert_gpu_parity(&scene, frame, "wrapped text decorations");
}

#[test]
fn inline_descendant_propagation_renders_ancestor_and_own_decorations() {
    let markup = r#"<style>
        body { margin: 0; }
        #parent {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: transparent; background: #000000;
            text-decoration: underline #ff0000;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
        #own {
            text-decoration: overline #00ff00;
            text-decoration-thickness: 3px;
        }
    </style><body><div id="parent"><span id="child">aa</span> <span id="own">bb</span></div></body>"#;
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let child_style = compilation
        .style(compilation.element_by_scene_id("html:child").expect("child"))
        .expect("child style");
    assert!(child_style.text_decoration_line.is_none(), "computed line must not inherit");
    let child_run = run_exact(&compilation, "aa");
    let own_run = run_exact(&compilation, "bb");
    assert_eq!(child_run.decorations.len(), 1);
    assert_eq!(own_run.decorations.len(), 2);
    assert_eq!(own_run.decorations[0].line, TextDecorationLine::UNDERLINE);
    assert_eq!(own_run.decorations[1].line, TextDecorationLine::OVERLINE);

    let (scene, _) = scene_with_html("inline", markup, size);
    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_decoration_diagnostics(&rendered);
    let frame = &rendered.frame;

    let child_line = &child_run.lines[0];
    let child_ascent = line_ascent(&text, child_line, &child_run.style);
    let child_underline = underline_rect(child_line, child_ascent, 4.0, 6.0);
    assert_rect_pixel(frame, child_underline, [255, 0, 0, 255], "propagated child underline");
    // The child has no green overline of its own.
    let child_overline_probe = overline_rect(child_line, 3.0);
    assert_pixel_near(
        frame,
        probe_x(child_overline_probe),
        probe_y(child_overline_probe),
        [0, 0, 0, 255],
        1,
        "child has no own overline",
    );

    let own_line = &own_run.lines[0];
    let own_ascent = line_ascent(&text, own_line, &own_run.style);
    let own_underline = underline_rect(own_line, own_ascent, 4.0, 6.0);
    let own_overline = overline_rect(own_line, 3.0);
    assert_rect_pixel(frame, own_underline, [255, 0, 0, 255], "own element propagated underline");
    assert_rect_pixel(frame, own_overline, [0, 255, 0, 255], "own overline");
    assert_gpu_parity(&scene, frame, "inline propagation");
}

#[test]
fn none_and_default_rendering_are_pixel_identical_without_diagnostics() {
    let plain = r#"<style>
        body { margin: 0; }
        #text {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #00ff00; background: #000000;
        }
    </style><body><div id="text">Hello</div></body>"#;
    let none = r#"<style>
        body { margin: 0; }
        #text {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #00ff00; background: #000000;
            text-decoration: none;
            text-decoration-line: none;
        }
    </style><body><div id="text">Hello</div></body>"#;
    let size = Vec2::new(280.0, 100.0);
    let cpu_renderer = renderer();
    let (plain_scene, _) = scene_with_html("plain", plain, size);
    let (none_scene, _) = scene_with_html("none", none, size);
    let plain_rendered = render_cpu(&cpu_renderer, &plain_scene);
    let none_rendered = render_cpu(&cpu_renderer, &none_scene);
    assert_no_decoration_diagnostics(&none_rendered);
    assert_eq!(
        plain_rendered.frame.pixels(),
        none_rendered.frame.pixels(),
        "text-decoration: none must render pixel-identically to no decoration"
    );
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(none, size, &ForcedStates::new(), &text);
    let run = run_exact(&compilation, "Hello");
    assert!(run.decorations.is_empty());
}

#[test]
fn forced_hover_state_changes_text_decoration_pixels() {
    let markup = r#"<style>
        #card {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: transparent; background: #000000;
        }
        #card:hover {
            text-decoration: underline #ff0000;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
    </style><body style="margin: 0"><div id="card">AAAA</div></body>"#;
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default_compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let default_run = run_exact(&default_compilation, "AAAA");
    assert!(default_run.decorations.is_empty());
    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
    let hovered_compilation = compile_html(markup, size, &forced, &text);
    let hovered_run = run_exact(&hovered_compilation, "AAAA");
    assert_eq!(hovered_run.decorations.len(), 1);

    let (scene, host) = scene_with_html("hover", markup, size);
    let cpu_renderer = renderer();
    let default_render = render_cpu(&cpu_renderer, &scene);
    assert_no_decoration_diagnostics(&default_render);
    let default_frame = &default_render.frame;
    let hover_line = &hovered_run.lines[0];
    let hover_ascent = line_ascent(&text, hover_line, &hovered_run.style);
    let rect = underline_rect(hover_line, hover_ascent, 4.0, 6.0);
    assert_rect_outside_above_and_below(default_frame, rect, "default no underline");
    // Default frame is uniformly black because the text is transparent.
    assert!(default_frame.pixels().chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 255]));

    let mut states = HtmlStates::new();
    states.insert(host, forced);
    let hovered = cpu_renderer
        .render_with_states(
            &scene,
            &AssetMap::new(),
            &states,
            0,
            rate(),
            RenderOptions::default(),
        )
        .expect("hovered render");
    assert_no_decoration_diagnostics(&hovered);
    assert_rect_pixel(&hovered.frame, rect, [255, 0, 0, 255], "hovered underline");
}

#[test]
fn html_frame_semantic_export_emits_text_decoration_css_and_parity() {
    let markup = r#"<style>
        #card {
            position: absolute; left: 0; top: 0; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 128, 0);
            text-decoration: underline line-through 4px;
            text-decoration-color: rgb(255, 0, 0);
            text-underline-offset: 6px;
        }
        #card:hover { text-decoration-color: rgb(0, 0, 255); }
        #auto {
            position: absolute; left: 0; top: 40px; width: 240px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0);
            text-decoration: underline;
        }
    </style><body style="margin: 0"><div id="card">AAAA</div><div id="auto">BBBB</div></body>"#;
    let size = Vec2::new(260.0, 100.0);
    let (scene, host) = scene_with_html("decoration-export", markup, size);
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
    assert!(html.contains("text-decoration-line:underline line-through;"), "{html}");
    assert!(html.contains("text-decoration-style:solid;"), "{html}");
    assert!(html.contains("text-decoration-color:rgba(255, 0, 0, 1);"), "{html}");
    assert!(html.contains("text-decoration-thickness:4px;"), "{html}");
    assert!(html.contains("text-underline-offset:6px;"), "{html}");
    assert!(html.contains("text-decoration-line:underline;"), "{html}");
    assert!(html.contains("text-decoration-thickness:auto;"), "{html}");
    assert!(html.contains("text-underline-offset:auto;"), "{html}");
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "decoration-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.text_decoration")
        .expect("html.text_decoration feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    assert!(feature.detail.contains("linear light"), "{}", feature.detail);
    assert!(feature.detail.contains("flattened"), "{}", feature.detail);

    let mut forced = ForcedStates::new();
    forced.insert_state("card", InteractionState::Hover);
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
    assert!(hovered.html.contains("text-decoration-color:rgba(0, 0, 255, 1);"), "{}", hovered.html);
    assert!(!hovered.html.contains("text-decoration-color:rgba(255, 0, 0, 1);"), "{}", hovered.html);

    let plain = r#"<style>body{margin:0}#plain{font-family:'Noto Sans';font-size:20px;line-height:28px;color:#000}</style><body><div id="plain">Plain</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-export", plain, size);
    let plain_export = cpu_renderer
        .export_html_frame(
            &plain_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("plain export");
    assert!(!plain_export.html.contains("text-decoration-line:"), "{}", plain_export.html);
    assert!(plain_export
        .report
        .node_parity
        .iter()
        .all(|entry| entry.features.iter().all(|feature| feature.feature != "html.text_decoration")));
}

#[test]
fn materialized_html_paints_text_decorations_as_child_rects_cpu_gpu() {
    let markup = r#"<style>
        body { margin: 0; }
        #title {
            position: absolute; left: 10px; top: 10px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: transparent; background: #000000;
            text-decoration: underline overline line-through #ff0000;
            text-decoration-thickness: 4px;
            text-underline-offset: 6px;
        }
    </style><body><div id="title">AAAA</div></body>"#;
    let size = Vec2::new(280.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let run = run_exact(&compilation, "AAAA");
    let line = &run.lines[0];
    let ascent = line_ascent(&text, line, &run.style);
    let expected = [
        underline_rect(line, ascent, 4.0, 6.0),
        overline_rect(line, 4.0),
        line_through_rect(line, 4.0),
    ];

    let (mut scene, host) = scene_with_html("decor-materialize", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(warnings.is_empty(), "decorations must materialize without warnings: {warnings:?}");
    for index in 0..3 {
        let node_id = format!("html:title:text-0-deco-{index}");
        assert!(
            created.iter().any(|id| id.as_str() == node_id),
            "missing materialized decoration node {node_id}: {created:?}"
        );
        let node = scene.node(&id(&node_id)).expect("decoration node");
        let NodeKind::Rect { size: node_size, .. } = &node.kind else {
            panic!("expected rect decoration node {node_id}");
        };
        assert!((node_size.y - 4.0).abs() < 0.01, "{node_id}: {:?}", node_size);
        assert!((node_size.x - line.rect.width).abs() < 0.01, "{node_id}: {:?}", node_size);
        assert_eq!(node.material.fill, Some(Color::from_srgba8(255, 0, 0, 255)));
    }

    let cpu_renderer = renderer();
    let rendered = render_cpu(&cpu_renderer, &scene);
    assert_no_decoration_diagnostics(&rendered);
    let frame = &rendered.frame;
    assert_rect_pixel(frame, expected[0], [255, 0, 0, 255], "materialized underline");
    assert_rect_pixel(frame, expected[1], [255, 0, 0, 255], "materialized overline");
    assert_rect_pixel(frame, expected[2], [255, 0, 0, 255], "materialized line-through");
    assert_gpu_parity(&scene, frame, "materialized text decorations");

    let plain = r#"<style>body{margin:0}#plain{position:absolute;left:10px;top:10px;font-family:'Noto Sans';font-size:24px;line-height:32px;color:#ffffff}</style><body><div id="plain">Plain</div></body>"#;
    let (mut plain_scene, plain_host) = scene_with_html("plain-materialize", plain, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (plain_created, plain_warnings) =
        materialize_html_report(&mut plain_scene, &plain_host, &text).expect("materialize plain HTML");
    assert!(plain_warnings.is_empty(), "{plain_warnings:?}");
    assert!(!plain_created.iter().any(|node_id| node_id.as_str().contains(":deco-")), "{plain_created:?}");
}

#[test]
fn materialized_wrapped_text_decorates_each_line() {
    let markup = r#"<style>
        body { margin: 0; }
        #wrap {
            position: absolute; left: 10px; top: 10px; width: 70px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            color: transparent; background: #000000;
            text-decoration: underline #ff0000;
            text-decoration-thickness: 3px;
            text-underline-offset: 5px;
        }
    </style><body><div id="wrap">aaaa bbbb cccc</div></body>"#;
    let size = Vec2::new(180.0, 160.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    let run = run_containing(&compilation, "aaaa");
    assert!(run.lines.len() >= 2, "{:?}", run.lines);
    let (mut scene, host) = scene_with_html("wrapped-materialize", markup, size);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &text).expect("materialize HTML");
    assert!(warnings.is_empty(), "{warnings:?}");
    for line_index in 0..run.lines.len() {
        let node_id = format!("html:wrap:text-{line_index}-deco-0");
        assert!(
            created.iter().any(|id| id.as_str() == node_id),
            "missing line {line_index} decoration node: {created:?}"
        );
    }
    let rendered = render_cpu(&renderer(), &scene);
    let frame = &rendered.frame;
    for line in &run.lines {
        let ascent = line_ascent(&text, line, &run.style);
        let rect = underline_rect(line, ascent, 3.0, 5.0);
        assert_rect_pixel(frame, rect, [255, 0, 0, 255], "materialized wrapped line");
    }
}
