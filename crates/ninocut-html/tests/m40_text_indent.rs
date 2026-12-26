//! M40 CSS text-indent v1: parsing (normal, signed px/em/rem, absolute
//! calc()), inheritance/override, typed diagnostics and fallback, first-line
//! layout, wrapping, negative indents, alignment, white-space modes, inline
//! formatting, forced states, intrinsic flex/grid/inline-block sizing, and
//! bounded degenerate values.

use ninocut_html::{
    compile, is_supported_property, parse_declared_value, BoxId, Compilation, CompileOptions,
    ComputedStyle, DeterministicTextMeasurer, DiagnosticCode, ForcedStates, InteractionState,
    LayoutBox, NodeId, PropertyId, PropertyValue, Size, TextMeasurer, TextRun, ValueContext,
    ValueErrorKind,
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

fn compile_html_states(html: &str, css: &str, states: &ForcedStates) -> Compilation {
    ninocut_html::compile_with_states(html, &[css], &options(), states)
        .expect("compile with states")
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn style<'a>(compilation: &'a Compilation, id: &str) -> &'a ComputedStyle {
    compilation
        .style(element(compilation, id))
        .unwrap_or_else(|| panic!("missing style html:{id}"))
}

fn box_id(compilation: &Compilation, id: &str) -> BoxId {
    let node = element(compilation, id);
    compilation
        .layout
        .iter()
        .find(|(_, layout_box)| layout_box.dom == node)
        .map(|(box_id, _)| box_id)
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn layout_box<'a>(compilation: &'a Compilation, id: &str) -> &'a LayoutBox {
    compilation
        .layout
        .get(box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn first_text_run_from(compilation: &Compilation, box_id: BoxId) -> Option<&TextRun> {
    let layout_box = compilation.layout.get(box_id)?;
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            return Some(run);
        }
    }
    for child in &layout_box.children {
        if let Some(run) = first_text_run_from(compilation, *child) {
            return Some(run);
        }
    }
    None
}

