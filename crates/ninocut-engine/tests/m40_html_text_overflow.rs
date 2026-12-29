//! M40 CSS `text-overflow: ellipsis` v1 engine integration: clip/default
//! pixel identity, truncated prefix and U+2026 painting clipped at the block
//! content box, padding/border/text-indent/letter-spacing geometry,
//! left/center/right laid-out alignment, v1 scope no-ops, forced states,
//! materialization baking and typed warnings, semantic HTML frame export and
//! parity, and CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExportOptions, HtmlParity,
    HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{
    plan_text_overflow, BoxId, BoxKind, TextMeasurer, TextMetrics, TextOverflowFragment,
    TextOverflowPlan, TextRun, TEXT_OVERFLOW_ELLIPSIS,
};
use ninocut_html::style::TextStyle as HtmlTextStyle;
use ninocut_html::{Compilation, CompileOptions, Size, TextOverflow};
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

fn approx_tol(actual: f32, expected: f32, tolerance: f32, label: &str) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{label}: expected {expected}, got {actual} (tolerance {tolerance})"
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

fn element_box_id(compilation: &Compilation, scene_id: &str) -> BoxId {
    let node = compilation
        .element_by_scene_id(scene_id)
        .unwrap_or_else(|| panic!("missing element {scene_id}"));
    compilation
        .layout
        .iter()
        .find(|(_, layout_box)| layout_box.dom == node)
        .map(|(box_id, _)| box_id)
        .unwrap_or_else(|| panic!("missing layout box {scene_id}"))
}

fn element_box<'a>(
    compilation: &'a Compilation,
    scene_id: &str,
) -> &'a ninocut_html::layout::LayoutBox {
    compilation
        .layout
        .get(element_box_id(compilation, scene_id))
        .unwrap_or_else(|| panic!("missing layout box {scene_id}"))
}

fn first_text_run(compilation: &Compilation, scene_id: &str) -> TextRun {
    let root = element_box_id(compilation, scene_id);
    let mut stack = vec![root];
    while let Some(box_id) = stack.pop() {
        let Some(layout_box) = compilation.layout.get(box_id) else {
            continue;
        };
        if layout_box.kind == BoxKind::Text {
            if let Some(run) = &layout_box.text {
                return run.clone();
            }
        }
        for child in layout_box.children.iter().rev() {
            stack.push(*child);
        }
    }
    panic!("missing text run inside {scene_id}");
}

fn plan_line(
    run: &TextRun,
    content: Rect,
    text: &Mutex<TextRenderer>,
) -> TextOverflowPlan {
    let line = run.lines.first().expect("line to plan");
    let measurer = TestMeasurer { text };
    plan_text_overflow(
        &[TextOverflowFragment {
            text: &line.text,
            x: line.rect.x,
            style: &run.style,
        }],
        content,
        &measurer,
    )
}

fn expected_line_plan(
    compilation: &Compilation,
    scene_id: &str,
    text: &Mutex<TextRenderer>,
) -> (TextOverflowPlan, TextRun, Rect) {
    let content = element_box(compilation, scene_id).content;
    let run = first_text_run(compilation, scene_id);
    let plan = plan_line(&run, content, text);
    (plan, run, content)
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

fn assert_no_text_overflow_diagnostics(rendered: &RenderedFrame) {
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
                    | "html_text_shadow_error"
            ),
            "supported text-overflow must not diagnose: {:?}",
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
    assert_gpu_frame_parity(rendered, cpu, label);
}

fn assert_gpu_parity_with_states(
    scene: &Scene,
    states: &HtmlStates,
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
            states,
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

/// Bounding box of visibly white text pixels inside a region (background and
/// colored borders are excluded by requiring all RGB channels above 150).
fn white_ink_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let (x0, y0, x1, y1) = region_bounds(frame, region);
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 150 && pixel[1] > 150 && pixel[2] > 150 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(
        min_x != u32::MAX,
        "expected visible white text ink inside {region:?}"
    );
    (min_x, max_x, min_y, max_y)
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

fn region_pixels(frame: &Frame, region: Rect) -> Vec<[u8; 4]> {
    let (x0, y0, x1, y1) = region_bounds(frame, region);
    let mut pixels = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            pixels.push(frame.pixel(x, y).expect("pixel inside frame"));
        }
    }
    pixels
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

fn block_markup(declaration: &str) -> String {
    format!(
        r#"<style>
        html, body {{ margin: 0; }}
        #block {{
            position: absolute; left: 20px; top: 20px;
            width: 96px; height: 40px;
            padding: 8px; border: 4px solid #3366ff;
            background: #102030;
            color: #ffffff;
            font-family: 'Noto Sans'; font-size: 26px; line-height: 34px;
            overflow: hidden; white-space: nowrap;
            {declaration}
        }}
    </style><body><div id="block">WWWWWWWWWWWWWWWW</div></body>"#
    )
}

