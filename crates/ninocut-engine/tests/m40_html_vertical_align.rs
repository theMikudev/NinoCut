//! M40 CSS vertical-align v1 engine integration: computed style to appended
//! rendering pixel geometry, super/baseline/forced-state layout shifts,
//! materialization warnings with baked line placement, semantic export
//! parity/feature reporting, typed diagnostics without fallback, and CPU/GPU
//! rendering parity.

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

fn text_runs(compilation: &Compilation) -> Vec<&ninocut_html::layout::TextRun> {
    compilation
        .layout
        .iter()
        .filter(|(_, layout_box)| layout_box.kind == BoxKind::Text)
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect()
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

fn assert_no_vertical_align_diagnostics(rendered: &RenderedFrame) {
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
            "supported vertical-align must not diagnose: {:?}",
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

fn semantic_feature(export: &ninocut_engine::HtmlFrameExport, host: &str) -> bool {
    export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == host)
        .map(|entry| {
            entry
                .features
                .iter()
                .any(|feature| feature.feature == "html.vertical_align")
        })
        .unwrap_or(false)
}

#[test]
fn vertical_align_appended_renders_forced_states_and_cpu_gpu_parity() {
    let markup = r#"<style>
        body { margin: 0; }
        #row {
            position: absolute; left: 40px; top: 30px; width: 260px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #00ff00; background: #000000; white-space: nowrap;
        }
        #target { vertical-align: super; }
        #target:hover { vertical-align: baseline; }
        #target:focus { vertical-align: middle; }
    </style><body><div id="row"><span id="base">AA</span><span id="target">BB</span></div></body>"#;
    let size = Vec2::new(360.0, 140.0);
    let text = Mutex::new(TextRenderer::new(font_book()));

    let default_compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        default_compilation.diagnostics.is_empty(),
        "{:?}",
        default_compilation.diagnostics.as_slice()
    );
    let default_base = run_exact(&default_compilation, "AA");
    let default_target = run_exact(&default_compilation, "BB");
    approx(
        default_target.lines[0].rect.y - default_base.lines[0].rect.y,
        -0.4 * 24.0,
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("target", InteractionState::Hover);
    let hovered_compilation = compile_html(markup, size, &hover, &text);
    assert!(
        hovered_compilation.diagnostics.is_empty(),
        "{:?}",
        hovered_compilation.diagnostics.as_slice()
    );
    let hovered_base = run_exact(&hovered_compilation, "AA");
    let hovered_target = run_exact(&hovered_compilation, "BB");
    approx(
        hovered_target.lines[0].rect.y - hovered_base.lines[0].rect.y,
        0.0,
    );

    let mut focus = ForcedStates::new();
    focus.insert_state("target", InteractionState::Focus);
    let focused_compilation = compile_html(markup, size, &focus, &text);
    assert!(
        focused_compilation.diagnostics.is_empty(),
        "{:?}",
        focused_compilation.diagnostics.as_slice()
    );
    let focused_base = run_exact(&focused_compilation, "AA");
    let focused_target = run_exact(&focused_compilation, "BB");
    let focused_diff = focused_target.lines[0].rect.y - focused_base.lines[0].rect.y;
    assert!(focused_diff.is_finite());
    assert!(
        (focused_diff - (-0.4 * 24.0)).abs() > 1.0 && focused_diff.abs() > 1.0,
        "focus middle must differ from both default super and hover baseline: {focused_diff}"
    );

    let (scene, host) = scene_with_html("vertical-align-render", markup, size);
    let cpu_renderer = renderer();
    let default_render = render_cpu(&cpu_renderer, &scene);
    assert_no_vertical_align_diagnostics(&default_render);
    assert_gpu_parity(&scene, &default_render.frame, "vertical-align default super");
    let hovered_render = render_forced(&cpu_renderer, &scene, &host, hover);
    assert_no_vertical_align_diagnostics(&hovered_render);
    let focused_render = render_forced(&cpu_renderer, &scene, &host, focus);
    assert_no_vertical_align_diagnostics(&focused_render);
    assert_ne!(
        default_render.frame.pixels(),
        hovered_render.frame.pixels(),
        "hover baseline must change rendered vertical placement"
    );
    assert_ne!(
        default_render.frame.pixels(),
        focused_render.frame.pixels(),
        "focus middle must change rendered vertical placement"
    );
    assert_ne!(
        hovered_render.frame.pixels(),
        focused_render.frame.pixels(),
        "hover and focus must render distinct vertical placement"
    );
}

