//! M40 CSS \`list-style\` v1 engine integration: marker painting for bullet and
//! counter families with list-item color/font, outside/inside geometry, none,
//! ordered/nested numbering, forced states, fallback warnings, materialized
//! marker text nodes, semantic HTML frame export CSS/marker markup/parity, and
//! CPU/GPU parity.

use std::sync::Mutex;

use ninocut_core::{Color, FrameRate, NodeId, Rect, Vec2};
use ninocut_engine::{
    materialize_html_report, AssetMap, ForcedStates, HtmlFrameExport, HtmlFrameExportOptions,
    HtmlParity, HtmlStates, InteractionState, RenderOptions, RenderedFrame, SceneRenderer,
};
use ninocut_html::layout::{
    BoxId, BoxKind, ListMarker, TextMeasurer, TextMetrics, TextRun,
};
use ninocut_html::style::{ListStylePosition, TextStyle as HtmlTextStyle};
use ninocut_html::{Compilation, CompileOptions, Size};
use ninocut_render::{Backend, Frame};
use ninocut_scene::{Node, NodeKind, Scene, TextBoxSize};
use ninocut_text::{
    FontBook, FontStyle as TextFontStyle, FontWeight, TextAlign as CrateTextAlign, TextRenderer,
    TextStyle as CrateTextStyle,
};

const BULLET: &str = "\u{2022}";
const CIRCLE: &str = "\u{25E6}";
const SQUARE: &str = "\u{25AA}";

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
    forced: &ForcedStates,
) -> RenderedFrame {
    let mut states = HtmlStates::new();
    states.insert(host.clone(), forced.clone());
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

fn assert_no_list_diagnostics(rendered: &RenderedFrame) {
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
            "supported list-style must not diagnose: {:?}",
            rendered.warnings
        );
    }
}

fn assert_no_list_export_warnings(export: &HtmlFrameExport) {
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
            "supported list-style export must not diagnose: {:?}",
            export.report.warnings
        );
    }
}

fn assert_no_list_materialize_warnings(warnings: &[ninocut_engine::RenderWarning]) {
    for warning in warnings {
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
            "supported list-style materialization must not diagnose: {warnings:?}"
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

fn red_ink_count(frame: &Frame, region: Rect) -> u32 {
    let (x0, y0, x1, y1) = region_bounds(frame, region);
    let mut count = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 110 && pixel[1] < 90 && pixel[2] < 90 {
                count += 1;
            }
        }
    }
    count
}

fn red_ink_bounds(frame: &Frame, region: Rect) -> (u32, u32, u32, u32) {
    let (x0, y0, x1, y1) = region_bounds(frame, region);
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in y0..y1 {
        for x in x0..x1 {
            let pixel = frame.pixel(x, y).expect("pixel inside frame");
            if pixel[0] > 110 && pixel[1] < 90 && pixel[2] < 90 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    assert!(
        min_x != u32::MAX,
        "expected visible red marker ink inside {region:?}"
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

fn assert_region_pixels_equal(frame: &Frame, left: Rect, right: Rect, label: &str) {
    let (lx0, ly0, lx1, ly1) = region_bounds(frame, left);
    let (rx0, ry0, rx1, ry1) = region_bounds(frame, right);
    assert_eq!(lx1 - lx0, rx1 - rx0, "{label}: region width");
    assert_eq!(ly1 - ly0, ry1 - ry0, "{label}: region height");
    for dy in 0..(ly1 - ly0) {
        for dx in 0..(lx1 - lx0) {
            let left_pixel = frame.pixel(lx0 + dx, ly0 + dy).expect("left pixel");
            let right_pixel = frame.pixel(rx0 + dx, ry0 + dy).expect("right pixel");
            assert_eq!(
                left_pixel, right_pixel,
                "{label}: pixel ({dx},{dy}) differs: {left_pixel:?} vs {right_pixel:?}"
            );
        }
    }
}

fn marker_crop(marker: &ListMarker) -> Rect {
    Rect::new(
        marker.rect.x - 1.0,
        marker.rect.y - 1.0,
        marker.rect.width + 2.0,
        marker.rect.height + 2.0,
    )
}

fn assert_marker(marker: Option<&ListMarker>, text: &str, position: ListStylePosition) -> ListMarker {
    let marker = marker.expect("expected marker");
    assert_eq!(marker.text, text);
    assert_eq!(marker.position, position);
    marker.clone()
}

fn element_style(html: &str, scene_id: &str) -> String {
    let marker = format!("data-ninocut-id=\"{scene_id}\"");
    let start = html
        .find(&marker)
        .unwrap_or_else(|| panic!("missing element marker {marker} in {html}"));
    attr_value(&html[start..], "style").to_owned()
}

fn attr_value<'a>(fragment: &'a str, name: &str) -> &'a str {
    let needle = format!("{name}=\"");
    let start = fragment
        .find(&needle)
        .unwrap_or_else(|| panic!("missing attribute {name} in {fragment}"))
        + needle.len();
    let rest = &fragment[start..];
    let end = rest.find('"').expect("attribute end");
    &rest[..end]
}

fn marker_markup<'a>(html: &'a str, parent_id: &str) -> &'a str {
    let parent_attr = format!("data-parent-ninocut-id=\"{parent_id}\"");
    let marker_attr = "data-part=\"html-marker\"";
    let mut search = 0usize;
    while let Some(relative) = html[search..].find(marker_attr) {
        let position = search + relative;
        let start = html[..position]
            .rfind("<div ")
            .expect("marker div start");
        let end = position
            + html[position..]
                .find("</div>")
                .expect("marker div end")
            + "</div>".len();
        let chunk = &html[start..end];
        if chunk.contains(&parent_attr) {
            return chunk;
        }
        search = end;
    }
    panic!("missing marker for {parent_id} in {html}");
}