#[test]
fn default_and_clip_render_pixel_identically_while_ellipsis_truncates_inside_content_box_cpu_gpu() {
    let size = Vec2::new(300.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let default_markup = block_markup("");
    let clip_markup = block_markup("text-overflow: clip;");
    let ellipsis_markup = block_markup("text-overflow: ellipsis;");
    let no_states = ForcedStates::new();
    let default_compilation = compile_html(&default_markup, size, &no_states, &text);
    let clip_compilation = compile_html(&clip_markup, size, &no_states, &text);
    let ellipsis_compilation = compile_html(&ellipsis_markup, size, &no_states, &text);
    for compilation in [&default_compilation, &clip_compilation, &ellipsis_compilation] {
        assert!(
            compilation.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            compilation.diagnostics.as_slice()
        );
    }
    let computed = |compilation: &Compilation, expected: TextOverflow| {
        let node = compilation
            .element_by_scene_id("html:block")
            .expect("block element");
        assert_eq!(compilation.style(node).expect("block style").text_overflow, expected);
    };
    computed(&default_compilation, TextOverflow::Clip);
    computed(&clip_compilation, TextOverflow::Clip);
    computed(&ellipsis_compilation, TextOverflow::Ellipsis);

    let clip_box = element_box(&clip_compilation, "html:block");
    let ellipsis_box = element_box(&ellipsis_compilation, "html:block");
    assert_eq!(clip_box.content, ellipsis_box.content);
    assert_eq!(clip_box.border_box(), ellipsis_box.border_box());
    let clip_run = first_text_run(&clip_compilation, "html:block");
    let ellipsis_run = first_text_run(&ellipsis_compilation, "html:block");
    assert_eq!(clip_run.lines, ellipsis_run.lines);
    assert_eq!(clip_run.text, ellipsis_run.text);

    let (plan, run, content) = expected_line_plan(&ellipsis_compilation, "html:block", &text);
    assert!(plan.overflowing, "long nowrap text must overflow");
    assert!(plan.ellipsis.is_some(), "ellipsis must fit the content box");
    let entry = plan.ellipsis.expect("ellipsis");
    let kept = plan.kept_bytes[0];
    assert!(kept > 0 && kept < run.lines[0].text.len());
    let content_right = content.x + content.width;
    assert!(
        entry.x + entry.width <= content_right + 0.02,
        "prefix and ellipsis must fit content box: entry {:?}, right {content_right}",
        entry
    );
    assert!(entry.x >= content.x - 0.02);

    let cpu = renderer();
    let (default_scene, _) = scene_with_html("text-overflow-default", &default_markup, size);
    let default_frame = render_cpu(&cpu, &default_scene);
    assert_no_text_overflow_diagnostics(&default_frame);
    assert!(
        default_frame
            .warnings
            .iter()
            .any(|warning| warning.code == "html_overflow"),
        "overflow hidden keeps the existing approximation warning: {:?}",
        default_frame.warnings
    );
    let (clip_scene, _) = scene_with_html("text-overflow-clip", &clip_markup, size);
    let clip_frame = render_cpu(&cpu, &clip_scene);
    assert_no_text_overflow_diagnostics(&clip_frame);
    let (ellipsis_scene, _) = scene_with_html("text-overflow-ellipsis", &ellipsis_markup, size);
    let ellipsis_frame = render_cpu(&cpu, &ellipsis_scene);
    assert_no_text_overflow_diagnostics(&ellipsis_frame);

    assert_eq!(
        default_frame.frame.pixels(),
        clip_frame.frame.pixels(),
        "default and explicit clip text-overflow must render pixel-identically"
    );
    assert_ne!(
        ellipsis_frame.frame.pixels(),
        clip_frame.frame.pixels(),
        "ellipsis must change rendered pixels"
    );

    let whole = Rect::new(0.0, 0.0, size.x, size.y);
    let clip_ink = white_ink_bounds(&clip_frame.frame, whole);
    let ellipsis_ink = white_ink_bounds(&ellipsis_frame.frame, whole);
    assert!(
        clip_ink.0 <= content.x as u32 + 4 && ellipsis_ink.0 <= content.x as u32 + 4,
        "both must start at laid-out text left: clip {clip_ink:?}, ellipsis {ellipsis_ink:?}, content x {}",
        content.x
    );
    assert!(
        clip_ink.1 > content_right.ceil() as u32 + 20,
        "clip keeps overflowing text painted past the block content right: {clip_ink:?}"
    );
    assert!(
        ellipsis_ink.1 <= content_right.ceil() as u32 + 1,
        "ellipsis text must be clipped at content right {content_right}: {ellipsis_ink:?}"
    );
    assert_ink_bounds_close(
        (ellipsis_ink.0, ellipsis_ink.0, ellipsis_ink.2, ellipsis_ink.3),
        (clip_ink.0, clip_ink.0, clip_ink.2, clip_ink.3),
        2,
        "prefix left/top/bottom ink start matches clip",
    );

    let ellipsis_band = Rect::new(
        entry.x - 0.5,
        content.y,
        entry.width + 1.0,
        content.height,
    );
    assert!(
        white_ink_count(&ellipsis_frame.frame, ellipsis_band) > 0,
        "ellipsis glyph must paint in its planned band {ellipsis_band:?}"
    );
    let ellipsis_glyph = white_ink_bounds(&ellipsis_frame.frame, ellipsis_band);
    let clip_band_glyph = white_ink_bounds(&clip_frame.frame, ellipsis_band);
    let ellipsis_extent = ellipsis_glyph.3 - ellipsis_glyph.2;
    let clip_extent = clip_band_glyph.3 - clip_band_glyph.2;
    assert!(
        ellipsis_extent <= 12,
        "U+2026 ellipsis dots must be short vertically, got {ellipsis_extent}px ({ellipsis_glyph:?})"
    );
    assert!(
        clip_extent > ellipsis_extent + 4,
        "clip band shows tall letter strokes while ellipsis shows dots: clip {clip_extent}px vs ellipsis {ellipsis_extent}px"
    );

    for frame in [&clip_frame.frame, &ellipsis_frame.frame] {
        assert_pixel_near(frame, 26, 26, [16, 32, 48, 255], 4, "background stays painted");
        assert_pixel_near(frame, 21, 50, [51, 102, 255, 255], 4, "border stays painted");
    }
    assert_gpu_parity(&clip_scene, &clip_frame.frame, "text-overflow clip");
    assert_gpu_parity(&ellipsis_scene, &ellipsis_frame.frame, "text-overflow ellipsis");
}

#[test]
fn ellipsis_respects_padding_border_text_indent_and_letter_spacing_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .box {
            position: absolute; left: 20px; background: #202020; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 22px; line-height: 28px;
            overflow: hidden; white-space: nowrap; text-overflow: ellipsis;
        }
        #indent {
            top: 10px; width: 130px; height: 34px;
            padding: 6px; border: 3px solid #00c000; text-indent: 24px;
        }
        #spacing {
            top: 60px; width: 130px; height: 34px;
            padding: 0; border: 0; letter-spacing: 6px;
        }
        #plain {
            top: 110px; width: 130px; height: 34px;
            padding: 0; border: 0;
        }
    </style><body>
        <div id="indent" class="box">WWWWWWWWWWWW</div>
        <div id="spacing" class="box">HHHHHHHHHHHH</div>
        <div id="plain" class="box">HHHHHHHHHHHH</div>
    </body>"#;
    let size = Vec2::new(320.0, 170.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let (indent_plan, indent_run, indent_content) =
        expected_line_plan(&compilation, "html:indent", &text);
    let indent_right = indent_content.x + indent_content.width;
    approx(indent_content.x + 24.0, indent_run.lines[0].rect.x);
    assert!(indent_plan.overflowing);
    let indent_entry = indent_plan.ellipsis.expect("indented ellipsis");
    assert!(indent_entry.x >= indent_content.x + 24.0 - 0.05);
    assert!(indent_entry.x + indent_entry.width <= indent_right + 0.02);

    let (spacing_plan, spacing_run, spacing_content) =
        expected_line_plan(&compilation, "html:spacing", &text);
    approx(spacing_run.style.letter_spacing, 6.0);
    let spacing_right = spacing_content.x + spacing_content.width;
    assert!(spacing_plan.overflowing);
    let spacing_entry = spacing_plan.ellipsis.expect("spaced ellipsis");
    assert!(spacing_entry.x + spacing_entry.width <= spacing_right + 0.02);
    let mut zero_style = spacing_run.style.clone();
    zero_style.letter_spacing = 0.0;
    let zero_run = TextRun {
        style: zero_style,
        ..spacing_run.clone()
    };
    let zero_plan = plan_line(&zero_run, spacing_content, &text);
    assert!(
        spacing_plan.kept_bytes[0] < zero_plan.kept_bytes[0],
        "letter-spacing must reduce the kept prefix: {} vs {}",
        spacing_plan.kept_bytes[0],
        zero_plan.kept_bytes[0]
    );

    let (plain_plan, plain_run, plain_content) =
        expected_line_plan(&compilation, "html:plain", &text);
    let plain_right = plain_content.x + plain_content.width;
    assert_eq!(plain_run.lines[0].text, "HHHHHHHHHHHH");
    assert!(plain_plan.overflowing);
    let plain_entry = plain_plan.ellipsis.expect("plain ellipsis");
    assert!(plain_entry.x + plain_entry.width <= plain_right + 0.02);
    assert!(spacing_plan.kept_bytes[0] < plain_plan.kept_bytes[0]);

    let (scene, _) = scene_with_html("text-overflow-geometry", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_text_overflow_diagnostics(&rendered);

    let indent_region = Rect::new(0.0, 0.0, 300.0, 55.0);
    let indent_ink = white_ink_bounds(&rendered.frame, indent_region);
    assert!(
        indent_ink.0 >= indent_content.x as u32 + 20 && indent_ink.0 <= indent_content.x as u32 + 32,
        "text-indent must shift rendered text right: {indent_ink:?}, content x {}",
        indent_content.x
    );
    assert!(
        indent_ink.1 <= indent_right.ceil() as u32 + 1,
        "indented ellipsis must stay inside content right {indent_right}: {indent_ink:?}"
    );
    assert!(
        white_ink_count(
            &rendered.frame,
            Rect::new(indent_entry.x - 0.5, indent_content.y, indent_entry.width + 1.0, indent_content.height)
        ) > 0,
        "indented ellipsis glyph must paint"
    );
    assert_pixel_near(&rendered.frame, 21, 25, [0, 192, 0, 255], 4, "border stays painted");
    assert_pixel_near(&rendered.frame, 26, 15, [32, 32, 32, 255], 4, "background stays painted");

    let spacing_region = Rect::new(0.0, 55.0, 300.0, 50.0);
    let spacing_ink = white_ink_bounds(&rendered.frame, spacing_region);
    assert!(
        spacing_ink.1 <= spacing_right.ceil() as u32 + 1,
        "letter-spaced ellipsis must stay inside content right {spacing_right}: {spacing_ink:?}"
    );
    assert!(
        white_ink_count(
            &rendered.frame,
            Rect::new(spacing_entry.x - 0.5, spacing_content.y, spacing_entry.width + 1.0, spacing_content.height)
        ) > 0,
        "letter-spaced ellipsis glyph must paint"
    );

    let plain_region = Rect::new(0.0, 105.0, 300.0, 50.0);
    let plain_ink = white_ink_bounds(&rendered.frame, plain_region);
    assert!(
        plain_ink.1 <= plain_right.ceil() as u32 + 1,
        "plain ellipsis must stay inside content right {plain_right}: {plain_ink:?}"
    );
    assert!(
        spacing_ink.1 < plain_ink.1,
        "letter-spacing must shorten the rendered truncated line: spacing {} vs plain {}",
        spacing_ink.1,
        plain_ink.1
    );
    assert_gpu_parity(&scene, &rendered.frame, "text-overflow geometry");
}

#[test]
fn ellipsis_uses_laid_out_alignment_for_left_center_and_right_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .align {
            position: absolute; left: 20px; width: 120px; height: 34px;
            background: #000000; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 30px;
            overflow: hidden; white-space: nowrap; text-overflow: ellipsis;
        }
        #left { top: 10px; text-align: left; }
        #center { top: 55px; text-align: center; }
        #right { top: 100px; text-align: right; }
    </style><body>
        <div id="left" class="align">WWWWWWWWWWWWWWW</div>
        <div id="center" class="align">WWWWWWWWWWWWWWW</div>
        <div id="right" class="align">WWWWWWWWWWWWWWW</div>
    </body>"#;
    let size = Vec2::new(260.0, 150.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let mut entries = Vec::new();
    for (scene_id, top) in [("html:left", 10.0), ("html:center", 55.0), ("html:right", 100.0)] {
        let (plan, run, content) = expected_line_plan(&compilation, scene_id, &text);
        approx(content.x, 20.0);
        approx(run.lines[0].rect.x, 20.0);
        assert!(plan.overflowing);
        let entry = plan.ellipsis.expect("alignment ellipsis");
        assert!(entry.x + entry.width <= content.x + content.width + 0.02);
        entries.push((scene_id, top, entry, content));
    }
    approx(entries[0].2.x, entries[1].2.x);
    approx(entries[0].2.x, entries[2].2.x);
    approx(entries[0].2.width, entries[1].2.width);
    approx(entries[0].2.width, entries[2].2.width);

    let (scene, _) = scene_with_html("text-overflow-alignment", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_text_overflow_diagnostics(&rendered);
    let regions = [
        Rect::new(0.0, 5.0, 260.0, 45.0),
        Rect::new(0.0, 50.0, 260.0, 45.0),
        Rect::new(0.0, 95.0, 260.0, 45.0),
    ];
    let left_pixels = region_pixels(&rendered.frame, regions[0]);
    let center_pixels = region_pixels(&rendered.frame, regions[1]);
    let right_pixels = region_pixels(&rendered.frame, regions[2]);
    assert_eq!(
        left_pixels, center_pixels,
        "center alignment must paint at the laid-out overflowing start edge"
    );
    assert_eq!(
        left_pixels, right_pixels,
        "right alignment must paint at the laid-out overflowing start edge"
    );
    for (index, (_scene_id, _top, _entry, content)) in entries.iter().enumerate() {
        let ink = white_ink_bounds(&rendered.frame, regions[index]);
        assert!(
            ink.1 <= (content.x + content.width).ceil() as u32 + 1,
            "alignment row {index} must stay inside content box: {ink:?}"
        );
        assert!(ink.0 >= content.x as u32 - 1);
    }
    assert_gpu_parity(&scene, &rendered.frame, "text-overflow alignment");
}

#[test]
fn ellipsis_is_noop_for_overflow_visible_wrapping_and_unsupported_v1_content_cpu_gpu() {
    let ellipsis_markup = r#"<style>
        html, body { margin: 0; }
        .box {
            position: absolute; left: 20px; width: 100px; height: 30px;
            background: #000000; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 22px; line-height: 28px;
            text-overflow: ellipsis;
        }
        #visible { top: 10px; overflow: visible; white-space: nowrap; }
        #wrap { top: 60px; overflow: hidden; white-space: normal; }
        #br { top: 160px; overflow: hidden; white-space: nowrap; }
        #inlineblock { top: 235px; overflow: hidden; white-space: nowrap; }
        #nested { top: 290px; overflow: hidden; white-space: nowrap; }
        #pre { top: 345px; overflow: hidden; white-space: pre; }
    </style><body>
        <div id="visible" class="box">WWWWWWWWWWWW</div>
        <div id="wrap" class="box">aaaaaaaaaa bbbbbbbbbb</div>
        <div id="br" class="box">AAAAAAAA<br>BBBBBBBB</div>
        <div id="inlineblock" class="box"><span style="display: inline-block">BBBBBBBB</span></div>
        <div id="nested" class="box"><div>CCCCCCCC</div></div>
        <div id="pre" class="box">WWWWWWWWWWWW</div>
    </body>"#;
    let clip_markup = ellipsis_markup.replace("text-overflow: ellipsis;", "text-overflow: clip;");
    let size = Vec2::new(420.0, 400.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let ellipsis_compilation = compile_html(ellipsis_markup, size, &ForcedStates::new(), &text);
    let clip_compilation = compile_html(&clip_markup, size, &ForcedStates::new(), &text);
    assert!(
        ellipsis_compilation.diagnostics.is_empty(),
        "{:?}",
        ellipsis_compilation.diagnostics.as_slice()
    );
    assert!(
        clip_compilation.diagnostics.is_empty(),
        "{:?}",
        clip_compilation.diagnostics.as_slice()
    );
    let wrap_run = first_text_run(&ellipsis_compilation, "html:wrap");
    assert!(
        wrap_run.lines.len() >= 2,
        "white-space normal must wrap into multiple lines: {:?}",
        wrap_run.lines
    );
    let (pre_plan, _pre_run, pre_content) =
        expected_line_plan(&ellipsis_compilation, "html:pre", &text);
    assert!(pre_plan.overflowing);
    assert!(pre_plan.ellipsis.is_some(), "white-space pre single-line v1 truncates");

    let cpu = renderer();
    let (ellipsis_scene, _) = scene_with_html("text-overflow-noop-ellipsis", ellipsis_markup, size);
    let ellipsis_frame = render_cpu(&cpu, &ellipsis_scene);
    assert_no_text_overflow_diagnostics(&ellipsis_frame);
    let (clip_scene, _) = scene_with_html("text-overflow-noop-clip", &clip_markup, size);
    let clip_frame = render_cpu(&cpu, &clip_scene);
    assert_no_text_overflow_diagnostics(&clip_frame);

    let noop_rows = [
        ("visible", 10.0, 45.0),
        ("wrap", 60.0, 95.0),
        ("br", 160.0, 70.0),
        ("inlineblock", 235.0, 50.0),
        ("nested", 290.0, 50.0),
    ];
    for (label, top, height) in noop_rows {
        let region = Rect::new(0.0, top - 5.0, 420.0, height);
        assert_eq!(
            region_pixels(&ellipsis_frame.frame, region),
            region_pixels(&clip_frame.frame, region),
            "{label}: ellipsis outside the supported v1 scope must behave exactly like clip"
        );
    }
    let visible_ink = white_ink_bounds(&ellipsis_frame.frame, Rect::new(0.0, 5.0, 420.0, 45.0));
    assert!(
        visible_ink.1 > 120 + 20,
        "overflow visible keeps full text painted past block width: {visible_ink:?}"
    );

    let pre_region = Rect::new(0.0, 340.0, 420.0, 50.0);
    let pre_content_right = pre_content.x + pre_content.width;
    assert_ne!(
        region_pixels(&ellipsis_frame.frame, pre_region),
        region_pixels(&clip_frame.frame, pre_region),
        "white-space: pre must truncate with ellipsis"
    );
    let pre_ink = white_ink_bounds(&ellipsis_frame.frame, pre_region);
    let pre_clip_ink = white_ink_bounds(&clip_frame.frame, pre_region);
    assert!(
        pre_ink.1 <= pre_content_right.ceil() as u32 + 1,
        "pre ellipsis must stay inside content right {pre_content_right}: {pre_ink:?}"
    );
    assert!(
        pre_clip_ink.1 > pre_content_right.ceil() as u32 + 20,
        "pre clip keeps overflowing text: {pre_clip_ink:?}"
    );
    assert_gpu_parity(&ellipsis_scene, &ellipsis_frame.frame, "text-overflow no-op ellipsis");
}

#[test]
fn forced_text_overflow_states_switch_clip_and_ellipsis_pixels() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #card {
            position: absolute; left: 20px; top: 20px; width: 106px; height: 40px;
            background: #101010; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            overflow: hidden; white-space: nowrap; text-overflow: clip;
        }
        #card:hover { text-overflow: ellipsis; }
        #card:focus { text-overflow: ellipsis; }
        #card:active { text-overflow: clip; }
    </style><body><div id="card">WWWWWWWWWWWWWWWW</div></body>"#;
    let size = Vec2::new(260.0, 100.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let assert_style = |states: &ForcedStates, expected: TextOverflow| {
        let compilation = compile_html(markup, size, states, &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
        let node = compilation
            .element_by_scene_id("html:card")
            .expect("card element");
        assert_eq!(
            compilation.style(node).expect("card style").text_overflow,
            expected
        );
    };
    assert_style(&ForcedStates::new(), TextOverflow::Clip);
    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    assert_style(&hover, TextOverflow::Ellipsis);
    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    assert_style(&focus, TextOverflow::Ellipsis);
    let mut active = ForcedStates::new();
    active.insert_state("card", InteractionState::Active);
    assert_style(&active, TextOverflow::Clip);

    let (scene, host) = scene_with_html("text-overflow-states", markup, size);
    let cpu = renderer();
    let default = render_cpu(&cpu, &scene);
    let hovered = render_forced(&cpu, &scene, &host, hover.clone());
    let focused = render_forced(&cpu, &scene, &host, focus);
    let activated = render_forced(&cpu, &scene, &host, active);
    let mut hover_states = HtmlStates::new();
    hover_states.insert(host.clone(), hover);
    for frame in [&default, &hovered, &focused, &activated] {
        assert_no_text_overflow_diagnostics(frame);
    }
    assert_eq!(
        default.frame.pixels(),
        activated.frame.pixels(),
        "active state keeps explicit clip identical to default"
    );
    assert_eq!(
        hovered.frame.pixels(),
        focused.frame.pixels(),
        "hover and focus both switch to ellipsis"
    );
    assert_ne!(
        default.frame.pixels(),
        hovered.frame.pixels(),
        "hover ellipsis must change pixels"
    );
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    let default_ink = white_ink_bounds(&default.frame, region);
    let hover_ink = white_ink_bounds(&hovered.frame, region);
    let focus_ink = white_ink_bounds(&focused.frame, region);
    assert!(
        default_ink.1 > 126 + 20,
        "default clip overflows content right: {default_ink:?}"
    );
    assert!(
        hover_ink.1 <= 126 && focus_ink.1 <= 126,
        "forced ellipsis states clip at content right 126: hover {hover_ink:?}, focus {focus_ink:?}"
    );
    assert_gpu_parity(&scene, &default.frame, "text-overflow forced default");
    assert_gpu_parity_with_states(
        &scene,
        &hover_states,
        &hovered.frame,
        "text-overflow forced hover",
    );
}

#[test]
fn materialized_text_overflow_bakes_prefix_ellipsis_geometry_and_warning() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .box {
            position: absolute; left: 10px; background: #000000; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
        }
        #a { top: 10px; width: 110px; height: 30px; padding: 4px; border: 2px solid #00ff00; }
        #b { top: 70px; width: 90px; height: 30px; padding: 0; border: 0; letter-spacing: 2px; }
        #noop { top: 120px; width: 80px; height: 30px; overflow: visible; }
    </style><body>
        <div id="a" class="box">WWWWWWWWWWWWWW</div>
        <div id="b" class="box">HHHHHHHHHHHH</div>
        <div id="noop" class="box">KEEP THIS TEXT</div>
    </body>"#;
    let size = Vec2::new(320.0, 180.0);
    let compile_text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &compile_text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    let mut expected_texts = Vec::new();
    for scene_id in ["html:a", "html:b"] {
        let (plan, run, content) = expected_line_plan(&compilation, scene_id, &compile_text);
        assert!(plan.overflowing);
        assert!(plan.ellipsis.is_some());
        let line = &run.lines[0];
        let kept = plan.kept_bytes[0];
        assert!(kept > 0 && kept < line.text.len());
        let mut expected = line.text[..kept].to_string();
        expected.push_str(TEXT_OVERFLOW_ELLIPSIS);
        let measured = TestMeasurer { text: &compile_text }
            .measure(&expected, &run.style)
            .width;
        assert!(
            measured <= content.width + 0.05,
            "{scene_id}: baked text must fit content width {}: measured {measured}",
            content.width
        );
        let border = element_box(&compilation, scene_id).border_box();
        expected_texts.push((scene_id, expected, run, content, measured, border));
    }

    let (mut scene, host) = scene_with_html("text-overflow-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    let overflow_warnings: Vec<_> = warnings
        .iter()
        .filter(|warning| warning.code == "html_materialized_text_overflow_unsupported")
        .collect();
    assert_eq!(
        overflow_warnings.len(),
        2,
        "one warning per truncated text run (two truncated blocks, no-op excluded): {warnings:?}"
    );
    for warning in overflow_warnings {
        assert!(
            warning.message.contains("text-overflow: ellipsis"),
            "warning must name the field: {warning:?}"
        );
    }

    for (scene_id, expected, run, content, measured, border) in &expected_texts {
        let short = scene_id.trim_start_matches("html:");
        let node_id = format!("html:{short}:text-0");
        assert!(
            created.iter().any(|id| id.as_str() == node_id),
            "missing materialized text node {node_id}: {created:?}"
        );
        let node = scene.node(&id(&node_id)).expect("materialized text node");
        let NodeKind::Text {
            content: node_content,
            style,
            box_size,
        } = &node.kind
        else {
            panic!("expected text node {node_id}");
        };
        assert_eq!(node_content, expected, "{node_id}");
        assert!(
            node_content.ends_with(TEXT_OVERFLOW_ELLIPSIS),
            "{node_id} must end with baked U+2026"
        );
        assert!(
            node_content.len() < run.lines[0].text.len() + TEXT_OVERFLOW_ELLIPSIS.len(),
            "{node_id} must be truncated: {node_content}"
        );
        let box_size = match box_size {
            Some(TextBoxSize::Fixed(size)) => *size,
            other => panic!("expected fixed box size for {node_id}, got {other:?}"),
        };
        approx_tol(box_size.x, *measured, 0.1, &format!("{node_id} width"));
        approx(box_size.y, run.lines[0].rect.height.max(1.0));
        approx(node.transform.position.x, run.lines[0].rect.x - border.x);
        approx(node.transform.position.y, run.lines[0].rect.y - border.y);
        approx(style.letter_spacing, run.style.letter_spacing);
    }
    let noop = scene
        .node(&id("html:noop:text-0"))
        .expect("no-op materialized text node");
    let NodeKind::Text {
        content: noop_content,
        ..
    } = &noop.kind
    else {
        panic!("expected no-op text node");
    };
    assert_eq!(noop_content, "KEEP THIS TEXT");
    assert!(
        !created
            .iter()
            .any(|node_id| node_id.as_str().contains("noop:text-0-deco")),
        "unexpected decoration on no-op text"
    );

    let (appended_scene, _) = scene_with_html("text-overflow-materialize-appended", markup, size);
    let cpu = renderer();
    let materialized = render_cpu(&cpu, &scene);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_text_overflow_diagnostics(&materialized);
    let a_region = Rect::new(0.0, 0.0, 220.0, 60.0);
    let b_region = Rect::new(0.0, 62.0, 220.0, 55.0);
    let noop_region = Rect::new(0.0, 115.0, 320.0, 50.0);
    for (label, region) in [("a", a_region), ("b", b_region), ("noop", noop_region)] {
        let materialized_ink = white_ink_bounds(&materialized.frame, region);
        let appended_ink = white_ink_bounds(&appended.frame, region);
        assert_ink_bounds_close(materialized_ink, appended_ink, 3, &format!("{label} materialized vs appended"));
    }
    let a_ink = white_ink_bounds(&materialized.frame, a_region);
    let b_ink = white_ink_bounds(&materialized.frame, b_region);
    let noop_ink = white_ink_bounds(&materialized.frame, noop_region);
    assert!(
        a_ink.1 <= (10.0f32 + 2.0 + 4.0 + 110.0).ceil() as u32 + 1,
        "materialized a must stay inside content right 126: {a_ink:?}"
    );
    assert!(
        b_ink.1 <= (10.0f32 + 90.0).ceil() as u32 + 1,
        "materialized b must stay inside content right 100: {b_ink:?}"
    );
    assert!(
        noop_ink.1 > 90 + 20,
        "overflow visible no-op keeps full materialized text: {noop_ink:?}"
    );
    assert_gpu_parity(&scene, &materialized.frame, "text-overflow materialized");
    assert_gpu_parity(&appended_scene, &appended.frame, "text-overflow materialize appended");
}

#[test]
fn html_frame_semantic_export_emits_text_overflow_css_truncated_text_and_parity() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .box {
            position: absolute; left: 20px; width: 110px; height: 32px;
            background: #000000; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 22px; line-height: 28px;
            white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
        }
        #wrap { top: 10px; }
        #clip { top: 55px; text-overflow: clip; }
        #noop { top: 100px; overflow: visible; }
        #hover { top: 145px; text-overflow: clip; }
        #hover:hover { text-overflow: ellipsis; }
    </style><body>
        <div id="wrap" class="box">WWWWWWWWWWWWWW</div>
        <div id="clip" class="box">WWWWWWWWWWWWWW</div>
        <div id="noop" class="box">WWWWWWWWWWWWWW</div>
        <div id="hover" class="box">WWWWWWWWWWWWWW</div>
    </body>"#;
    let size = Vec2::new(280.0, 200.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let (plan, run, _content) = expected_line_plan(&compilation, "html:wrap", &text);
    assert!(plan.overflowing);
    let kept = plan.kept_bytes[0];
    let mut truncated = run.lines[0].text[..kept].to_string();
    truncated.push_str(TEXT_OVERFLOW_ELLIPSIS);
    let full_text = run.lines[0].text.clone();
    assert_ne!(truncated, full_text);

    let (scene, host) = scene_with_html("text-overflow-export", markup, size);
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
    assert!(
        !default
            .report
            .warnings
            .iter()
            .any(|warning| matches!(
                warning.code.as_str(),
                "html_compile_error"
                    | "html_invalid_value"
                    | "html_unsupported_value"
                    | "html_unsupported_property"
                    | "html_layout_fallback"
            )),
        "supported text-overflow export must not diagnose: {:?}",
        default.report.warnings
    );
    let wrap_style = element_style(&default.html, "html:wrap");
    assert!(
        wrap_style.contains("text-overflow:ellipsis;"),
        "wrap element must emit computed ellipsis CSS: {wrap_style}"
    );
    let noop_style = element_style(&default.html, "html:noop");
    assert!(
        noop_style.contains("text-overflow:ellipsis;"),
        "non-applicable block still emits computed text-overflow CSS: {noop_style}"
    );
    let clip_style = element_style(&default.html, "html:clip");
    assert!(
        !clip_style.contains("text-overflow"),
        "computed clip is the initial value and must not be emitted: {clip_style}"
    );
    let hover_style = element_style(&default.html, "html:hover");
    assert!(
        !hover_style.contains("text-overflow"),
        "default hover block has computed clip: {hover_style}"
    );
    let wrap_line = text_line_markup(&default.html, &truncated);
    assert!(
        wrap_line.contains(&format!(">{truncated}</div>")),
        "wrapped line must carry the baked truncated text: {wrap_line}"
    );
    assert!(
        !wrap_line.contains("text-overflow"),
        "flattened text line does not re-apply text-overflow CSS: {wrap_line}"
    );
    let full_occurrences = default.html.matches(&format!(">{full_text}</div>")).count();
    assert_eq!(
        full_occurrences, 3,
        "only clip/noop/hover blocks keep full text while wrap truncates: {}",
        default.html
    );
    let truncated_occurrences = default.html.matches(&format!(">{truncated}</div>")).count();
    assert_eq!(
        truncated_occurrences, 1,
        "only the wrap block truncates by default: {}",
        default.html
    );
    assert!(
        !default
            .report
            .node_parity
            .iter()
            .any(|entry| entry.node != "text-overflow-export"
                && entry
                    .features
                    .iter()
                    .any(|feature| feature.feature == "html.text_overflow")),
        "parity feature belongs to the host node: {:?}",
        default.report.node_parity
    );
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "text-overflow-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.text_overflow")
        .expect("html.text_overflow feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    for needle in [
        "text-overflow is emitted from computed CSS on flattened elements",
        "single-line v1 truncation",
        "overflow: hidden",
        "white-space: nowrap/pre",
        "kept prefix plus U+2026",
        "multi-value text-overflow",
        "blocks where v1 does not apply keep their full text",
    ] {
        assert!(
            feature.detail.contains(needle),
            "text-overflow parity detail missing {needle:?}: {}",
            feature.detail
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
    let hovered_hover_style = element_style(&hovered.html, "html:hover");
    assert!(
        hovered_hover_style.contains("text-overflow:ellipsis;"),
        "forced hover export must emit ellipsis CSS: {hovered_hover_style}"
    );
    assert_eq!(
        hovered.html.matches(&format!(">{truncated}</div>")).count(),
        2,
        "forced hover truncates the hover block in addition to wrap: {}",
        hovered.html
    );
    assert_eq!(
        hovered.html.matches(&format!(">{full_text}</div>")).count(),
        2,
        "only clip and noop keep full text under forced hover: {}",
        hovered.html
    );
    assert_ne!(default.html, hovered.html);

    let plain_markup = r#"<style>
        html, body { margin: 0; }
        #plain {
            position: absolute; left: 10px; top: 10px; width: 100px; height: 30px;
            background: #000000; color: #ffffff;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 26px;
            white-space: nowrap; overflow: hidden; text-overflow: clip;
        }
    </style><body><div id="plain">WWWWWWWWWW</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-text-overflow-export", plain_markup, size);
    let plain_export = cpu
        .export_html_frame(
            &plain_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("plain export");
    assert!(
        !plain_export.html.contains("text-overflow:"),
        "clip-only export must not emit text-overflow CSS: {}",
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
                .all(|feature| feature.feature != "html.text_overflow")),
        "clip-only export must not claim a text-overflow parity feature"
    );
}