#[test]
fn materialized_vertical_align_warns_once_and_bakes_line_placement() {
    let markup = r#"<style>
        body { margin: 0; }
        #row {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; background: #000000; white-space: nowrap;
        }
        #base { vertical-align: baseline; }
        #super { vertical-align: super; }
        #middle { vertical-align: middle; }
    </style><body><div id="row"><span id="base">AA</span><span id="super">BB</span><span id="middle">CC</span></div></body>"#;
    let size = Vec2::new(320.0, 160.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let base_run = run_exact(&compilation, "AA");
    let super_run = run_exact(&compilation, "BB");
    let middle_run = run_exact(&compilation, "CC");
    approx(
        super_run.lines[0].rect.y - base_run.lines[0].rect.y,
        -0.4 * 24.0,
    );

    let (mut scene, host) = scene_with_html("vertical-align-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert_eq!(
        warnings.len(),
        1,
        "multiple non-baseline inline boxes must emit one typed vertical-align warning: {warnings:?}"
    );
    assert_eq!(
        warnings[0].code,
        "html_materialized_vertical_align_unsupported",
        "{warnings:?}"
    );
    assert!(
        warnings[0].message.contains("vertical-align"),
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

    for (element_id, text_content, run) in [
        ("base", "AA", base_run),
        ("super", "BB", super_run),
        ("middle", "CC", middle_run),
    ] {
        let node_id = format!("html:{element_id}:text-0");
        assert!(
            created.iter().any(|created_id| created_id.as_str() == node_id),
            "missing materialized text node {node_id}: {created:?}"
        );
        let node = scene.node(&id(&node_id)).expect("materialized text node");
        let NodeKind::Text { content, .. } = &node.kind else {
            panic!("expected text node {node_id}");
        };
        assert_eq!(content.as_str(), text_content, "{node_id}");
        let span = element_box(&compilation, &format!("html:{element_id}"));
        let border = span.border_box();
        let line = &run.lines[0];
        approx(node.transform.position.x, line.rect.x - border.x);
        approx(node.transform.position.y, line.rect.y - border.y);
    }

    let (appended_scene, _) = scene_with_html("vertical-align-appended", markup, size);
    let cpu_renderer = renderer();
    let appended = render_cpu(&cpu_renderer, &appended_scene);
    let materialized = render_cpu(&cpu_renderer, &scene);
    assert_no_vertical_align_diagnostics(&appended);
    assert_no_vertical_align_diagnostics(&materialized);
    let region = Rect::new(0.0, 0.0, size.x, size.y);
    let appended_ink = ink_bounds(&appended.frame, region);
    let materialized_ink = ink_bounds(&materialized.frame, region);
    assert_ink_bounds_close(
        materialized_ink,
        appended_ink,
        1,
        "materialized vertical-align baked placement",
    );
}

#[test]
fn baseline_vertical_align_materializes_without_warning() {
    let markup = r#"<style>
        body { margin: 0; }
        #row {
            position: absolute; left: 20px; top: 20px; width: 240px;
            font-family: 'Noto Sans'; font-size: 24px; line-height: 32px;
            color: #ffffff; background: #000000; white-space: nowrap;
        }
        #base { vertical-align: baseline; }
    </style><body><div id="row"><span id="base">AA</span><span id="unset">BB</span></div></body>"#;
    let size = Vec2::new(320.0, 140.0);
    let text = Mutex::new(TextRenderer::new(font_book()));
    let compilation = compile_html(markup, size, &ForcedStates::new(), &text);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let base_y = run_exact(&compilation, "AA").lines[0].rect.y;
    approx(run_exact(&compilation, "BB").lines[0].rect.y, base_y);

    let (mut scene, host) = scene_with_html("vertical-align-baseline-materialize", markup, size);
    let materialize_text = Mutex::new(TextRenderer::new(font_book()));
    let (created, warnings) =
        materialize_html_report(&mut scene, &host, &materialize_text).expect("materialize HTML");
    assert!(
        warnings.is_empty(),
        "baseline/unset vertical-align must materialize without warnings: {warnings:?}"
    );
    for element_id in ["base", "unset"] {
        assert!(
            created
                .iter()
                .any(|created_id| created_id.as_str() == format!("html:{element_id}:text-0")),
            "missing baseline materialized text node for {element_id}: {created:?}"
        );
    }
    let rendered = render_cpu(&renderer(), &scene);
    assert_no_vertical_align_diagnostics(&rendered);
}