#[test]
fn list_markers_render_bullet_and_counter_families_with_color_and_font_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; width: 240px; margin: 0;
            padding: 0 0 0 110px; color: #ff0000; font-family: 'Noto Sans';
            font-size: 20px; line-height: 24px; list-style-position: outside;
        }
        .row li { margin: 0; padding: 0; }
        .row .text { color: #ffffff; }
        #disc { top: 10px; list-style-type: disc; }
        #circle { top: 40px; list-style-type: circle; }
        #square { top: 70px; list-style-type: square; }
        #decimal { top: 100px; list-style-type: decimal; }
        #leading-zero { top: 130px; list-style-type: decimal-leading-zero; }
        #lower-alpha { top: 160px; list-style-type: lower-alpha; }
        #upper-alpha { top: 190px; list-style-type: upper-alpha; }
        #lower-roman { top: 220px; list-style-type: lower-roman; }
        #upper-roman { top: 250px; list-style-type: upper-roman; }
    </style><body>
        <ul id="disc" class="row"><li id="disc-item"><span class="text">Item</span></li></ul>
        <ul id="circle" class="row"><li id="circle-item"><span class="text">Item</span></li></ul>
        <ul id="square" class="row"><li id="square-item"><span class="text">Item</span></li></ul>
        <ol id="decimal" class="row"><li id="decimal-item"><span class="text">Item</span></li></ol>
        <ol id="leading-zero" class="row" start="9"><li id="leading-zero-item"><span class="text">Item</span></li></ol>
        <ol id="lower-alpha" class="row" start="2"><li id="lower-alpha-item"><span class="text">Item</span></li></ol>
        <ol id="upper-alpha" class="row" start="27"><li id="upper-alpha-item"><span class="text">Item</span></li></ol>
        <ol id="lower-roman" class="row" start="4"><li id="lower-roman-item"><span class="text">Item</span></li></ol>
        <ol id="upper-roman" class="row" start="4"><li id="upper-roman-item"><span class="text">Item</span></li></ol>
    </body>"#;
    let size = Vec2::new(400.0, 300.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let (scene, _) = scene_with_html("list-marker-families", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_list_diagnostics(&rendered);

    for (item_id, expected) in [
        ("disc-item", BULLET),
        ("circle-item", CIRCLE),
        ("square-item", SQUARE),
        ("decimal-item", "1."),
        ("leading-zero-item", "09."),
        ("lower-alpha-item", "b."),
        ("upper-alpha-item", "AA."),
        ("lower-roman-item", "iv."),
        ("upper-roman-item", "IV."),
    ] {
        let scene_id = format!("html:{item_id}");
        let layout_box = element_box(&compilation, &scene_id);
        let marker = assert_marker(
            layout_box.marker.as_ref(),
            expected,
            ListStylePosition::Outside,
        );
        assert!(marker.rect.width > 0.0 && marker.rect.height > 0.0);
        let crop = marker_crop(&marker);
        assert!(
            red_ink_count(&rendered.frame, crop) > 0,
            "{item_id}: marker glyph must render red inside {crop:?}"
        );
        assert_eq!(
            white_ink_count(&rendered.frame, crop),
            0,
            "{item_id}: marker crop must not contain white item text"
        );
        let content = layout_box.content;
        let text_region = Rect::new(content.x, content.y, content.width, 24.0);
        assert!(
            white_ink_count(&rendered.frame, text_region) > 0,
            "{item_id}: white item text must render inside content box {text_region:?}"
        );
        assert_eq!(
            red_ink_count(&rendered.frame, text_region),
            0,
            "{item_id}: outside marker must stay out of content box"
        );
    }
    assert_gpu_parity(&scene, &rendered.frame, "list marker families");
}

#[test]
fn inside_outside_and_none_markers_change_painted_layout_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        ol {
            position: absolute; left: 20px; width: 58px; margin: 0; padding: 0;
            color: #ff0000; font-family: 'Noto Sans'; font-size: 20px;
            line-height: 24px; list-style-type: decimal;
        }
        li { margin: 0; padding: 0; }
        .text { color: #ffffff; }
        #outside { top: 10px; padding-left: 80px; list-style-position: outside; }
        #inside { top: 60px; list-style-position: inside; }
        #none { top: 120px; list-style-position: outside; list-style-type: none; }
    </style><body>
        <ol id="outside" start="10"><li id="outside-item"><span class="text">Hello</span></li></ol>
        <ol id="inside" start="10"><li id="inside-item"><span class="text">Hello</span></li></ol>
        <ol id="none" start="10"><li id="none-item"><span class="text">Hello</span></li></ol>
    </body>"#;
    let size = Vec2::new(260.0, 170.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let outside_box = element_box(&compilation, "html:outside-item");
    let inside_box = element_box(&compilation, "html:inside-item");
    let none_box = element_box(&compilation, "html:none-item");
    let outside_marker = assert_marker(
        outside_box.marker.as_ref(),
        "10.",
        ListStylePosition::Outside,
    );
    let inside_marker = assert_marker(
        inside_box.marker.as_ref(),
        "10.",
        ListStylePosition::Inside,
    );
    assert!(none_box.marker.is_none());
    approx(outside_box.content.height, 24.0);
    approx(none_box.content.height, 24.0);
    approx(inside_box.content.height, 48.0);
    approx(inside_marker.rect.x, inside_box.content.x);
    assert!(inside_marker.rect.width > 0.0);
    let none_run = first_text_run(&compilation, "html:none-item");
    let inside_run = first_text_run(&compilation, "html:inside-item");
    assert_eq!(none_run.lines.len(), 1);
    assert_eq!(inside_run.lines.len(), 1);
    approx(
        inside_run.lines[0].rect.y - inside_box.content.y,
        24.0,
    );
    approx(none_run.lines[0].rect.y - none_box.content.y, 0.0);

    let (scene, _) = scene_with_html("list-inside-outside", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_list_diagnostics(&rendered);

    let outside_crop = marker_crop(&outside_marker);
    let inside_crop = marker_crop(&inside_marker);
    assert!(
        red_ink_count(&rendered.frame, outside_crop) > 0,
        "outside marker must render in the gutter"
    );
    assert_eq!(
        red_ink_count(
            &rendered.frame,
            Rect::new(
                outside_box.content.x,
                outside_box.content.y,
                outside_box.content.width,
                24.0,
            )
        ),
        0,
        "outside marker must not enter the content box"
    );
    let outside_text = Rect::new(outside_box.content.x, outside_box.content.y, 58.0, 24.0);
    let none_text = Rect::new(none_box.content.x, none_box.content.y, 58.0, 24.0);
    assert!(white_ink_count(&rendered.frame, outside_text) > 0);
    assert_eq!(red_ink_count(&rendered.frame, none_text), 0);
    assert!(white_ink_count(&rendered.frame, none_text) > 0);
    assert_region_pixels_equal(
        &rendered.frame,
        outside_text,
        none_text,
        "outside marker must not change item text painting",
    );

    assert!(
        red_ink_count(&rendered.frame, inside_crop) > 0,
        "inside marker must render at the start of the content box"
    );
    let inside_red = red_ink_bounds(&rendered.frame, inside_crop);
    assert!(
        inside_red.1 < 20 + 58,
        "inside marker must stay inside the list content box: {inside_red:?}"
    );
    let inside_region = Rect::new(inside_box.content.x, inside_box.content.y, 58.0, 48.0);
    let inside_white = white_ink_bounds(&rendered.frame, inside_region);
    let none_white = white_ink_bounds(&rendered.frame, none_text);
    let inside_relative_top = inside_white.2 - 60;
    let none_relative_top = none_white.2 - 120;
    assert!(
        inside_relative_top >= none_relative_top + 15,
        "inside marker must push the first line of text to the second line: inside top {inside_relative_top}, none top {none_relative_top}"
    );
    assert!(
        inside_red.3 < 60 + 24,
        "inside marker must stay on the first line: {inside_red:?}"
    );
    assert_gpu_parity(&scene, &rendered.frame, "list inside outside none");
}

#[test]
fn ordered_nested_and_attribute_numbering_renders_distinct_markers_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #outer {
            position: absolute; left: 20px; top: 10px; width: 220px; margin: 0;
            padding: 0 0 0 110px; color: #ff0000; font-family: 'Noto Sans';
            font-size: 20px; line-height: 24px; list-style-type: decimal;
            list-style-position: outside;
        }
        #outer li { margin: 0; padding: 0; }
        #inner {
            width: 120px; margin: 0; padding: 0 0 0 60px; color: #ff0000;
            list-style-type: upper-alpha; list-style-position: outside;
        }
        #inner li { margin: 0; padding: 0; }
        .text { color: #ffffff; }
    </style><body>
        <ol id="outer" start="9">
            <li id="outer-9"><span class="text">Nine</span></li>
            <li id="outer-10"><span class="text">Ten</span><ol id="inner" start="2"><li id="inner-b"><span class="text">Bee</span></li></ol></li>
            <li id="outer-11" value="11"><span class="text">Eleven</span></li>
        </ol>
    </body>"#;
    let size = Vec2::new(380.0, 130.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let outer_9 = element_box(&compilation, "html:outer-9");
    let outer_10 = element_box(&compilation, "html:outer-10");
    let inner_box = element_box(&compilation, "html:inner-b");
    let outer_11 = element_box(&compilation, "html:outer-11");
    let marker_9 = assert_marker(outer_9.marker.as_ref(), "9.", ListStylePosition::Outside);
    let marker_10 = assert_marker(outer_10.marker.as_ref(), "10.", ListStylePosition::Outside);
    let marker_b = assert_marker(inner_box.marker.as_ref(), "B.", ListStylePosition::Outside);
    let marker_11 = assert_marker(outer_11.marker.as_ref(), "11.", ListStylePosition::Outside);
    assert!(inner_box.content.x > outer_10.content.x);
    assert!(marker_b.rect.x > marker_10.rect.x);
    assert!(outer_11.content.y > outer_10.content.y);

    let (scene, _) = scene_with_html("list-ordered-nested", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert_no_list_diagnostics(&rendered);

    let bounds_9 = red_ink_bounds(&rendered.frame, marker_crop(&marker_9));
    let bounds_10 = red_ink_bounds(&rendered.frame, marker_crop(&marker_10));
    let bounds_b = red_ink_bounds(&rendered.frame, marker_crop(&marker_b));
    let bounds_11 = red_ink_bounds(&rendered.frame, marker_crop(&marker_11));
    let width_9 = bounds_9.1 - bounds_9.0;
    let width_10 = bounds_10.1 - bounds_10.0;
    assert!(
        width_10 >= width_9 + 4,
        "two-digit marker must paint wider than one-digit marker: 9 {bounds_9:?}, 10 {bounds_10:?}"
    );
    assert!(
        bounds_b.0 > bounds_9.0 && bounds_b.2 > bounds_9.2,
        "nested upper-alpha marker must paint farther right and lower than first outer marker: outer {bounds_9:?}, inner {bounds_b:?}"
    );
    assert!(
        bounds_11.0.abs_diff(bounds_10.0) <= 1 && bounds_11.2 > bounds_10.2,
        "third outer marker must align horizontally with the second and paint lower: 10 {bounds_10:?}, 11 {bounds_11:?}"
    );
    for (label, layout_box) in [
        ("outer-9", outer_9),
        ("outer-10", outer_10),
        ("inner-b", inner_box),
        ("outer-11", outer_11),
    ] {
        let region = Rect::new(
            layout_box.content.x,
            layout_box.content.y,
            layout_box.content.width.max(20.0),
            24.0,
        );
        assert!(
            white_ink_count(&rendered.frame, region) > 0,
            "{label}: item text must render white inside its content area"
        );
    }
    assert_gpu_parity(&scene, &rendered.frame, "list ordered nested");
}

#[test]
fn forced_list_style_states_switch_marker_type_position_and_visibility_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #state-list {
            position: absolute; left: 20px; top: 10px; width: 200px; margin: 0;
            padding: 0 0 0 80px; color: #ff0000; font-family: 'Noto Sans';
            font-size: 20px; line-height: 24px; list-style-type: disc;
            list-style-position: outside;
        }
        #state-list li { margin: 0; padding: 0; }
        #state-list:hover { list-style-type: upper-alpha; list-style-position: inside; }
        #state-list:focus { list-style-type: lower-roman; }
        #state-list:active { list-style-type: none; }
        .text { color: #ffffff; }
    </style><body>
        <ul id="state-list"><li id="state-item"><span class="text">Item</span></li></ul>
    </body>"#;
    let size = Vec2::new(320.0, 70.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let assert_style = |states: &ForcedStates,
                        expected_marker: Option<(&str, ListStylePosition)>| {
        let compilation = compile_html(markup, size, states, &text);
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
        let layout_box = element_box(&compilation, "html:state-item");
        match expected_marker {
            Some((marker_text, position)) => {
                assert_marker(layout_box.marker.as_ref(), marker_text, position);
            }
            None => assert!(layout_box.marker.is_none()),
        }
    };
    assert_style(&ForcedStates::new(), Some((BULLET, ListStylePosition::Outside)));
    let mut hover = ForcedStates::new();
    hover.insert_state("state-list", InteractionState::Hover);
    assert_style(&hover, Some(("A.", ListStylePosition::Inside)));
    let mut focus = ForcedStates::new();
    focus.insert_state("state-list", InteractionState::Focus);
    assert_style(&focus, Some(("i.", ListStylePosition::Outside)));
    let mut active = ForcedStates::new();
    active.insert_state("state-list", InteractionState::Active);
    assert_style(&active, None);

    let (scene, host) = scene_with_html("list-forced-states", markup, size);
    let cpu = renderer();
    let default = render_cpu(&cpu, &scene);
    let hovered = render_forced(&cpu, &scene, &host, &hover);
    let focused = render_forced(&cpu, &scene, &host, &focus);
    let activated = render_forced(&cpu, &scene, &host, &active);
    for frame in [&default, &hovered, &focused, &activated] {
        assert_no_list_diagnostics(frame);
        assert!(white_ink_count(&frame.frame, Rect::new(0.0, 0.0, 320.0, 70.0)) > 0);
    }
    let gutter = Rect::new(20.0, 10.0, 78.0, 28.0);
    let content = Rect::new(100.0, 10.0, 200.0, 28.0);
    let whole = Rect::new(0.0, 0.0, 320.0, 70.0);

    assert!(
        red_ink_count(&default.frame, gutter) > 0,
        "default bullet must paint in the outside gutter"
    );
    assert_eq!(red_ink_count(&default.frame, content), 0);

    assert_eq!(
        red_ink_count(&hovered.frame, gutter),
        0,
        "hover inside marker must leave the outside gutter"
    );
    assert!(
        red_ink_count(&hovered.frame, content) > 0,
        "hover inside marker must paint inside the content box"
    );

    assert!(
        red_ink_count(&focused.frame, gutter) > 0,
        "focus lower-roman marker must paint in the outside gutter"
    );
    assert_eq!(red_ink_count(&focused.frame, content), 0);
    assert_ne!(
        default.frame.pixels(),
        focused.frame.pixels(),
        "focus lower-roman marker text must change marker pixels"
    );

    assert_eq!(
        red_ink_count(&activated.frame, whole),
        0,
        "active list-style-type: none must remove marker ink"
    );
    assert!(
        white_ink_count(&activated.frame, content) > 0,
        "active none list must keep item text"
    );
    assert_ne!(default.frame.pixels(), hovered.frame.pixels());
    assert_ne!(default.frame.pixels(), activated.frame.pixels());

    let mut hover_states = HtmlStates::new();
    hover_states.insert(host.clone(), hover);
    let mut focus_states = HtmlStates::new();
    focus_states.insert(host.clone(), focus);
    let mut active_states = HtmlStates::new();
    active_states.insert(host, active);
    assert_gpu_parity(&scene, &default.frame, "list forced default");
    assert_gpu_parity_with_states(&scene, &hover_states, &hovered.frame, "list forced hover");
    assert_gpu_parity_with_states(&scene, &focus_states, &focused.frame, "list forced focus");
    assert_gpu_parity_with_states(&scene, &active_states, &activated.frame, "list forced active");
}

#[test]
fn unsupported_list_context_warns_and_omits_marker_ink_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #flex {
            position: absolute; left: 20px; top: 10px; display: flex;
            width: 180px; margin: 0; padding: 0 0 0 80px; color: #ff0000;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            list-style-type: disc; list-style-position: outside;
        }
        #flex li { margin: 0; padding: 0; }
        .text { color: #ffffff; }
    </style><body>
        <ul id="flex"><li id="flex-item"><span class="text">Item</span></li></ul>
    </body>"#;
    let size = Vec2::new(280.0, 70.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation
            .diagnostics
            .contains_code(ninocut_html::DiagnosticCode::LayoutFallback),
        "flex list item should report layout fallback: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(element_box(&compilation, "html:flex-item").marker.is_none());

    let (scene, _) = scene_with_html("list-unsupported-flex", markup, size);
    let cpu = renderer();
    let rendered = render_cpu(&cpu, &scene);
    assert!(
        !rendered.warnings.iter().any(|warning| matches!(
            warning.code.as_str(),
            "html_compile_error"
                | "html_invalid_value"
                | "html_unsupported_value"
                | "html_unsupported_property"
                | "html_text_error"
        )),
        "supported list-style values must not report unsupported diagnostics: {:?}",
        rendered.warnings
    );
    let fallback = rendered
        .warnings
        .iter()
        .find(|warning| warning.code == "html_layout_fallback")
        .unwrap_or_else(|| {
            panic!(
                "expected html_layout_fallback warning, got {:?}",
                rendered.warnings
            )
        });
    assert!(
        fallback.message.contains("li is outside a normal block container"),
        "unexpected fallback warning: {:?}",
        fallback
    );
    assert_eq!(
        red_ink_count(&rendered.frame, Rect::new(0.0, 0.0, size.x, size.y)),
        0,
        "unsupported flex list context must not paint a marker"
    );
    assert!(
        white_ink_count(&rendered.frame, Rect::new(100.0, 10.0, 180.0, 24.0)) > 0,
        "item text must still render"
    );
    assert_gpu_parity(&scene, &rendered.frame, "list unsupported flex");
}

#[test]
fn materialized_list_markers_create_text_nodes_with_marker_geometry_cpu_gpu() {
    let markup = r#"<style>
        html, body { margin: 0; }
        #outside-list {
            position: absolute; left: 20px; top: 10px; width: 200px;
            margin: 0; padding: 0 0 0 90px; color: #ff0000;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            list-style-type: upper-roman; list-style-position: outside;
        }
        #outside-list li { margin: 0; padding: 0; }
        #inside-list {
            position: absolute; left: 20px; top: 60px; width: 160px;
            margin: 0; padding: 0; color: #ff0000;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            list-style-type: lower-alpha; list-style-position: inside;
        }
        #inside-list li { margin: 0; padding: 0; }
        #none-list {
            position: absolute; left: 20px; top: 105px; width: 160px;
            margin: 0; padding: 0; color: #ff0000;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 24px;
            list-style-type: none; list-style-position: outside;
        }
        #none-list li { margin: 0; padding: 0; }
        .text { color: #ffffff; }
    </style><body>
        <ol id="outside-list" start="4"><li id="outside-item"><span class="text">alpha</span></li></ol>
        <ul id="inside-list"><li id="inside-item"><span class="text">beta</span></li></ul>
        <ul id="none-list"><li id="none-item"><span class="text">gamma</span></li></ul>
    </body>"#;
    let size = Vec2::new(340.0, 145.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let outside_box = element_box(&compilation, "html:outside-item");
    let inside_box = element_box(&compilation, "html:inside-item");
    let none_box = element_box(&compilation, "html:none-item");
    let outside_marker = assert_marker(
        outside_box.marker.as_ref(),
        "IV.",
        ListStylePosition::Outside,
    );
    let inside_marker = assert_marker(
        inside_box.marker.as_ref(),
        "a.",
        ListStylePosition::Inside,
    );
    assert!(none_box.marker.is_none());

    let (mut scene, host) = scene_with_html("list-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert_no_list_materialize_warnings(&warnings);
    for expected in [
        "html:outside-list",
        "html:outside-item",
        "html:outside-item:marker",
        "html:inside-list",
        "html:inside-item",
        "html:inside-item:marker",
        "html:none-list",
        "html:none-item",
    ] {
        assert!(
            created.iter().any(|node_id| node_id.as_str() == expected),
            "missing materialized node {expected}: {created:?}"
        );
    }
    assert!(
        !created
            .iter()
            .any(|node_id| node_id.as_str() == "html:none-item:marker"),
        "list-style-type: none must not materialize a marker node"
    );

    for (parent_id, marker_id, marker, border, expected_content, expected_position) in [
        (
            "html:outside-item",
            "html:outside-item:marker",
            &outside_marker,
            outside_box.border_box(),
            "IV.",
            ListStylePosition::Outside,
        ),
        (
            "html:inside-item",
            "html:inside-item:marker",
            &inside_marker,
            inside_box.border_box(),
            "a.",
            ListStylePosition::Inside,
        ),
    ] {
        let children = scene
            .children(&id(parent_id))
            .unwrap_or_else(|| panic!("missing materialized group {parent_id}"));
        assert!(
            children.iter().any(|child| child.as_str() == marker_id),
            "{marker_id} must be a child of {parent_id}: {children:?}"
        );
        let node = scene
            .node(&id(marker_id))
            .unwrap_or_else(|| panic!("missing materialized marker node {marker_id}"));
        let NodeKind::Text {
            content,
            style,
            box_size,
        } = &node.kind
        else {
            panic!("expected text node {marker_id}");
        };
        assert_eq!(content, expected_content);
        assert_eq!(marker.position, expected_position);
        let computed = compilation
            .style(
                compilation
                    .element_by_scene_id(parent_id)
                    .expect("parent element"),
            )
            .expect("parent computed style");
        let expected_text = computed.text_style();
        approx(style.font_size, 20.0);
        assert_eq!(style.font_weight, expected_text.font_weight);
        assert_eq!(style.color, expected_text.color);
        assert_eq!(
            style.font_family,
            expected_text
                .font_family
                .first()
                .cloned()
                .unwrap_or_else(|| "sans-serif".to_string())
        );
        assert_eq!(style.align, ninocut_scene::TextAlign::Left);
        let Some(TextBoxSize::Fixed(fixed)) = box_size else {
            panic!("expected fixed marker box size for {marker_id}, got {box_size:?}");
        };
        approx_tol(fixed.x, marker.rect.width.max(1.0), 0.01, &format!("{marker_id} width"));
        approx_tol(
            fixed.y,
            marker.rect.height.max(1.0),
            0.01,
            &format!("{marker_id} height"),
        );
        approx(
            node.transform.position.x,
            marker.rect.x - border.x,
        );
        approx(
            node.transform.position.y,
            marker.rect.y - border.y,
        );
    }

    let (appended_scene, _) = scene_with_html("list-materialize-appended", markup, size);
    let cpu = renderer();
    let materialized = render_cpu(&cpu, &scene);
    let appended = render_cpu(&cpu, &appended_scene);
    assert_no_list_diagnostics(&materialized);
    assert_no_list_diagnostics(&appended);

    let outside_band = Rect::new(0.0, 0.0, size.x, 50.0);
    let inside_band = Rect::new(0.0, 55.0, size.x, 45.0);
    let none_band = Rect::new(0.0, 100.0, size.x, 45.0);
    for (label, marker) in [("outside", &outside_marker), ("inside", &inside_marker)] {
        let crop = marker_crop(marker);
        assert!(red_ink_count(&appended.frame, crop) > 0, "{label} appended");
        assert!(red_ink_count(&materialized.frame, crop) > 0, "{label} materialized");
    }
    assert_eq!(red_ink_count(&appended.frame, none_band), 0);
    assert_eq!(red_ink_count(&materialized.frame, none_band), 0);
    assert_ink_bounds_close(
        red_ink_bounds(&materialized.frame, outside_band),
        red_ink_bounds(&appended.frame, outside_band),
        3,
        "outside materialized vs appended marker",
    );
    assert_ink_bounds_close(
        red_ink_bounds(&materialized.frame, inside_band),
        red_ink_bounds(&appended.frame, inside_band),
        3,
        "inside materialized vs appended marker",
    );
    assert_ink_bounds_close(
        white_ink_bounds(&materialized.frame, outside_band),
        white_ink_bounds(&appended.frame, outside_band),
        3,
        "outside materialized vs appended text",
    );
    assert_ink_bounds_close(
        white_ink_bounds(&materialized.frame, inside_band),
        white_ink_bounds(&appended.frame, inside_band),
        3,
        "inside materialized vs appended text",
    );
    assert_ink_bounds_close(
        white_ink_bounds(&materialized.frame, none_band),
        white_ink_bounds(&appended.frame, none_band),
        3,
        "none materialized vs appended text",
    );
    assert_gpu_parity(&scene, &materialized.frame, "list materialized");
    assert_gpu_parity(&appended_scene, &appended.frame, "list materialize appended");
}

#[test]
fn html_frame_semantic_export_emits_list_style_css_markers_and_parity() {
    let markup = r#"<style>
        html, body { margin: 0; }
        .list {
            position: absolute; left: 20px; width: 200px; margin: 0;
            padding: 0 0 0 80px; color: #ff0000; font-family: 'Noto Sans';
            font-size: 20px; line-height: 24px;
        }
        .list li { margin: 0; padding: 0; }
        #default-list { top: 10px; list-style-type: disc; list-style-position: outside; }
        #circle-list { top: 45px; list-style-type: circle; }
        #custom-list {
            top: 80px; list-style-type: upper-roman; list-style-position: inside;
            opacity: 0.5; color: #00ff00;
        }
        #hidden-list {
            top: 115px; list-style-type: square; list-style-position: inside;
            visibility: hidden; color: #0000ff;
        }
        #hover-list { top: 150px; list-style-type: disc; list-style-position: outside; }
        #hover-list:hover { list-style-type: upper-alpha; list-style-position: inside; }
    </style><body>
        <ul id="default-list" class="list"><li id="default-item">One</li></ul>
        <ul id="circle-list" class="list"><li id="circle-item">Two</li></ul>
        <ol id="custom-list" class="list" start="4"><li id="custom-item">Three</li></ol>
        <ul id="hidden-list" class="list"><li id="hidden-item">Four</li></ul>
        <ul id="hover-list" class="list"><li id="hover-item">Five</li></ul>
    </body>"#;
    let size = Vec2::new(320.0, 200.0);
    let (scene, host) = scene_with_html("list-export", markup, size);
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
    assert_no_list_export_warnings(&default);

    let default_list_style = element_style(&default.html, "html:default-list");
    assert!(!default_list_style.contains("list-style"), "{default_list_style}");
    let default_item_style = element_style(&default.html, "html:default-item");
    assert!(!default_item_style.contains("list-style"), "{default_item_style}");
    let circle_style = element_style(&default.html, "html:circle-list");
    assert!(circle_style.contains("list-style-type:circle;"), "{circle_style}");
    assert!(
        !circle_style.contains("list-style-position"),
        "outside is initial and must not be emitted: {circle_style}"
    );
    let custom_style = element_style(&default.html, "html:custom-list");
    assert!(
        custom_style.contains("list-style-type:upper-roman;"),
        "{custom_style}"
    );
    assert!(
        custom_style.contains("list-style-position:inside;"),
        "{custom_style}"
    );
    assert!(custom_style.contains("opacity:0.5;"), "{custom_style}");
    let hidden_style = element_style(&default.html, "html:hidden-list");
    assert!(
        hidden_style.contains("list-style-type:square;"),
        "{hidden_style}"
    );
    assert!(
        hidden_style.contains("list-style-position:inside;"),
        "{hidden_style}"
    );
    assert!(hidden_style.contains("visibility:hidden;"), "{hidden_style}");
    let hover_style = element_style(&default.html, "html:hover-list");
    assert!(!hover_style.contains("list-style"), "{hover_style}");

    let default_marker = marker_markup(&default.html, "html:default-item");
    assert!(default_marker.starts_with("<div data-part=\"html-marker\" data-source-tag=\"marker\" data-list-style-position=\"outside\""));
    assert!(default_marker.contains("data-parent-ninocut-id=\"html:default-item\""));
    assert!(!attr_value(default_marker, "data-dom-path").is_empty());
    assert!(default_marker.ends_with(&format!(">{BULLET}</div>")), "{default_marker}");
    let default_marker_style = attr_value(default_marker, "style");
    for needle in [
        "position:absolute;left:0;top:0;",
        "box-sizing:border-box;display:block;overflow:visible;",
        "transform-origin:0 0;transform:matrix(",
        "opacity:1;visibility:visible;",
        "font-family:&quot;Noto Sans&quot;;",
        "font-size:20px;",
        "font-weight:400;",
        "font-style:normal;",
        "letter-spacing:0px;word-spacing:0px;",
        "color:rgba(255, 0, 0, 1);",
        "text-align:left;text-indent:0px;white-space:pre;",
    ] {
        assert!(
            default_marker_style.contains(needle),
            "default marker style missing {needle:?}: {default_marker_style}"
        );
    }

    let circle_marker = marker_markup(&default.html, "html:circle-item");
    assert!(circle_marker.contains("data-list-style-position=\"outside\""));
    assert!(circle_marker.ends_with(&format!(">{CIRCLE}</div>")), "{circle_marker}");
    let custom_marker = marker_markup(&default.html, "html:custom-item");
    assert!(custom_marker.contains("data-list-style-position=\"inside\""));
    assert!(custom_marker.ends_with(">IV.</div>"), "{custom_marker}");
    let custom_marker_style = attr_value(custom_marker, "style");
    for needle in [
        "opacity:0.5;visibility:visible;",
        "color:rgba(0, 255, 0, 1);",
    ] {
        assert!(
            custom_marker_style.contains(needle),
            "custom marker style missing {needle:?}: {custom_marker_style}"
        );
    }
    let hidden_marker = marker_markup(&default.html, "html:hidden-item");
    assert!(hidden_marker.contains("data-list-style-position=\"inside\""));
    assert!(hidden_marker.ends_with(&format!(">{SQUARE}</div>")), "{hidden_marker}");
    assert!(
        attr_value(hidden_marker, "style").contains("visibility:hidden;"),
        "{hidden_marker}"
    );
    let hover_marker = marker_markup(&default.html, "html:hover-item");
    assert!(hover_marker.contains("data-list-style-position=\"outside\""));
    assert!(hover_marker.ends_with(&format!(">{BULLET}</div>")), "{hover_marker}");

    assert!(
        !default
            .report
            .node_parity
            .iter()
            .any(|entry| entry.node != "list-export"
                && entry.features.iter().any(|feature| feature.feature == "html.list_style"
                    || feature.feature == "html.text")),
        "parity features belong to the host node: {:?}",
        default.report.node_parity
    );
    let host_parity = default
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "list-export")
        .expect("host parity");
    let list_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.list_style")
        .expect("html.list_style feature");
    assert_eq!(list_feature.parity, HtmlParity::Approximate);
    for needle in [
        "list-style-type and list-style-position are emitted from computed style on flattened elements",
        "generated list markers",
        "U+2022/U+25E6/U+25AA",
        "deterministic decimal, alphabetic, and Roman counters",
        "ol start and li value",
        "separate absolutely positioned flattened marker text elements",
        "browser ::marker typography",
    ] {
        assert!(
            list_feature.detail.contains(needle),
            "html.list_style parity detail missing {needle:?}: {}",
            list_feature.detail
        );
    }
    let text_feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.text")
        .expect("html.text feature from markers");
    assert_eq!(text_feature.parity, HtmlParity::Approximate);

    let mut forced = ForcedStates::new();
    forced.insert_state("hover-list", InteractionState::Hover);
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
    assert_no_list_export_warnings(&hovered);
    let hovered_style = element_style(&hovered.html, "html:hover-list");
    assert!(
        hovered_style.contains("list-style-type:upper-alpha;"),
        "{hovered_style}"
    );
    assert!(
        hovered_style.contains("list-style-position:inside;"),
        "{hovered_style}"
    );
    let hovered_marker = marker_markup(&hovered.html, "html:hover-item");
    assert!(hovered_marker.contains("data-list-style-position=\"inside\""));
    assert!(hovered_marker.ends_with(">A.</div>"), "{hovered_marker}");
    assert_ne!(hover_marker, hovered_marker);
    assert_ne!(default.html, hovered.html);

    let plain_markup = r#"<style>
        html, body { margin: 0; }
        #plain {
            position: absolute; left: 10px; top: 10px; width: 80px; height: 24px;
            color: #ffffff; font-family: 'Noto Sans'; font-size: 20px;
            line-height: 24px;
        }
    </style><body><div id="plain">Plain</div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-list-export", plain_markup, size);
    let plain = cpu
        .export_html_frame(
            &plain_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("plain export");
    assert_no_list_export_warnings(&plain);
    assert!(!plain.html.contains("data-part=\"html-marker\""));
    assert!(!plain.html.contains("list-style"));
    assert!(
        !plain
            .report
            .node_parity
            .iter()
            .any(|entry| entry.features.iter().any(|feature| feature.feature == "html.list_style")),
        "plain document must not add html.list_style parity: {:?}",
        plain.report.node_parity
    );
}
