//! M40 CSS letter-spacing v1: parsing (normal, signed px/em/rem, absolute
//! calc()), inheritance/override, typed diagnostics and fallback, wrapping,
//! alignment, white-space/tabs, inline formatting, forced states, intrinsic
//! flex/grid/inline-block widths, and UTF-8 scalar boundaries.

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

fn parse_letter_spacing(input: &str, context: ValueContext) -> f32 {
    match parse_declared_value(PropertyId::LetterSpacing, input, context) {
        Ok(PropertyValue::LetterSpacing(value)) => value,
        Ok(other) => panic!("expected letter-spacing for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid letter-spacing {input:?}, got {error}"),
    }
}

fn assert_invalid(input: &str, message_part: &str) {
    let error = parse_declared_value(
        PropertyId::LetterSpacing,
        input,
        ValueContext::default(),
    )
    .expect_err(&format!("expected invalid letter-spacing {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
    assert_eq!(error.property, "letter-spacing", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

fn assert_unsupported(input: &str, message_part: &str) {
    let error = parse_declared_value(
        PropertyId::LetterSpacing,
        input,
        ValueContext::default(),
    )
    .expect_err(&format!("expected unsupported letter-spacing {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Unsupported, "{input:?}: {error}");
    assert_eq!(error.property, "letter-spacing", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

#[test]
fn letter_spacing_parses_units_calc_and_rejects_invalid_and_unsupported_values() {
    assert!(is_supported_property("letter-spacing"));
    assert_eq!(
        PropertyId::from_name("letter-spacing"),
        Some(PropertyId::LetterSpacing)
    );
    assert_eq!(PropertyId::LetterSpacing.as_str(), "letter-spacing");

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
        let value = parse_letter_spacing(input, default);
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
        let value = parse_letter_spacing(input, context);
        assert!(
            (value - expected).abs() < 1e-4,
            "{input}: expected {expected}, got {value}"
        );
    }

    for (input, message_part) in [
        ("", "expected a single letter-spacing"),
        ("1px 2px", "expected a single letter-spacing"),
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
fn letter_spacing_cascades_inherits_and_computes_px() {
    let html = r#"
        <div id="default">a</div>
        <div id="normal">a</div>
        <div id="positive">a</div>
        <div id="negative">a</div>
        <div id="zero-neg">a</div>
        <div id="em-parent"><span id="em-child">a</span></div>
        <div id="reset-parent" style="letter-spacing: 5px"><span id="reset-child">a</span></div>
        <div id="rem">a</div>
        <div id="calc-em">a</div>
        <div id="calc-viewport">a</div>
        <div id="order">a</div>
        <div id="inline" style="letter-spacing: 3px">a</div>
        <div id="custom">a</div>
        <div id="inline-bad" style="letter-spacing: 2px; letter-spacing: 10%">a</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #normal { letter-spacing: 4px; letter-spacing: NORMAL; }
        #positive { letter-spacing: 2.5px; }
        #negative { letter-spacing: -1.25px; }
        #zero-neg { letter-spacing: -0px; }
        #em-parent { font-size: 10px; letter-spacing: 0.5em; }
        #em-child { font-size: 20px; }
        #reset-child { letter-spacing: normal; }
        #rem { font-size: 10px; letter-spacing: 0.5rem; }
        #calc-em { font-size: 20px; letter-spacing: calc(1em + 2px); }
        #calc-viewport { letter-spacing: calc(1vw + 1vh); }
        #order { letter-spacing: 1px; letter-spacing: 3px; }
        #inline { letter-spacing: 7px; }
        #custom { --spacing: 0.25rem; letter-spacing: var(--spacing); }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported letter-spacing must not emit html_unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    approx(style(&compilation, "default").letter_spacing, 0.0);
    approx(style(&compilation, "normal").letter_spacing, 0.0);
    approx(style(&compilation, "positive").letter_spacing, 2.5);
    approx(style(&compilation, "negative").letter_spacing, -1.25);
    let zero_bits = style(&compilation, "zero-neg").letter_spacing.to_bits();
    assert_eq!(zero_bits, 0, "negative zero must normalize to +0.0");
    approx(style(&compilation, "em-parent").letter_spacing, 5.0);
    approx(style(&compilation, "em-child").letter_spacing, 5.0);
    approx(style(&compilation, "reset-parent").letter_spacing, 5.0);
    approx(style(&compilation, "reset-child").letter_spacing, 0.0);
    approx(style(&compilation, "rem").letter_spacing, 8.0);
    approx(style(&compilation, "calc-em").letter_spacing, 22.0);
    approx(style(&compilation, "calc-viewport").letter_spacing, 7.0);
    approx(style(&compilation, "order").letter_spacing, 3.0);
    approx(style(&compilation, "inline").letter_spacing, 3.0);
    approx(style(&compilation, "custom").letter_spacing, 4.0);
    approx(style(&compilation, "inline-bad").letter_spacing, 2.0);

    let inline_bad = compilation
        .diagnostics
        .iter()
        .find(|d| d.code == DiagnosticCode::InvalidValue && d.selector.as_deref() == Some("inline style"))
        .expect("inline invalid letter-spacing diagnostic");
    assert!(inline_bad.message.contains("letter-spacing"), "{inline_bad:?}");
    assert!(inline_bad.location.is_some(), "{inline_bad:?}");
}

#[test]
fn letter_spacing_diagnostics_are_typed_and_preserve_fallback_values() {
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
            #invalid-percent { letter-spacing: 2px; letter-spacing: 10%; }
            #invalid-zero-percent { letter-spacing: 2px; letter-spacing: 0%; }
            #invalid-calc-percent { letter-spacing: 2px; letter-spacing: calc(25%); }
            #invalid-calc-zero-percent { letter-spacing: 2px; letter-spacing: calc(0%); }
            #invalid-mixed-calc-percent { letter-spacing: 2px; letter-spacing: calc(1px + 25%); }
            #invalid-calc-zero-mixed { letter-spacing: 2px; letter-spacing: calc(1px + 0%); }
            #invalid-calc-sub-zero { letter-spacing: 2px; letter-spacing: calc(50% - 50%); }
            #invalid-dup { letter-spacing: 2px; letter-spacing: 1px 2px; }
            #invalid-number { letter-spacing: 2px; letter-spacing: 2; }
            #invalid-calc-number { letter-spacing: 2px; letter-spacing: calc(2); }
            #invalid-calc-empty { letter-spacing: 2px; letter-spacing: calc(); }
            #invalid-calc-divzero { letter-spacing: 2px; letter-spacing: calc(1px / 0); }
            #unsupported-pt { letter-spacing: 2px; letter-spacing: 1pt; }
            #unsupported-ch { letter-spacing: 2px; letter-spacing: 1ch; }
            #unsupported-vw { letter-spacing: 2px; letter-spacing: 1vw; }
            #unsupported-ex { letter-spacing: 2px; letter-spacing: 2ex; }
            #unsupported-cm { letter-spacing: 2px; letter-spacing: 1cm; }
            #unsupported-auto { letter-spacing: 2px; letter-spacing: auto; }
            #unsupported-inherit { letter-spacing: 2px; letter-spacing: inherit; }
            #unsupported-initial { letter-spacing: 2px; letter-spacing: initial; }
            #unsupported-unset { letter-spacing: 2px; letter-spacing: unset; }
            #unsupported-calc-pt { letter-spacing: 2px; letter-spacing: calc(1pt); }
            #unsupported-min { letter-spacing: 2px; letter-spacing: min(1px, 2px); }
        "#
    );
    let compilation = compile_html(&html, "");
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported letter-spacing must never emit html_unsupported_property: {:?}",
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
        if diagnostic.code == DiagnosticCode::InvalidValue {
            assert!(diagnostic.message.contains("letter-spacing"), "{diagnostic:?}");
        }
        if let Some(selector) = diagnostic.selector.as_deref() {
            let id = selector.trim_start_matches('#');
            approx(style(&compilation, id).letter_spacing, 2.0);
        }
    }
}

#[test]
fn word_spacing_is_supported_and_text_indent_remains_unsupported() {
    assert!(is_supported_property("word-spacing"));
    let html = r#"<div id="word-spacing">a</div><div id="text-indent">a</div>"#;
    let css = r#"
        #word-spacing { word-spacing: 2px; }
        #text-indent { text-indent: 2px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UnsupportedProperty
                && diagnostic.message.contains("word-spacing")
        }),
        "supported word-spacing must not emit html_unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(
        compilation.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UnsupportedProperty
                && diagnostic.message.contains("text-indent")
        }),
        "missing html_unsupported_property for text-indent: {:?}",
        compilation.diagnostics.as_slice()
    );
    approx(style(&compilation, "word-spacing").letter_spacing, 0.0);
    approx(style(&compilation, "word-spacing").word_spacing, 2.0);
    approx(style(&compilation, "text-indent").letter_spacing, 0.0);
    approx(style(&compilation, "text-indent").word_spacing, 0.0);
}

#[test]
fn letter_spacing_sets_advances_for_positive_negative_and_zero() {
    let html = r#"
        <div id="plain">aaaa</div>
        <div id="zero">aaaa</div>
        <div id="normal">aaaa</div>
        <div id="positive">aaaa</div>
        <div id="negative">aaaa</div>
        <div id="em">aaaa</div>
        <div id="calc">aaaa</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #plain, #zero, #normal, #positive, #negative, #em, #calc {
            width: 200px; font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #zero { letter-spacing: 0px; }
        #normal { letter-spacing: normal; }
        #positive { letter-spacing: 2px; }
        #negative { letter-spacing: -1px; }
        #em { letter-spacing: 0.25em; }
        #calc { letter-spacing: calc(1px + 0.25em); }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    for (id, spacing, width) in [
        ("plain", 0.0, 20.0),
        ("zero", 0.0, 20.0),
        ("normal", 0.0, 20.0),
        ("positive", 2.0, 28.0),
        ("negative", -1.0, 16.0),
        ("em", 2.5, 30.0),
        ("calc", 3.5, 34.0),
    ] {
        approx(style(&compilation, id).letter_spacing, spacing);
        let run = first_text_run(&compilation, id);
        assert_eq!(run.text, "aaaa", "{id}");
        assert_eq!(run.lines.len(), 1, "{id}");
        assert_eq!(run.lines[0].text, "aaaa", "{id}");
        approx(run.lines[0].rect.width, width);
        approx(run.style.letter_spacing, spacing);
    }

    let measurer = DeterministicTextMeasurer::default();
    let positive = first_text_run(&compilation, "positive");
    approx(measurer.measure("a", &positive.style).width, 7.0);
    approx(measurer.measure(" ", &positive.style).width, 7.0);
    approx(measurer.measure("abcd", &positive.style).width, 28.0);
    let negative = first_text_run(&compilation, "negative");
    approx(measurer.measure("aaaa", &negative.style).width, 16.0);

    let plain = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap">aaaa</div>"#,
        "html, body { margin: 0; }",
    );
    let zero = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap;letter-spacing:0px">aaaa</div>"#,
        "html, body { margin: 0; }",
    );
    let normal = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap;letter-spacing:normal">aaaa</div>"#,
        "html, body { margin: 0; }",
    );
    assert_eq!(
        first_text_run(&plain, "a"),
        first_text_run(&zero, "a"),
        "letter-spacing:0px must be layout-identical to the default"
    );
    assert_eq!(
        first_text_run(&plain, "a"),
        first_text_run(&normal, "a"),
        "letter-spacing:normal must be layout-identical to the default"
    );
}