fn first_text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a TextRun {
    first_text_run_from(compilation, box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing text run html:{id}"))
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn parse_text_indent(input: &str, context: ValueContext) -> f32 {
    match parse_declared_value(PropertyId::TextIndent, input, context) {
        Ok(PropertyValue::TextIndent(value)) => value,
        Ok(other) => panic!("expected text-indent for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid text-indent {input:?}, got {error}"),
    }
}

fn assert_invalid(input: &str, message_part: &str) {
    let error = parse_declared_value(PropertyId::TextIndent, input, ValueContext::default())
        .expect_err(&format!("expected invalid text-indent {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
    assert_eq!(error.property, "text-indent", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

fn assert_unsupported(input: &str, message_part: &str) {
    let error = parse_declared_value(PropertyId::TextIndent, input, ValueContext::default())
        .expect_err(&format!("expected unsupported text-indent {input:?}"));
    assert_eq!(
        error.kind,
        ValueErrorKind::Unsupported,
        "{input:?}: {error}"
    );
    assert_eq!(error.property, "text-indent", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

#[test]
fn text_indent_parses_units_calc_and_rejects_invalid_and_unsupported_values() {
    assert!(is_supported_property("text-indent"));
    assert_eq!(
        PropertyId::from_name("text-indent"),
        Some(PropertyId::TextIndent)
    );
    assert_eq!(PropertyId::TextIndent.as_str(), "text-indent");

    let default = ValueContext::default();
    for (input, expected) in [
        ("normal", 0.0),
        ("NORMAL", 0.0),
        ("0", 0.0),
        ("-0", 0.0),
        ("0px", 0.0),
        ("-0px", 0.0),
        ("2px", 2.0),
        ("+2px", 2.0),
        ("-1.5px", -1.5),
        ("2PX", 2.0),
        ("0.25em", 4.0),
        ("0.5EM", 8.0),
        ("1rem", 16.0),
        ("0.5REM", 8.0),
        ("calc(1px + 2px)", 3.0),
        ("calc((10px + 2px) / 2)", 6.0),
        ("calc(2 * 3px)", 6.0),
        ("calc(1px - 1px)", 0.0),
    ] {
        let value = parse_text_indent(input, default);
        assert!(
            (value - expected).abs() < 1e-4,
            "{input}: expected {expected}, got {value}"
        );
        if expected == 0.0 {
            assert_eq!(value.to_bits(), 0, "{input} must normalize zero to +0.0");
        }
    }

    let context = ValueContext {
        font_size: 20.0,
        parent_font_size: 32.0,
        root_font_size: 32.0,
        viewport_width: 500.0,
        viewport_height: 200.0,
        ..Default::default()
    };
    for (input, expected) in [
        ("1em", 20.0),
        ("0.25em", 5.0),
        ("1rem", 32.0),
        ("0.5rem", 16.0),
        ("calc(1em + 2px)", 22.0),
        ("calc(1vw + 1vh)", 7.0),
        ("calc(calc(1rem - 2px) * 0.5)", 15.0),
        ("calc(-1em + 4px)", -16.0),
        ("calc(2 * (0.1em + 1px))", 6.0),
    ] {
        let value = parse_text_indent(input, context);
        assert!(
            (value - expected).abs() < 1e-4,
            "{input}: expected {expected}, got {value}"
        );
    }

    for (input, message_part) in [
        ("", "expected a single text-indent"),
        ("1px 2px", "expected a single text-indent"),
        ("10%", "does not accept percentages"),
        ("0%", "does not accept percentages"),
        ("2", "requires a length"),
        ("-3", "requires a length"),
        ("calc(50%)", "percentage is not supported"),
        ("calc(1px + 25%)", "percentage is not supported"),
        ("calc(0%)", "does not accept percentages"),
        ("calc(1px + 0%)", "does not accept percentages"),
        ("calc(50% - 50%)", "does not accept percentages"),
        ("calc(2)", "got a number"),
        ("calc()", "empty expression"),
        ("calc(1px / 0)", "division by zero"),
    ] {
        assert_invalid(input, message_part);
    }

    for (input, message_part) in [
        ("1pt", "expected a px, em, rem, or calc() length"),
        ("1ch", "expected a px, em, rem, or calc() length"),
        ("1vw", "expected a px, em, rem, or calc() length"),
        ("1vh", "expected a px, em, rem, or calc() length"),
        ("2ex", "expected a px, em, rem, or calc() length"),
        ("1cm", "expected a px, em, rem, or calc() length"),
        ("1mm", "expected a px, em, rem, or calc() length"),
        ("1in", "expected a px, em, rem, or calc() length"),
        ("1vmin", "expected a px, em, rem, or calc() length"),
        ("1vmax", "expected a px, em, rem, or calc() length"),
        ("auto", "keyword \"auto\""),
        ("inherit", "keyword \"inherit\""),
        ("initial", "keyword \"initial\""),
        ("unset", "keyword \"unset\""),
        ("revert", "keyword \"revert\""),
        ("calc(1pt)", "unit 'pt' is not supported"),
        ("calc(1ch)", "unit 'ch' is not supported"),
        ("min(1px, 2px)", "only calc() is supported as a function"),
        ("max(1px, 2px)", "only calc() is supported as a function"),
        ("clamp(1px, 2px, 3px)", "only calc() is supported as a function"),
    ] {
        assert_unsupported(input, message_part);
    }
}

#[test]
fn text_indent_cascades_inherits_and_computes_px() {
    let html = r#"
        <div id="default">a</div>
        <div id="normal">a</div>
        <div id="positive">a</div>
        <div id="negative">a</div>
        <div id="zero-neg">a</div>
        <div id="em-parent"><span id="em-child">a</span></div>
        <div id="reset-parent" style="text-indent: 5px"><span id="reset-child">a</span></div>
        <div id="rem">a</div>
        <div id="calc-em">a</div>
        <div id="calc-viewport">a</div>
        <div id="order">a</div>
        <div id="inline" style="text-indent: 3px">a</div>
        <div id="custom">a</div>
        <div id="inline-bad" style="text-indent: 2px; text-indent: 10%">a</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #normal { text-indent: 4px; text-indent: NORMAL; }
        #positive { text-indent: 2.5px; }
        #negative { text-indent: -1.25px; }
        #zero-neg { text-indent: -0px; }
        #em-parent { font-size: 10px; text-indent: 0.5em; }
        #em-child { font-size: 20px; }
        #reset-child { text-indent: normal; }
        #rem { font-size: 10px; text-indent: 0.5rem; }
        #calc-em { font-size: 20px; text-indent: calc(1em + 2px); }
        #calc-viewport { text-indent: calc(1vw + 1vh); }
        #order { text-indent: 1px; text-indent: 3px; }
        #inline { text-indent: 7px; }
        #custom { --indent: 0.25rem; text-indent: var(--indent); }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported text-indent must not emit html_unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    approx(style(&compilation, "default").text_indent, 0.0);
    approx(style(&compilation, "normal").text_indent, 0.0);
    approx(style(&compilation, "positive").text_indent, 2.5);
    approx(style(&compilation, "negative").text_indent, -1.25);
    let zero_bits = style(&compilation, "zero-neg").text_indent.to_bits();
    assert_eq!(zero_bits, 0, "negative zero must normalize to +0.0");
    approx(style(&compilation, "em-parent").text_indent, 5.0);
    approx(style(&compilation, "em-child").text_indent, 5.0);
    approx(style(&compilation, "reset-parent").text_indent, 5.0);
    approx(style(&compilation, "reset-child").text_indent, 0.0);
    approx(style(&compilation, "rem").text_indent, 8.0);
    approx(style(&compilation, "calc-em").text_indent, 22.0);
    approx(style(&compilation, "calc-viewport").text_indent, 7.0);
    approx(style(&compilation, "order").text_indent, 3.0);
    approx(style(&compilation, "inline").text_indent, 3.0);
    approx(style(&compilation, "custom").text_indent, 4.0);
    approx(style(&compilation, "inline-bad").text_indent, 2.0);
    approx(style(&compilation, "inline").letter_spacing, 0.0);
    approx(style(&compilation, "inline").word_spacing, 0.0);
    let inline_bad = compilation
        .diagnostics
        .iter()
        .find(|d| d.code == DiagnosticCode::InvalidValue && d.selector.as_deref() == Some("inline style"))
        .expect("inline invalid text-indent diagnostic");
    assert!(inline_bad.message.contains("text-indent"), "{inline_bad:?}");
    assert!(inline_bad.location.is_some(), "{inline_bad:?}");
}

#[test]
fn text_indent_diagnostics_are_typed_and_preserve_fallback_values() {
    let invalid_selectors = [
        "#invalid-percent",
        "#invalid-zero-percent",
        "#invalid-calc-percent",
        "#invalid-calc-zero-percent",
        "#invalid-mixed-calc-percent",
        "#invalid-calc-zero-mixed",
        "#invalid-calc-sub-zero",
        "#invalid-dup",
        "#invalid-number",
        "#invalid-calc-number",
        "#invalid-calc-empty",
        "#invalid-calc-divzero",
    ];
    let unsupported_selectors = [
        "#unsupported-pt",
        "#unsupported-ch",
        "#unsupported-vw",
        "#unsupported-ex",
        "#unsupported-cm",
        "#unsupported-auto",
        "#unsupported-inherit",
        "#unsupported-initial",
        "#unsupported-unset",
        "#unsupported-calc-pt",
        "#unsupported-min",
    ];
    let mut html = String::new();
    for selector in invalid_selectors.iter().chain(unsupported_selectors.iter()) {
        let id = selector.trim_start_matches('#');
        html.push_str(&format!("<div id=\"{id}\">a</div>\n"));
    }
    let html = format!(
        "<style>{css}</style><body>{html}</body>",
        css = r#"
            html, body { margin: 0; }
            #invalid-percent { text-indent: 2px; text-indent: 10%; }
            #invalid-zero-percent { text-indent: 2px; text-indent: 0%; }
            #invalid-calc-percent { text-indent: 2px; text-indent: calc(25%); }
            #invalid-calc-zero-percent { text-indent: 2px; text-indent: calc(0%); }
            #invalid-mixed-calc-percent { text-indent: 2px; text-indent: calc(1px + 25%); }
            #invalid-calc-zero-mixed { text-indent: 2px; text-indent: calc(1px + 0%); }
            #invalid-calc-sub-zero { text-indent: 2px; text-indent: calc(50% - 50%); }
            #invalid-dup { text-indent: 2px; text-indent: 1px 2px; }
            #invalid-number { text-indent: 2px; text-indent: 2; }
            #invalid-calc-number { text-indent: 2px; text-indent: calc(2); }
            #invalid-calc-empty { text-indent: 2px; text-indent: calc(); }
            #invalid-calc-divzero { text-indent: 2px; text-indent: calc(1px / 0); }
            #unsupported-pt { text-indent: 2px; text-indent: 1pt; }
            #unsupported-ch { text-indent: 2px; text-indent: 1ch; }
            #unsupported-vw { text-indent: 2px; text-indent: 1vw; }
            #unsupported-ex { text-indent: 2px; text-indent: 2ex; }
            #unsupported-cm { text-indent: 2px; text-indent: 1cm; }
            #unsupported-auto { text-indent: 2px; text-indent: auto; }
            #unsupported-inherit { text-indent: 2px; text-indent: inherit; }
            #unsupported-initial { text-indent: 2px; text-indent: initial; }
            #unsupported-unset { text-indent: 2px; text-indent: unset; }
            #unsupported-calc-pt { text-indent: 2px; text-indent: calc(1pt); }
            #unsupported-min { text-indent: 2px; text-indent: min(1px, 2px); }
        "#
    );
    let compilation = compile_html(&html, "");
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported text-indent must never emit html_unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    let has_selector = |selector: &str, code: DiagnosticCode| {
        compilation.diagnostics.iter().any(|diagnostic| {
            diagnostic.selector.as_deref() == Some(selector) && diagnostic.code == code
        })
    };
    for selector in invalid_selectors {
        assert!(
            has_selector(selector, DiagnosticCode::InvalidValue),
            "missing html_invalid_value for {selector}: {:?}",
            compilation.diagnostics.as_slice()
        );
    }
    for selector in unsupported_selectors {
        assert!(
            has_selector(selector, DiagnosticCode::UnsupportedValue),
            "missing html_unsupported_value for {selector}: {:?}",
            compilation.diagnostics.as_slice()
        );
    }
    for diagnostic in compilation.diagnostics.iter() {
        assert!(diagnostic.location.is_some(), "diagnostic missing source location: {diagnostic:?}");
        assert!(!diagnostic.message.trim().is_empty());
        if diagnostic.code == DiagnosticCode::InvalidValue || diagnostic.code == DiagnosticCode::UnsupportedValue {
            assert!(diagnostic.message.contains("text-indent"), "{diagnostic:?}");
        }
        if let Some(selector) = diagnostic.selector.as_deref() {
            let id = selector.trim_start_matches('#');
            approx(style(&compilation, id).text_indent, 2.0);
        }
    }
}

#[test]
fn text_indent_shifts_first_line_wraps_reduces_first_width_and_negative_widens_first_line() {
    let html = r#"
        <div id="plain">aaaa bbbb cc</div>
        <div id="pos-wrap">aaaa bbbb cc</div>
        <div id="pos-fit">aaaa bbbb</div>
        <div id="neg-wrap">aaaa bbbb cc</div>
        <div id="neg-line">aaaa bbbb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #plain, #pos-wrap, #pos-fit, #neg-wrap, #neg-line {
            position: absolute; left: 20px; font-size: 10px; line-height: 16px;
        }
        #plain, #pos-wrap, #neg-wrap { width: 50px; }
        #plain { top: 0; }
        #pos-wrap { top: 40px; text-indent: 10px; }
        #pos-fit { top: 80px; width: 50px; text-indent: 10px; white-space: nowrap; }
        #neg-wrap { top: 120px; text-indent: -5px; }
        #neg-line { top: 160px; width: 50px; text-indent: -10px; white-space: nowrap; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    let plain = first_text_run(&compilation, "plain");
    assert_eq!(plain.lines.len(), 2, "{:?}", plain.lines);
    assert_eq!(plain.lines[0].text, "aaaa bbbb");
    assert_eq!(plain.lines[1].text, "cc");
    let plain_box = layout_box(&compilation, "plain");
    approx(plain.lines[0].rect.x - plain_box.content.x, 0.0);
    approx(plain.lines[1].rect.x - plain_box.content.x, 0.0);
    approx(plain.lines[0].rect.width, 45.0);
    approx(plain.lines[1].rect.width, 10.0);

    let pos_wrap = first_text_run(&compilation, "pos-wrap");
    assert_eq!(pos_wrap.lines.len(), 2, "{:?}", pos_wrap.lines);
    assert_eq!(pos_wrap.lines[0].text, "aaaa");
    assert_eq!(pos_wrap.lines[1].text, "bbbb cc");
    let pos_box = layout_box(&compilation, "pos-wrap");
    approx(pos_wrap.lines[0].rect.x - pos_box.content.x, 10.0);
    approx(pos_wrap.lines[1].rect.x - pos_box.content.x, 0.0);
    approx(pos_wrap.lines[0].rect.width, 20.0);
    approx(pos_wrap.lines[1].rect.width, 35.0);
    approx(pos_wrap.style.text_indent, 10.0);

    let pos_fit = first_text_run(&compilation, "pos-fit");
    assert_eq!(pos_fit.lines.len(), 1, "{:?}", pos_fit.lines);
    assert_eq!(pos_fit.lines[0].text, "aaaa bbbb");
    let pos_fit_box = layout_box(&compilation, "pos-fit");
    approx(pos_fit.lines[0].rect.x - pos_fit_box.content.x, 10.0);
    approx(pos_fit.lines[0].rect.width, 45.0);

    let neg_wrap = first_text_run(&compilation, "neg-wrap");
    assert_eq!(neg_wrap.lines.len(), 2, "{:?}", neg_wrap.lines);
    assert_eq!(neg_wrap.lines[0].text, "aaaa bbbb");
    assert_eq!(neg_wrap.lines[1].text, "cc");
    let neg_box = layout_box(&compilation, "neg-wrap");
    approx(neg_wrap.lines[0].rect.x - neg_box.content.x, -5.0);
    approx(neg_wrap.lines[1].rect.x - neg_box.content.x, 0.0);

    let neg_line = first_text_run(&compilation, "neg-line");
    assert_eq!(neg_line.lines.len(), 1, "{:?}", neg_line.lines);
    assert_eq!(neg_line.lines[0].text, "aaaa bbbb cc");
    let neg_line_box = layout_box(&compilation, "neg-line");
    approx(neg_line.lines[0].rect.x - neg_line_box.content.x, -10.0);
    approx(neg_line.lines[0].rect.width, 60.0);
}

#[test]
fn text_indent_zero_and_normal_are_layout_identical_to_default() {
    let css = "html, body { margin: 0; }";
    let compile_variant = |declaration: &str| {
        let markup = if declaration.is_empty() {
            r#"<div id="a" style="width:30px;font-size:10px;line-height:16px">aa bb</div>"#
                .to_string()
        } else {
            format!(
                r#"<div id="a" style="width:30px;font-size:10px;line-height:16px;{declaration}">aa bb</div>"#
            )
        };
        compile_html(&markup, css)
    };
    let plain = compile_variant("");
    assert!(
        plain.diagnostics.is_empty(),
        "{:?}",
        plain.diagnostics.as_slice()
    );
    let default_run = first_text_run(&plain, "a");
    assert_eq!(default_run.lines.len(), 2, "{:?}", default_run.lines);
    for declaration in ["text-indent: normal", "text-indent: 0px", "text-indent: -0px"] {
        let compilation = compile_variant(declaration);
        assert!(
            compilation.diagnostics.is_empty(),
            "{declaration}: {:?}",
            compilation.diagnostics.as_slice()
        );
        approx(style(&compilation, "a").text_indent, 0.0);
        let run = first_text_run(&compilation, "a");
        assert_eq!(
            run, default_run,
            "{declaration} must be layout-identical to default"
        );
        assert_eq!(run.style.text_indent.to_bits(), 0, "{declaration}");
        let measurer = DeterministicTextMeasurer::default();
        approx(measurer.measure("aa bb", &run.style).width, 25.0);
    }
}

#[test]
fn text_indent_aligns_within_indented_first_line_box() {
    let html = r#"
        <div id="left">aa bb</div>
        <div id="center">aa bb</div>
        <div id="right">aa bb</div>
        <div id="justify">aa bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #left, #center, #right, #justify {
            position: absolute; left: 10px; width: 100px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
            text-indent: 10px;
        }
        #left { top: 0; }
        #center { top: 20px; text-align: center; }
        #right { top: 40px; text-align: right; }
        #justify { top: 60px; text-align: justify; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    for (id, expected_offset) in [
        ("left", 10.0),
        ("center", 42.5),
        ("right", 75.0),
        ("justify", 10.0),
    ] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}");
        approx(run.lines[0].rect.width, 25.0);
        let parent = layout_box(&compilation, id);
        approx(run.lines[0].rect.x - parent.content.x, expected_offset);
        assert!(
            run.lines[0].rect.x + run.lines[0].rect.width <= parent.content.x + 100.0 + 0.05,
            "{id}: aligned first line must stay inside the content box"
        );
    }
}

#[test]
fn text_indent_applies_to_white_space_modes_hard_breaks_and_inline_override() {
    let html = r#"
        <div id="pre">aa
bb</div>
        <div id="pre-wrap">aaaa bbbb</div>
        <div id="pre-line">aa
bb</div>
        <div id="break-spaces">aa bb</div>
        <div id="br">aa<br>bb</div>
        <div id="inline-parent"><span id="inline-inherit">aa</span><span id="inline-override">bb</span><span id="inline-zero">cc</span></div>
        <span id="ib">aa</span>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #pre, #pre-wrap, #pre-line, #break-spaces, #br, #inline-parent, #ib {
            width: 100px; font-size: 10px; line-height: 16px; text-indent: 10px;
        }
        #pre { white-space: pre; }
        #pre-wrap { width: 50px; white-space: pre-wrap; }
        #pre-line { white-space: pre-line; }
        #break-spaces { width: 35px; text-indent: 15px; white-space: break-spaces; }
        #br { white-space: nowrap; }
        #inline-parent { width: 300px; white-space: nowrap; }
        #inline-override { text-indent: 50px; }
        #inline-zero { text-indent: 0px; }
        #ib { display: inline-block; width: auto; white-space: nowrap; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    for id in ["pre", "pre-line"] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 2, "{id}: {:?}", run.lines);
        let parent = layout_box(&compilation, id);
        approx(run.lines[0].rect.x - parent.content.x, 10.0);
        approx(run.lines[1].rect.x - parent.content.x, 0.0);
    }

    let pre_wrap = first_text_run(&compilation, "pre-wrap");
    assert_eq!(pre_wrap.lines.len(), 2, "{:?}", pre_wrap.lines);
    assert!(pre_wrap.lines[0].text.starts_with("aaaa"), "{:?}", pre_wrap.lines);
    assert_eq!(pre_wrap.lines[1].text, "bbbb");
    let pre_wrap_box = layout_box(&compilation, "pre-wrap");
    approx(pre_wrap.lines[0].rect.x - pre_wrap_box.content.x, 10.0);
    approx(pre_wrap.lines[1].rect.x - pre_wrap_box.content.x, 0.0);

    let break_spaces = first_text_run(&compilation, "break-spaces");
    assert_eq!(break_spaces.lines.len(), 2, "{:?}", break_spaces.lines);
    assert_eq!(break_spaces.lines[0].text, "aa ");
    assert_eq!(break_spaces.lines[1].text, "bb");
    let break_box = layout_box(&compilation, "break-spaces");
    approx(break_spaces.lines[0].rect.x - break_box.content.x, 15.0);
    approx(break_spaces.lines[1].rect.x - break_box.content.x, 0.0);

    let br_box = layout_box(&compilation, "br");
    let br_runs: Vec<&TextRun> = br_box
        .children
        .iter()
        .filter_map(|child| compilation.layout.get(*child))
        .filter_map(|layout_box| layout_box.text.as_ref())
        .collect();
    assert_eq!(br_runs.len(), 2, "{br_runs:?}");
    assert_eq!(br_runs[0].lines[0].text, "aa");
    assert_eq!(br_runs[1].lines[0].text, "bb");
    approx(br_runs[0].lines[0].rect.x - br_box.content.x, 10.0);
    approx(br_runs[1].lines[0].rect.x - br_box.content.x, 0.0);
    approx(
        br_runs[1].lines[0].rect.y - br_runs[0].lines[0].rect.y,
        16.0,
    );

    approx(style(&compilation, "inline-parent").text_indent, 10.0);
    approx(style(&compilation, "inline-inherit").text_indent, 10.0);
    approx(style(&compilation, "inline-override").text_indent, 50.0);
    approx(style(&compilation, "inline-zero").text_indent, 0.0);
    let parent_box = layout_box(&compilation, "inline-parent");
    let inherit_run = first_text_run(&compilation, "inline-inherit");
    let override_run = first_text_run(&compilation, "inline-override");
    let zero_run = first_text_run(&compilation, "inline-zero");
    assert_eq!(inherit_run.lines[0].text, "aa");
    assert_eq!(override_run.lines[0].text, "bb");
    assert_eq!(zero_run.lines[0].text, "cc");
    approx(inherit_run.lines[0].rect.x - parent_box.content.x, 10.0);
    approx(override_run.lines[0].rect.x - parent_box.content.x, 20.0);
    approx(zero_run.lines[0].rect.x - parent_box.content.x, 30.0);

    let ib = layout_box(&compilation, "ib");
    approx(ib.content.width, 20.0);
    let ib_run = first_text_run(&compilation, "ib");
    approx(ib_run.lines[0].rect.x - ib.content.x, 10.0);
}

#[test]
fn text_indent_applies_to_intrinsic_flex_grid_inline_block_and_forced_states() {
    let html = r#"
        <div id="flex"><div id="flex-item">aa</div><div id="flex-override">bb</div></div>
        <div id="grid"><div id="grid-item">aa</div></div>
        <div id="flex-col">
            <div id="flex-col-normal">aaaa bbbb</div>
            <div id="flex-col-pre">aaaa bbbb</div>
            <div id="flex-col-break">abcdef</div>
        </div>
        <div id="card"><span id="label">aa bb</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; font-size: 10px; line-height: 16px; }
        #flex { display: flex; width: 200px; text-indent: 10px; }
        #flex-item, #flex-override { white-space: nowrap; }
        #flex-override { text-indent: normal; }
        #grid { display: grid; grid-template-columns: auto; width: 200px; text-indent: 10px; }
        #grid-item { white-space: nowrap; }
        #flex-col { display: flex; flex-direction: column; width: 35px; text-indent: 10px; }
        #flex-col-pre { white-space: pre-wrap; }
        #flex-col-break { text-indent: 15px; word-break: break-all; }
        #card { width: 200px; white-space: nowrap; text-indent: -1px; }
        #card:hover { text-indent: 10px; }
        #card:focus { text-indent: 1.5em; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    approx(style(&compilation, "flex-item").text_indent, 10.0);
    approx(style(&compilation, "flex-override").text_indent, 0.0);
    let flex_item = layout_box(&compilation, "flex-item");
    let flex_override = layout_box(&compilation, "flex-override");
    approx(flex_item.content.width, 20.0);
    approx(flex_override.content.width, 10.0);
    let flex_item_run = first_text_run(&compilation, "flex-item");
    let flex_override_run = first_text_run(&compilation, "flex-override");
    approx(flex_item_run.lines[0].rect.x - flex_item.content.x, 10.0);
    approx(flex_override_run.lines[0].rect.x - flex_override.content.x, 0.0);

    let grid_item = layout_box(&compilation, "grid-item");
    approx(grid_item.content.width, 20.0);
    let grid_run = first_text_run(&compilation, "grid-item");
    approx(grid_run.lines[0].rect.x - grid_item.content.x, 10.0);

    let flex_col_normal = layout_box(&compilation, "flex-col-normal");
    let flex_col_pre = layout_box(&compilation, "flex-col-pre");
    let flex_col_break = layout_box(&compilation, "flex-col-break");
    approx(flex_col_normal.content.height, 32.0);
    approx(flex_col_pre.content.height, 32.0);
    approx(flex_col_break.content.height, 32.0);
    assert_eq!(first_text_run(&compilation, "flex-col-normal").lines.len(), 2);
    assert_eq!(first_text_run(&compilation, "flex-col-pre").lines.len(), 2);
    let break_run = first_text_run(&compilation, "flex-col-break");
    assert_eq!(break_run.lines.len(), 2, "{:?}", break_run.lines);
    assert_eq!(break_run.lines[0].text, "abcd");
    assert_eq!(break_run.lines[1].text, "ef");
    approx(break_run.lines[0].rect.x - flex_col_break.content.x, 15.0);
    approx(break_run.lines[1].rect.x - flex_col_break.content.x, 0.0);

    let default = compilation;
    approx(style(&default, "card").text_indent, -1.0);
    approx(style(&default, "label").text_indent, -1.0);
    let card_box = layout_box(&default, "card");
    let label_run = first_text_run(&default, "label");
    approx(label_run.lines[0].rect.x - card_box.content.x, -1.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    approx(style(&hovered, "card").text_indent, 10.0);
    approx(style(&hovered, "label").text_indent, 10.0);
    let hover_card = layout_box(&hovered, "card");
    let hover_run = first_text_run(&hovered, "label");
    approx(hover_run.lines[0].rect.x - hover_card.content.x, 10.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    approx(style(&focused, "card").text_indent, 15.0);
    approx(style(&focused, "label").text_indent, 15.0);
    let focus_card = layout_box(&focused, "card");
    let focus_run = first_text_run(&focused, "label");
    approx(focus_run.lines[0].rect.x - focus_card.content.x, 15.0);
}

#[test]
fn text_indent_is_bounded_for_degenerate_values() {
    let html = r#"
        <div id="huge">aa bb</div>
        <div id="negative">aa bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #huge, #negative {
            position: absolute; left: 10px; width: 30px;
            font-size: 10px; line-height: 16px;
        }
        #huge { top: 0; text-indent: 100px; }
        #negative { top: 40px; text-indent: -100px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let huge = first_text_run(&compilation, "huge");
    assert_eq!(huge.lines.len(), 2, "{:?}", huge.lines);
    assert_eq!(huge.lines[0].text, "aa");
    assert_eq!(huge.lines[1].text, "bb");
    let huge_box = layout_box(&compilation, "huge");
    approx(huge.lines[0].rect.x - huge_box.content.x, 100.0);
    approx(huge.lines[1].rect.x - huge_box.content.x, 0.0);
    assert!(huge.lines[0].rect.width.is_finite() && huge.lines[0].rect.width >= 0.0);
    assert!(huge.lines[1].rect.width.is_finite() && huge.lines[1].rect.width >= 0.0);

    let negative = first_text_run(&compilation, "negative");
    assert_eq!(negative.lines.len(), 1, "{:?}", negative.lines);
    assert_eq!(negative.lines[0].text, "aa bb");
    let negative_box = layout_box(&compilation, "negative");
    approx(negative.lines[0].rect.x - negative_box.content.x, -100.0);
    assert!(negative.lines[0].rect.width.is_finite());
    approx(negative.lines[0].rect.width, 25.0);
}