#[test]
fn html_frame_semantic_export_emits_vertical_align_feature_and_forced_states() {
    let size = Vec2::new(260.0, 200.0);
    let markup = r#"<style>
        body { margin: 0; }
        .row {
            position: absolute; left: 0; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0);
        }
        #base { top: 0; }
        #super { top: 60px; }
        #super-target { vertical-align: super; }
    </style><body><div id="base" class="row"><span>AA</span><span>BB</span></div><div id="super" class="row"><span>AA</span><span id="super-target">BB</span></div></body>"#;
    let (scene, _) = scene_with_html("vertical-align-export", markup, size);
    let cpu_renderer = renderer();
    let export = cpu_renderer
        .export_html_frame(
            &scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default export");
    let host_parity = export
        .report
        .node_parity
        .iter()
        .find(|entry| entry.node == "vertical-align-export")
        .expect("host parity");
    let feature = host_parity
        .features
        .iter()
        .find(|feature| feature.feature == "html.vertical_align")
        .expect("html.vertical_align feature");
    assert_eq!(feature.parity, HtmlParity::Approximate);
    for needle in [
        "vertical-align is applied during NinoCut inline layout",
        "baked into flattened text-line and element box placement",
        "0.8em/0.2em parent content-area",
        "0.25em x-height",
        "browser baseline metrics",
    ] {
        assert!(
            feature.detail.contains(needle),
            "parity detail must mention {needle:?}: {}",
            feature.detail
        );
    }

    let plain_markup = r#"<style>
        body { margin: 0; }
        #plain {
            position: absolute; left: 0; top: 0; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0);
        }
        #plain-target { vertical-align: baseline; }
    </style><body><div id="plain"><span id="plain-target">AA</span><span>BB</span></div></body>"#;
    let (plain_scene, _) = scene_with_html("plain-vertical-align-export", plain_markup, size);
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
        !semantic_feature(&plain_export, "plain-vertical-align-export"),
        "baseline/unset vertical-align must not claim an approximate feature"
    );
    assert!(
        plain_export
            .report
            .node_parity
            .iter()
            .all(|entry| entry
                .features
                .iter()
                .all(|feature| feature.feature != "html.vertical_align")),
        "baseline/unset export must not report html.vertical_align anywhere"
    );

    let forced_markup = r#"<style>
        body { margin: 0; }
        #row {
            position: absolute; left: 0; top: 0; width: 220px;
            font-family: 'Noto Sans'; font-size: 20px; line-height: 28px;
            color: rgb(0, 0, 0);
        }
        #target { vertical-align: baseline; }
        #target:hover { vertical-align: super; }
        #target:focus { vertical-align: sub; }
    </style><body><div id="row"><span id="base">AA</span><span id="target">BB</span></div></body>"#;
    let (forced_scene, forced_host) =
        scene_with_html("forced-vertical-align-export", forced_markup, size);
    let default_forced = cpu_renderer
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &HtmlStates::new(),
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("default forced export");
    assert!(
        !semantic_feature(&default_forced, "forced-vertical-align-export"),
        "unforced baseline must not emit html.vertical_align"
    );

    let mut hover = ForcedStates::new();
    hover.insert_state("target", InteractionState::Hover);
    let mut states = HtmlStates::new();
    states.insert(forced_host.clone(), hover);
    let hovered = cpu_renderer
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("hovered export");
    assert!(
        semantic_feature(&hovered, "forced-vertical-align-export"),
        "hover super must emit html.vertical_align"
    );

    let mut focus = ForcedStates::new();
    focus.insert_state("target", InteractionState::Focus);
    states.insert(forced_host, focus);
    let focused = cpu_renderer
        .export_html_frame(
            &forced_scene,
            &AssetMap::new(),
            &states,
            &[],
            HtmlFrameExportOptions::new(0, rate()),
        )
        .expect("focused export");
    assert!(
        semantic_feature(&focused, "forced-vertical-align-export"),
        "focus sub must emit html.vertical_align"
    );
    assert_ne!(
        hovered.html, focused.html,
        "hover super and focus sub must bake distinct exported geometry"
    );
}