#[test]
fn letter_spacing_affects_wrapping_white_space_tabs_and_inline_override() {
    let html = r#"
        <div id="wrap-pos">aaaa bbbb</div>
        <div id="wrap-zero">aaaa bbbb</div>
        <div id="wrap-neg">aaaa bbbb cccc</div>
        <div id="wrap-neg-zero">aaaa bbbb cccc</div>
        <div id="nowrap">aaaa bbbb</div>
        <div id="pre">aa   bb</div>
        <div id="tabs">a&#9;b</div>
        <div id="prewrap-pos">aaaa bbbb</div>
        <div id="prewrap-zero">aaaa bbbb</div>
        <div id="preline">aa bb
cc</div>
        <div id="inline-parent"><span id="inline-inherit">aa</span><span id="inline-override">bb</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #wrap-pos, #wrap-zero { width: 50px; font-size: 10px; line-height: 16px; }
        #wrap-pos { letter-spacing: 2px; }
        #wrap-neg, #wrap-neg-zero { width: 40px; font-size: 10px; line-height: 16px; }
        #wrap-neg { letter-spacing: -1px; }
        #nowrap { width: 30px; font-size: 10px; white-space: nowrap; letter-spacing: 2px; }
        #pre { width: 30px; font-size: 10px; white-space: pre; letter-spacing: 1px; }
        #tabs { width: 200px; font-size: 10px; white-space: pre; letter-spacing: 2px; }
        #prewrap-pos, #prewrap-zero { width: 50px; font-size: 10px; white-space: pre-wrap; }
        #prewrap-pos { letter-spacing: 2px; }
        #preline { width: 100px; font-size: 10px; white-space: pre-line; letter-spacing: 2px; }
        #inline-parent { width: 200px; font-size: 10px; white-space: nowrap; letter-spacing: 2px; }
        #inline-override { letter-spacing: -1px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let wrap_pos = first_text_run(&compilation, "wrap-pos");
    assert_eq!(wrap_pos.lines.len(), 2, "{:?}", wrap_pos.lines);
    assert_eq!(wrap_pos.lines[0].text, "aaaa");
    assert_eq!(wrap_pos.lines[1].text, "bbbb");
    approx(wrap_pos.lines[0].rect.width, 28.0);
    approx(wrap_pos.lines[1].rect.width, 28.0);

    let wrap_zero = first_text_run(&compilation, "wrap-zero");
    assert_eq!(wrap_zero.lines.len(), 1, "{:?}", wrap_zero.lines);
    assert_eq!(wrap_zero.lines[0].text, "aaaa bbbb");
    approx(wrap_zero.lines[0].rect.width, 45.0);

    let wrap_neg = first_text_run(&compilation, "wrap-neg");
    assert_eq!(wrap_neg.lines.len(), 2, "{:?}", wrap_neg.lines);
    assert_eq!(wrap_neg.lines[0].text, "aaaa bbbb");
    assert_eq!(wrap_neg.lines[1].text, "cccc");
    approx(wrap_neg.lines[0].rect.width, 36.0);
    approx(wrap_neg.lines[1].rect.width, 16.0);

    let wrap_neg_zero = first_text_run(&compilation, "wrap-neg-zero");
    assert_eq!(wrap_neg_zero.lines.len(), 3, "{:?}", wrap_neg_zero.lines);
    assert_eq!(wrap_neg_zero.lines[0].text, "aaaa");
    assert_eq!(wrap_neg_zero.lines[1].text, "bbbb");
    assert_eq!(wrap_neg_zero.lines[2].text, "cccc");
    for line in &wrap_neg_zero.lines {
        approx(line.rect.width, 20.0);
    }

    let nowrap = first_text_run(&compilation, "nowrap");
    assert_eq!(nowrap.lines.len(), 1);
    assert_eq!(nowrap.lines[0].text, "aaaa bbbb");
    approx(nowrap.lines[0].rect.width, 63.0);

    let pre = first_text_run(&compilation, "pre");
    assert_eq!(pre.lines.len(), 1, "{:?}", pre.lines);
    assert_eq!(pre.lines[0].text, "aa   bb");
    approx(pre.lines[0].rect.width, 42.0);

    let tabs = first_text_run(&compilation, "tabs");
    assert_eq!(tabs.lines.len(), 1, "{:?}", tabs.lines);
    assert_eq!(tabs.lines[0].text, format!("a{}b", " ".repeat(7)));
    approx(tabs.lines[0].rect.width, 63.0);

    let prewrap_pos = first_text_run(&compilation, "prewrap-pos");
    assert_eq!(prewrap_pos.lines.len(), 2, "{:?}", prewrap_pos.lines);
    assert_eq!(prewrap_pos.lines[0].text, "aaaa ");
    assert_eq!(prewrap_pos.lines[1].text, "bbbb");
    approx(prewrap_pos.lines[0].rect.width, 35.0);
    approx(prewrap_pos.lines[1].rect.width, 28.0);

    let prewrap_zero = first_text_run(&compilation, "prewrap-zero");
    assert_eq!(prewrap_zero.lines.len(), 1, "{:?}", prewrap_zero.lines);
    assert_eq!(prewrap_zero.lines[0].text, "aaaa bbbb");
    approx(prewrap_zero.lines[0].rect.width, 45.0);

    let preline = first_text_run(&compilation, "preline");
    assert_eq!(preline.lines.len(), 2, "{:?}", preline.lines);
    assert_eq!(preline.lines[0].text, "aa bb");
    assert_eq!(preline.lines[1].text, "cc");
    approx(preline.lines[0].rect.width, 35.0);
    approx(preline.lines[1].rect.width, 14.0);

    approx(style(&compilation, "inline-parent").letter_spacing, 2.0);
    approx(style(&compilation, "inline-inherit").letter_spacing, 2.0);
    approx(style(&compilation, "inline-override").letter_spacing, -1.0);
    let inherit_run = first_text_run(&compilation, "inline-inherit");
    let override_run = first_text_run(&compilation, "inline-override");
    assert_eq!(inherit_run.text, "aa");
    assert_eq!(override_run.text, "bb");
    approx(inherit_run.lines[0].rect.width, 14.0);
    approx(override_run.lines[0].rect.width, 8.0);
    approx(
        override_run.lines[0].rect.x - inherit_run.lines[0].rect.x,
        14.0,
    );
}

