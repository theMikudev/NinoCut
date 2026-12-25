//! M40 layout clamping for negative and non-finite measured text widths:
//! public `compile()` path with the deterministic measurer under negative
//! letter-spacing/word-spacing across white-space modes, auto-width,
//! absolutely positioned, inline-block, flex, and grid sizing.

use ninocut_html::{
    compile, compile_with_measurer, Compilation, CompileOptions, DeterministicTextMeasurer,
    LayoutBox, NodeId, Size, TextMeasurer, TextMetrics, TextStyle, TextRun,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn compile_html(html: &str, css: &str) -> Compilation {
    compile(html, &[css], &options()).expect("compile")
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn layout_box<'a>(compilation: &'a Compilation, id: &str) -> &'a LayoutBox {
    compilation
        .layout_box(element(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn first_text_run_from<'a>(
    compilation: &'a Compilation,
    layout_box: &'a LayoutBox,
) -> Option<&'a TextRun> {
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            return Some(run);
        }
    }
    for child in &layout_box.children {
        if let Some(layout_box) = compilation.layout.get(*child) {
            if let Some(run) = first_text_run_from(compilation, layout_box) {
                return Some(run);
            }
        }
    }
    None
}

fn first_text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a TextRun {
    first_text_run_from(compilation, layout_box(compilation, id))
        .unwrap_or_else(|| panic!("missing text run html:{id}"))
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn assert_rect_extent(rect: ninocut_core::Rect, context: &str) {
    assert!(
        rect.x.is_finite() && rect.y.is_finite(),
        "{context}: non-finite origin {rect:?}"
    );
    assert!(
        rect.width.is_finite() && rect.width >= 0.0,
        "{context}: invalid width {rect:?}"
    );
    assert!(
        rect.height.is_finite() && rect.height >= 0.0,
        "{context}: invalid height {rect:?}"
    );
}

fn assert_layout_extents(compilation: &Compilation) {
    for (box_id, layout_box) in compilation.layout.iter() {
        let context = format!("box {}", box_id.index());
        assert_rect_extent(layout_box.content, &format!("{context} content"));
        assert_rect_extent(layout_box.padding_box(), &format!("{context} padding"));
        assert_rect_extent(layout_box.border_box(), &format!("{context} border"));
        assert_rect_extent(layout_box.margin_box(), &format!("{context} margin"));
        for (index, fragment) in layout_box.fragments.iter().enumerate() {
            assert_rect_extent(*fragment, &format!("{context} fragment {index}"));
        }
        if let Some(run) = &layout_box.text {
            for (index, line) in run.lines.iter().enumerate() {
                assert_rect_extent(line.rect, &format!("{context} line {index}"));
            }
        }
    }
}

#[test]
fn negative_letter_spacing_clamps_inline_text_widths_on_compile_path() {
    let measurer = DeterministicTextMeasurer::default();
    for white_space in ["normal", "nowrap", "pre", "pre-wrap", "break-spaces"] {
        for text in ["aaaa", "aaaa bbbb"] {
            let html = format!(r#"<div id="target">{text}</div>"#);
            let css = format!(
                "html, body {{ margin: 0; }} #target {{ width: 200px; font-size: 10px; \
                 line-height: 16px; letter-spacing: -6px; white-space: {white_space}; }}"
            );
            let compilation =
                compile(&html, &[css.as_str()], &options()).expect("compile");
            assert!(
                compilation.diagnostics.is_empty(),
                "{white_space} {text}: {:?}",
                compilation.diagnostics.as_slice()
            );
            let run = first_text_run(&compilation, "target");
            assert_eq!(run.text, text, "{white_space} {text}");
            approx(run.style.letter_spacing, -6.0);
            assert!(
                measurer.measure(text, &run.style).width < 0.0,
                "{white_space} {text}: expected negative deterministic measurement"
            );
            assert_eq!(
                run.lines.len(),
                1,
                "{white_space} {text}: {:?}",
                run.lines
            );
            assert_eq!(run.lines[0].text, text, "{white_space} {text}");
            let expected = if text.contains(' ')
                && matches!(white_space, "normal" | "nowrap")
            {
                5.0
            } else {
                0.0
            };
            approx(run.lines[0].rect.width, expected);
            assert_layout_extents(&compilation);

            let repeat =
                compile(&html, &[css.as_str()], &options()).expect("compile");
            assert_eq!(
                compilation.layout, repeat.layout,
                "{white_space} {text}: layout must be deterministic"
            );
        }
    }
}

#[test]
fn negative_letter_spacing_clamps_auto_inline_block_absolute_flex_and_grid_sizing() {
    let html = r#"
        <div id="auto">aaaa</div>
        <div id="inline-block">aaaa</div>
        <div id="absolute">aaaa</div>
        <div id="flex"><div id="flex-item">aaaa</div></div>
        <div id="grid"><div id="grid-item">aaaa</div></div>
        <span id="inline-span"><span id="inline-span-text">aaaa</span></span>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #auto, #inline-block, #absolute, #flex, #grid, #inline-span {
            font-size: 10px; line-height: 16px;
            letter-spacing: -6px; white-space: nowrap;
        }
        #auto { width: auto; }
        #inline-block { display: inline-block; }
        #absolute { position: absolute; left: 10px; top: 20px; }
        #flex { display: flex; width: 200px; gap: 10px; }
        #grid { display: grid; width: 200px; grid-template-columns: auto; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    let measurer = DeterministicTextMeasurer::default();
    for id in [
        "auto",
        "inline-block",
        "absolute",
        "flex-item",
        "grid-item",
        "inline-span",
    ] {
        let run = first_text_run(&compilation, id);
        assert!(
            measurer.measure("aaaa", &run.style).width < 0.0,
            "{id}: expected negative deterministic measurement"
        );
        assert_eq!(run.lines.len(), 1, "{id}: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "aaaa", "{id}");
        approx(run.lines[0].rect.width, 0.0);
    }

    for id in ["inline-block", "absolute", "flex-item", "grid-item"] {
        let layout_box = layout_box(&compilation, id);
        assert!(
            layout_box.content.width.is_finite() && layout_box.content.width >= 0.0,
            "{id}: invalid content width {:?}",
            layout_box.content
        );
        approx(layout_box.content.width, 0.0);
    }
    let auto = layout_box(&compilation, "auto");
    assert!(auto.content.width.is_finite() && auto.content.width >= 0.0);

    let inline_span = layout_box(&compilation, "inline-span");
    assert!(
        !inline_span.fragments.is_empty(),
        "inline span should record line fragments"
    );
    for fragment in &inline_span.fragments {
        approx(fragment.width, 0.0);
    }
    assert_layout_extents(&compilation);

    let repeat = compile_html(html, css);
    assert_eq!(
        compilation.layout, repeat.layout,
        "layout must be deterministic"
    );
}

#[test]
fn negative_word_spacing_with_negative_letter_spacing_clamps_layout_widths() {
    let measurer = DeterministicTextMeasurer::default();
    for white_space in ["normal", "nowrap", "pre", "pre-wrap", "break-spaces"] {
        for text in ["aaaa", "aaaa bbbb"] {
            let html = format!(r#"<div id="target">{text}</div>"#);
            let css = format!(
                "html, body {{ margin: 0; }} #target {{ width: 200px; font-size: 10px; \
                 line-height: 16px; letter-spacing: -6px; word-spacing: -100px; \
                 white-space: {white_space}; }}"
            );
            let compilation =
                compile(&html, &[css.as_str()], &options()).expect("compile");
            assert!(
                compilation.diagnostics.is_empty(),
                "{white_space} {text}: {:?}",
                compilation.diagnostics.as_slice()
            );
            let run = first_text_run(&compilation, "target");
            assert_eq!(run.text, text, "{white_space} {text}");
            approx(run.style.letter_spacing, -6.0);
            approx(run.style.word_spacing, -100.0);
            assert!(
                measurer.measure(text, &run.style).width < 0.0,
                "{white_space} {text}: expected negative deterministic measurement"
            );
            assert_eq!(
                run.lines.len(),
                1,
                "{white_space} {text}: {:?}",
                run.lines
            );
            assert_eq!(run.lines[0].text, text, "{white_space} {text}");
            let expected = if text.contains(' ')
                && matches!(white_space, "normal" | "nowrap")
            {
                5.0
            } else {
                0.0
            };
            approx(run.lines[0].rect.width, expected);
            assert_layout_extents(&compilation);

            let repeat =
                compile(&html, &[css.as_str()], &options()).expect("compile");
            assert_eq!(
                compilation.layout, repeat.layout,
                "{white_space} {text}: layout must be deterministic"
            );
        }
    }
}

struct NonFiniteWidthMeasurer;

impl TextMeasurer for NonFiniteWidthMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        let width = match text {
            "nan" => f32::NAN,
            "pos" => f32::INFINITY,
            "neg" => f32::NEG_INFINITY,
            _ => -99.0,
        };
        TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

#[test]
fn non_finite_measured_widths_are_clamped_to_zero() {
    let html = r#"
        <div id="nan">nan</div>
        <div id="pos">pos</div>
        <div id="neg">neg</div>
        <div id="negative">bad</div>
        <div id="inline-block">nan</div>
        <div id="flex"><div id="flex-item">pos</div></div>
        <div id="absolute">neg</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        div {
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #nan, #pos, #neg, #negative { width: 200px; }
        #inline-block { display: inline-block; }
        #flex { display: flex; width: 200px; }
        #absolute { position: absolute; left: 10px; top: 20px; }
    "#;
    let compile_with = |html: &str| {
        compile_with_measurer(html, &[css], &options(), &NonFiniteWidthMeasurer)
            .expect("compile with non-finite measurer")
    };
    let compilation = compile_with(html);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    for id in [
        "nan",
        "pos",
        "neg",
        "negative",
        "inline-block",
        "flex-item",
        "absolute",
    ] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}: {:?}", run.lines);
        approx(run.lines[0].rect.width, 0.0);
    }
    for id in ["inline-block", "flex-item", "absolute"] {
        let layout_box = layout_box(&compilation, id);
        assert!(
            layout_box.content.width.is_finite() && layout_box.content.width >= 0.0,
            "{id}: invalid content width {:?}",
            layout_box.content
        );
        approx(layout_box.content.width, 0.0);
    }
    assert_layout_extents(&compilation);

    let repeat = compile_with(html);
    assert_eq!(
        compilation.layout, repeat.layout,
        "layout must be deterministic"
    );
}