#[test]
fn letter_spacing_applies_to_alignment_and_text_breaking() {
    let html = r#"
        <div id="left">aaaa</div>
        <div id="center">aaaa</div>
        <div id="right">aaaa</div>
        <div id="justify">aaaa</div>
        <div id="anywhere">abcdef</div>
        <div id="break-all">abcdef</div>
        <div id="break-word">abcdef</div>
        <div id="no-break">abcdef</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #left, #center, #right, #justify {
            position: absolute; left: 0; width: 60px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
            letter-spacing: 2px;
        }
        #left { top: 0; }
        #center { top: 20px; text-align: center; }
        #right { top: 40px; text-align: right; }
        #justify { top: 60px; text-align: justify; }
        #anywhere, #break-all, #break-word, #no-break {
            width: 22px; font-size: 10px; line-height: 16px; letter-spacing: 2px;
        }
        #anywhere { overflow-wrap: anywhere; }
        #break-all { word-break: break-all; }
        #break-word { overflow-wrap: break-word; }
        #no-break { letter-spacing: 0px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    for (id, expected_offset) in [("left", 0.0), ("center", 16.0), ("right", 32.0), ("justify", 0.0)] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}");
        approx(run.lines[0].rect.width, 28.0);
        let parent = layout_box(&compilation, id);
        approx(run.lines[0].rect.x - parent.content.x, expected_offset);
    }

    for id in ["anywhere", "break-all", "break-word"] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 2, "{id}: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "abc", "{id}");
        assert_eq!(run.lines[1].text, "def", "{id}");
        approx(run.lines[0].rect.width, 21.0);
        approx(run.lines[1].rect.width, 21.0);
    }
    let no_break = first_text_run(&compilation, "no-break");
    assert_eq!(no_break.lines.len(), 1, "{:?}", no_break.lines);
    assert_eq!(no_break.lines[0].text, "abcdef");
    approx(no_break.lines[0].rect.width, 30.0);
}

#[test]
fn letter_spacing_applies_to_intrinsic_flex_grid_inline_block_and_utf8() {
    let html = r#"
        <div id="flex"><div id="flex-pre">aa   bb</div><div id="flex-nowrap">aa   bb</div></div>
        <div id="grid"><div id="grid-pre">aa   bb</div></div>
        <span id="ib-pre">aa   bb</span><span id="ib-nowrap">aa   bb</span>
        <span id="ib-anywhere">abcdefghij</span><span id="ib-normal">abcdefghij</span>
        <div id="utf8-wrap">日本語</div>
        <div id="utf8-e">ééé</div>
    "#;
    let css = r#"
        html, body { margin: 0; font-size: 10px; line-height: 12px; letter-spacing: 2px; }
        #flex { display: flex; width: 200px; gap: 10px; }
        #flex-pre { white-space: pre; flex: none; }
        #flex-nowrap { white-space: nowrap; flex: none; }
        #grid { display: grid; grid-template-columns: auto; width: 200px; }
        #grid-pre { white-space: pre; }
        #ib-pre, #ib-nowrap, #ib-anywhere, #ib-normal { display: inline-block; }
        #ib-pre { white-space: pre; }
        #ib-nowrap { white-space: nowrap; }
        #ib-anywhere { overflow-wrap: anywhere; }
        #ib-normal { white-space: nowrap; }
        #utf8-wrap { width: 15px; word-break: break-all; }
        #utf8-e { width: 15px; overflow-wrap: anywhere; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let flex_pre = layout_box(&compilation, "flex-pre");
    let flex_nowrap = layout_box(&compilation, "flex-nowrap");
    approx(flex_pre.content.width, 49.0);
    approx(flex_nowrap.content.width, 35.0);
    approx(flex_nowrap.content.x - flex_pre.content.x, 59.0);
    let flex_pre_text = first_text_run(&compilation, "flex-pre");
    assert_eq!(flex_pre_text.lines.len(), 1);
    assert_eq!(flex_pre_text.lines[0].text, "aa   bb");
    let flex_nowrap_text = first_text_run(&compilation, "flex-nowrap");
    assert_eq!(flex_nowrap_text.lines.len(), 1);
    assert_eq!(flex_nowrap_text.lines[0].text, "aa bb");

    approx(layout_box(&compilation, "grid-pre").content.width, 49.0);
    assert_eq!(first_text_run(&compilation, "grid-pre").lines[0].text, "aa   bb");

    approx(layout_box(&compilation, "ib-pre").content.width, 49.0);
    approx(layout_box(&compilation, "ib-nowrap").content.width, 35.0);
    approx(layout_box(&compilation, "ib-normal").content.width, 70.0);
    approx(layout_box(&compilation, "ib-anywhere").content.width, 7.0);

    let utf8_wrap = first_text_run(&compilation, "utf8-wrap");
    assert_eq!(utf8_wrap.lines.len(), 2, "{:?}", utf8_wrap.lines);
    assert_eq!(utf8_wrap.lines[0].text, "日本");
    assert_eq!(utf8_wrap.lines[1].text, "語");
    approx(utf8_wrap.lines[0].rect.width, 14.0);
    approx(utf8_wrap.lines[1].rect.width, 7.0);

    let utf8_e = first_text_run(&compilation, "utf8-e");
    assert_eq!(utf8_e.lines.len(), 2, "{:?}", utf8_e.lines);
    assert_eq!(utf8_e.lines[0].text, "éé");
    assert_eq!(utf8_e.lines[1].text, "é");
    approx(utf8_e.lines[0].rect.width, 14.0);
    approx(utf8_e.lines[1].rect.width, 7.0);
}

#[test]
fn letter_spacing_applies_to_forced_states_and_inherited_computed_em() {
    let html = r#"<div id="card"><span id="label">aaaa</span></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #card {
            width: 200px; font-size: 10px; line-height: 16px;
            white-space: nowrap; letter-spacing: -1px;
        }
        #card:hover { letter-spacing: 2px; }
        #card:focus { letter-spacing: 1.5em; }
    "#;
    let default = compile_html(html, css);
    assert!(default.diagnostics.is_empty(), "{:?}", default.diagnostics.as_slice());
    approx(style(&default, "card").letter_spacing, -1.0);
    approx(style(&default, "label").letter_spacing, -1.0);
    approx(first_text_run(&default, "label").lines[0].rect.width, 16.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    approx(style(&hovered, "card").letter_spacing, 2.0);
    approx(style(&hovered, "label").letter_spacing, 2.0);
    approx(first_text_run(&hovered, "label").lines[0].rect.width, 28.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    approx(style(&focused, "card").letter_spacing, 15.0);
    approx(style(&focused, "label").letter_spacing, 15.0);
    approx(first_text_run(&focused, "label").lines[0].rect.width, 80.0);
}
