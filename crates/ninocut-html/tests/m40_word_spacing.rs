//! M40 CSS word-spacing v1: parsing (normal, signed px/em/rem, absolute
//! calc()), inheritance/override, typed diagnostics and fallback, wrapping,
//! alignment, white-space/tabs, inline formatting, forced states, intrinsic
//! flex/grid/inline-block widths, extreme-negative fallback, and UTF-8 scalar
//! boundaries.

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

fn parse_word_spacing(input: &str, context: ValueContext) -> f32 {
    match parse_declared_value(PropertyId::WordSpacing, input, context) {
        Ok(PropertyValue::WordSpacing(value)) => value,
        Ok(other) => panic!("expected word-spacing for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid word-spacing {input:?}, got {error}"),
    }
}

fn assert_invalid(input: &str, message_part: &str) {
    let error = parse_declared_value(
        PropertyId::WordSpacing,
        input,
        ValueContext::default(),
    )
    .expect_err(&format!("expected invalid word-spacing {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
    assert_eq!(error.property, "word-spacing", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

fn assert_unsupported(input: &str, message_part: &str) {
    let error = parse_declared_value(
        PropertyId::WordSpacing,
        input,
        ValueContext::default(),
    )
    .expect_err(&format!("expected unsupported word-spacing {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Unsupported, "{input:?}: {error}");
    assert_eq!(error.property, "word-spacing", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

#[test]
fn word_spacing_parses_units_calc_and_rejects_invalid_and_unsupported_values() {
    assert!(is_supported_property("word-spacing"));
    assert_eq!(
        PropertyId::from_name("word-spacing"),
        Some(PropertyId::WordSpacing)
    );
    assert_eq!(PropertyId::WordSpacing.as_str(), "word-spacing");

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
        let value = parse_word_spacing(input, default);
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
        ("min(1px, 2em)", 1.0),
        ("max(1px, 2em)", 40.0),
        ("clamp(10px, 1em, 30px)", 20.0),
        ("calc(min(2em, 100px) + max(1px, 10px))", 50.0),
    ] {
        let value = parse_word_spacing(input, context);
        assert!(
            (value - expected).abs() < 1e-4,
            "{input}: expected {expected}, got {value}"
        );
    }

    for (input, message_part) in [
        ("", "expected a single word-spacing"),
        ("1px 2px", "expected a single word-spacing"),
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
        ("foo(1px)", "only calc(), min(), max(), and clamp() are supported as functions"),
    ] {
        assert_unsupported(input, message_part);
    }
}

#[test]
fn word_spacing_cascades_inherits_and_computes_px() {
    let html = r#"
        <div id="default">a</div>
        <div id="normal">a</div>
        <div id="positive">a</div>
        <div id="negative">a</div>
        <div id="zero-neg">a</div>
        <div id="em-parent"><span id="em-child">a</span></div>
        <div id="reset-parent" style="word-spacing: 5px"><span id="reset-child">a</span></div>
        <div id="rem">a</div>
        <div id="calc-em">a</div>
        <div id="calc-viewport">a</div>
        <div id="order">a</div>
        <div id="inline" style="word-spacing: 3px">a</div>
        <div id="custom">a</div>
        <div id="inline-bad" style="word-spacing: 2px; word-spacing: 10%">a</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #normal { word-spacing: 4px; word-spacing: NORMAL; }
        #positive { word-spacing: 2.5px; }
        #negative { word-spacing: -1.25px; }
        #zero-neg { word-spacing: -0px; }
        #em-parent { font-size: 10px; word-spacing: 0.5em; }
        #em-child { font-size: 20px; }
        #reset-child { word-spacing: normal; }
        #rem { font-size: 10px; word-spacing: 0.5rem; }
        #calc-em { font-size: 20px; word-spacing: calc(1em + 2px); }
        #calc-viewport { word-spacing: calc(1vw + 1vh); }
        #order { word-spacing: 1px; word-spacing: 3px; }
        #inline { word-spacing: 7px; }
        #custom { --spacing: 0.25rem; word-spacing: var(--spacing); }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported word-spacing must not emit html_unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    approx(style(&compilation, "default").word_spacing, 0.0);
    approx(style(&compilation, "normal").word_spacing, 0.0);
    approx(style(&compilation, "positive").word_spacing, 2.5);
    approx(style(&compilation, "negative").word_spacing, -1.25);
    let zero_bits = style(&compilation, "zero-neg").word_spacing.to_bits();
    assert_eq!(zero_bits, 0, "negative zero must normalize to +0.0");
    approx(style(&compilation, "em-parent").word_spacing, 5.0);
    approx(style(&compilation, "em-child").word_spacing, 5.0);
    approx(style(&compilation, "reset-parent").word_spacing, 5.0);
    approx(style(&compilation, "reset-child").word_spacing, 0.0);
    approx(style(&compilation, "rem").word_spacing, 8.0);
    approx(style(&compilation, "calc-em").word_spacing, 22.0);
    approx(style(&compilation, "calc-viewport").word_spacing, 7.0);
    approx(style(&compilation, "order").word_spacing, 3.0);
    approx(style(&compilation, "inline").word_spacing, 3.0);
    approx(style(&compilation, "custom").word_spacing, 4.0);
    approx(style(&compilation, "inline-bad").word_spacing, 2.0);
    approx(style(&compilation, "inline").letter_spacing, 0.0);

    let inline_bad = compilation
        .diagnostics
        .iter()
        .find(|d| d.code == DiagnosticCode::InvalidValue && d.selector.as_deref() == Some("inline style"))
        .expect("inline invalid word-spacing diagnostic");
    assert!(inline_bad.message.contains("word-spacing"), "{inline_bad:?}");
    assert!(inline_bad.location.is_some(), "{inline_bad:?}");
}

#[test]
fn word_spacing_diagnostics_are_typed_and_preserve_fallback_values() {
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
        "#unsupported-fn",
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
            #invalid-percent { word-spacing: 2px; word-spacing: 10%; }
            #invalid-zero-percent { word-spacing: 2px; word-spacing: 0%; }
            #invalid-calc-percent { word-spacing: 2px; word-spacing: calc(25%); }
            #invalid-calc-zero-percent { word-spacing: 2px; word-spacing: calc(0%); }
            #invalid-mixed-calc-percent { word-spacing: 2px; word-spacing: calc(1px + 25%); }
            #invalid-calc-zero-mixed { word-spacing: 2px; word-spacing: calc(1px + 0%); }
            #invalid-calc-sub-zero { word-spacing: 2px; word-spacing: calc(50% - 50%); }
            #invalid-dup { word-spacing: 2px; word-spacing: 1px 2px; }
            #invalid-number { word-spacing: 2px; word-spacing: 2; }
            #invalid-calc-number { word-spacing: 2px; word-spacing: calc(2); }
            #invalid-calc-empty { word-spacing: 2px; word-spacing: calc(); }
            #invalid-calc-divzero { word-spacing: 2px; word-spacing: calc(1px / 0); }
            #unsupported-pt { word-spacing: 2px; word-spacing: 1pt; }
            #unsupported-ch { word-spacing: 2px; word-spacing: 1ch; }
            #unsupported-vw { word-spacing: 2px; word-spacing: 1vw; }
            #unsupported-ex { word-spacing: 2px; word-spacing: 2ex; }
            #unsupported-cm { word-spacing: 2px; word-spacing: 1cm; }
            #unsupported-auto { word-spacing: 2px; word-spacing: auto; }
            #unsupported-inherit { word-spacing: 2px; word-spacing: inherit; }
            #unsupported-initial { word-spacing: 2px; word-spacing: initial; }
            #unsupported-unset { word-spacing: 2px; word-spacing: unset; }
            #unsupported-calc-pt { word-spacing: 2px; word-spacing: calc(1pt); }
            #unsupported-fn { word-spacing: 2px; word-spacing: foo(1px); }
        "#
    );
    let compilation = compile_html(&html, "");
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported word-spacing must never emit html_unsupported_property: {:?}",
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
            assert!(diagnostic.message.contains("word-spacing"), "{diagnostic:?}");
        }
        if let Some(selector) = diagnostic.selector.as_deref() {
            let id = selector.trim_start_matches('#');
            approx(style(&compilation, id).word_spacing, 2.0);
        }
    }
}

#[test]
fn word_spacing_sets_space_advances_for_positive_negative_zero_and_extremes() {
    let html = r#"
        <div id="plain">aa bb</div>
        <div id="zero">aa bb</div>
        <div id="normal">aa bb</div>
        <div id="positive">aa bb</div>
        <div id="negative">aa bb</div>
        <div id="em">aa bb</div>
        <div id="calc">aa bb</div>
        <div id="both">aa bb</div>
        <div id="nbsp">aa&nbsp;bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #plain, #zero, #normal, #positive, #negative, #em, #calc, #both, #nbsp {
            width: 200px; font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #zero { word-spacing: 0px; }
        #normal { word-spacing: normal; }
        #positive { word-spacing: 2px; }
        #negative { word-spacing: -1px; }
        #em { word-spacing: 0.25em; }
        #calc { word-spacing: calc(1px + 0.25em); }
        #both { letter-spacing: 2px; word-spacing: 3px; }
        #nbsp { word-spacing: 2px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    for (id, spacing, width) in [
        ("plain", 0.0, 25.0),
        ("zero", 0.0, 25.0),
        ("normal", 0.0, 25.0),
        ("positive", 2.0, 27.0),
        ("negative", -1.0, 24.0),
        ("em", 2.5, 27.5),
        ("calc", 3.5, 28.5),
        ("both", 3.0, 38.0),
        ("nbsp", 2.0, 25.0),
    ] {
        approx(style(&compilation, id).word_spacing, spacing);
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}");
        approx(run.lines[0].rect.width, width);
        approx(run.style.word_spacing, spacing);
        if id == "nbsp" {
            assert_eq!(run.lines[0].text, "aa\u{a0}bb");
        } else {
            assert_eq!(run.lines[0].text, "aa bb");
        }
    }
    let both_run = first_text_run(&compilation, "both");
    approx(both_run.style.letter_spacing, 2.0);
    approx(both_run.style.word_spacing, 3.0);
    let plain_run = first_text_run(&compilation, "plain");
    approx(plain_run.style.letter_spacing, 0.0);

    let measurer = DeterministicTextMeasurer::default();
    let positive = first_text_run(&compilation, "positive");
    approx(measurer.measure("a", &positive.style).width, 5.0);
    approx(measurer.measure(" ", &positive.style).width, 7.0);
    approx(measurer.measure("aa bb", &positive.style).width, 27.0);
    approx(measurer.measure("aa  bb", &positive.style).width, 34.0);
    approx(measurer.measure("aa bb cc", &positive.style).width, 44.0);
    approx(measurer.measure("aa\u{a0}bb", &positive.style).width, 25.0);
    let negative = first_text_run(&compilation, "negative");
    approx(measurer.measure(" ", &negative.style).width, 4.0);
    approx(measurer.measure("aa bb", &negative.style).width, 24.0);

    let plain = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap">aa bb</div>"#,
        "html, body { margin: 0; }",
    );
    let zero = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap;word-spacing:0px">aa bb</div>"#,
        "html, body { margin: 0; }",
    );
    let normal = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap;word-spacing:normal">aa bb</div>"#,
        "html, body { margin: 0; }",
    );
    let zero_neg = compile_html(
        r#"<div id="a" style="width:200px;font-size:10px;white-space:nowrap;word-spacing:-0px">aa bb</div>"#,
        "html, body { margin: 0; }",
    );
    assert_eq!(
        first_text_run(&plain, "a"),
        first_text_run(&zero, "a"),
        "word-spacing:0px must be layout-identical to the default"
    );
    assert_eq!(
        first_text_run(&plain, "a"),
        first_text_run(&normal, "a"),
        "word-spacing:normal must be layout-identical to the default"
    );
    assert_eq!(
        first_text_run(&plain, "a"),
        first_text_run(&zero_neg, "a"),
        "word-spacing:-0px must be layout-identical to the default"
    );
}

#[test]
fn word_spacing_affects_wrapping_white_space_tabs_and_hard_breaks() {
    let html = r#"
        <div id="wrap-pos">aaaa bbbb</div>
        <div id="wrap-zero">aaaa bbbb</div>
        <div id="wrap-neg">aaaa bbbb</div>
        <div id="wrap-neg-zero">aaaa bbbb</div>
        <div id="nowrap">aaaa bbbb</div>
        <div id="collapsed">   aa   bb   </div>
        <div id="pre">aa   bb</div>
        <div id="tabs">a&#9;b</div>
        <div id="tabs-zero">a&#9;b</div>
        <div id="tabs-mixed">a &#9;b</div>
        <div id="tabs-mixed-zero">a &#9;b</div>
        <div id="prewrap-pos">aaaa bbbb</div>
        <div id="prewrap-zero">aaaa bbbb</div>
        <div id="preline">aa bb
cc</div>
        <div id="breakspaces">aa bb</div>
        <div id="pre-newline">aa
bb</div>
        <div id="br">aa<br>bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #wrap-pos, #wrap-zero { width: 46px; font-size: 10px; line-height: 16px; }
        #wrap-pos { word-spacing: 2px; }
        #wrap-neg, #wrap-neg-zero { width: 43px; font-size: 10px; line-height: 16px; }
        #wrap-neg { word-spacing: -2px; }
        #nowrap { width: 30px; font-size: 10px; line-height: 16px; white-space: nowrap; word-spacing: 2px; }
        #collapsed { width: 200px; font-size: 10px; line-height: 16px; white-space: nowrap; word-spacing: 2px; }
        #pre { width: 200px; font-size: 10px; line-height: 16px; white-space: pre; word-spacing: 2px; }
        #tabs, #tabs-zero, #tabs-mixed, #tabs-mixed-zero {
            width: 200px; font-size: 10px; line-height: 16px; white-space: pre;
        }
        #tabs, #tabs-mixed { word-spacing: 2px; }
        #prewrap-pos, #prewrap-zero { width: 46px; font-size: 10px; line-height: 16px; white-space: pre-wrap; }
        #prewrap-pos { word-spacing: 2px; }
        #preline { width: 100px; font-size: 10px; line-height: 16px; white-space: pre-line; word-spacing: 2px; }
        #breakspaces { width: 20px; font-size: 10px; line-height: 16px; white-space: break-spaces; word-spacing: 2px; }
        #pre-newline, #br { width: 100px; font-size: 10px; line-height: 16px; word-spacing: 2px; }
        #pre-newline { white-space: pre; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let wrap_pos = first_text_run(&compilation, "wrap-pos");
    assert_eq!(wrap_pos.lines.len(), 2, "{:?}", wrap_pos.lines);
    assert_eq!(wrap_pos.lines[0].text, "aaaa");
    assert_eq!(wrap_pos.lines[1].text, "bbbb");
    approx(wrap_pos.lines[0].rect.width, 20.0);
    approx(wrap_pos.lines[1].rect.width, 20.0);

    let wrap_zero = first_text_run(&compilation, "wrap-zero");
    assert_eq!(wrap_zero.lines.len(), 1, "{:?}", wrap_zero.lines);
    assert_eq!(wrap_zero.lines[0].text, "aaaa bbbb");
    approx(wrap_zero.lines[0].rect.width, 45.0);

    let wrap_neg = first_text_run(&compilation, "wrap-neg");
    assert_eq!(wrap_neg.lines.len(), 1, "{:?}", wrap_neg.lines);
    assert_eq!(wrap_neg.lines[0].text, "aaaa bbbb");
    approx(wrap_neg.lines[0].rect.width, 43.0);

    let wrap_neg_zero = first_text_run(&compilation, "wrap-neg-zero");
    assert_eq!(wrap_neg_zero.lines.len(), 2, "{:?}", wrap_neg_zero.lines);
    assert_eq!(wrap_neg_zero.lines[0].text, "aaaa");
    assert_eq!(wrap_neg_zero.lines[1].text, "bbbb");
    approx(wrap_neg_zero.lines[0].rect.width, 20.0);
    approx(wrap_neg_zero.lines[1].rect.width, 20.0);

    let nowrap = first_text_run(&compilation, "nowrap");
    assert_eq!(nowrap.lines.len(), 1);
    assert_eq!(nowrap.lines[0].text, "aaaa bbbb");
    approx(nowrap.lines[0].rect.width, 47.0);

    let collapsed = first_text_run(&compilation, "collapsed");
    assert_eq!(collapsed.lines.len(), 1, "{:?}", collapsed.lines);
    assert_eq!(collapsed.lines[0].text, "aa bb");
    approx(collapsed.lines[0].rect.width, 27.0);

    let pre = first_text_run(&compilation, "pre");
    assert_eq!(pre.lines.len(), 1, "{:?}", pre.lines);
    assert_eq!(pre.lines[0].text, "aa   bb");
    approx(pre.lines[0].rect.width, 41.0);

    let tabs = first_text_run(&compilation, "tabs");
    assert_eq!(tabs.lines.len(), 1, "{:?}", tabs.lines);
    assert_eq!(tabs.lines[0].text, format!("a{}b", " ".repeat(7)));
    assert_eq!(
        tabs.lines[0].tab_generated_space_offsets,
        vec![1usize, 2, 3, 4, 5, 6, 7]
    );
    approx(tabs.lines[0].rect.width, 45.0);
    let tabs_zero = first_text_run(&compilation, "tabs-zero");
    approx(tabs_zero.lines[0].rect.width, 45.0);
    assert_eq!(tabs_zero.lines[0].text, tabs.lines[0].text);

    let tabs_mixed = first_text_run(&compilation, "tabs-mixed");
    assert_eq!(tabs_mixed.lines.len(), 1, "{:?}", tabs_mixed.lines);
    assert_eq!(tabs_mixed.lines[0].text, format!("a{}b", " ".repeat(7)));
    assert_eq!(
        tabs_mixed.lines[0].tab_generated_space_offsets,
        vec![2usize, 3, 4, 5, 6, 7]
    );
    approx(tabs_mixed.lines[0].rect.width, 47.0);
    let tabs_mixed_zero = first_text_run(&compilation, "tabs-mixed-zero");
    approx(tabs_mixed_zero.lines[0].rect.width, 45.0);

    let prewrap_pos = first_text_run(&compilation, "prewrap-pos");
    assert_eq!(prewrap_pos.lines.len(), 2, "{:?}", prewrap_pos.lines);
    assert_eq!(prewrap_pos.lines[0].text, "aaaa ");
    assert_eq!(prewrap_pos.lines[1].text, "bbbb");
    approx(prewrap_pos.lines[0].rect.width, 27.0);
    approx(prewrap_pos.lines[1].rect.width, 20.0);

    let prewrap_zero = first_text_run(&compilation, "prewrap-zero");
    assert_eq!(prewrap_zero.lines.len(), 1, "{:?}", prewrap_zero.lines);
    assert_eq!(prewrap_zero.lines[0].text, "aaaa bbbb");
    approx(prewrap_zero.lines[0].rect.width, 45.0);

    let preline = first_text_run(&compilation, "preline");
    assert_eq!(preline.lines.len(), 2, "{:?}", preline.lines);
    assert_eq!(preline.lines[0].text, "aa bb");
    assert_eq!(preline.lines[1].text, "cc");
    approx(preline.lines[0].rect.width, 27.0);
    approx(preline.lines[1].rect.width, 10.0);

    let breakspaces = first_text_run(&compilation, "breakspaces");
    assert_eq!(breakspaces.lines.len(), 2, "{:?}", breakspaces.lines);
    assert_eq!(breakspaces.lines[0].text, "aa ");
    assert_eq!(breakspaces.lines[1].text, "bb");
    approx(breakspaces.lines[0].rect.width, 17.0);
    approx(breakspaces.lines[1].rect.width, 10.0);

    let pre_newline = first_text_run(&compilation, "pre-newline");
    assert_eq!(pre_newline.lines.len(), 2, "{:?}", pre_newline.lines);
    assert_eq!(pre_newline.lines[0].text, "aa");
    assert_eq!(pre_newline.lines[1].text, "bb");
    approx(pre_newline.lines[0].rect.width, 10.0);
    approx(pre_newline.lines[1].rect.width, 10.0);

    let br_box = layout_box(&compilation, "br");
    let br_runs: Vec<&ninocut_html::TextRun> = br_box
        .children
        .iter()
        .filter_map(|child| compilation.layout.get(*child))
        .filter_map(|layout_box| layout_box.text.as_ref())
        .collect();
    assert_eq!(br_runs.len(), 2, "{br_runs:?}");
    assert_eq!(br_runs[0].lines.len(), 1, "{:?}", br_runs[0].lines);
    assert_eq!(br_runs[1].lines.len(), 1, "{:?}", br_runs[1].lines);
    assert_eq!(br_runs[0].lines[0].text, "aa");
    assert_eq!(br_runs[1].lines[0].text, "bb");
    approx(br_runs[0].lines[0].rect.width, 10.0);
    approx(br_runs[1].lines[0].rect.width, 10.0);
    approx(
        br_runs[1].lines[0].rect.y - br_runs[0].lines[0].rect.y,
        16.0,
    );
}

#[test]
fn word_spacing_applies_to_alignment_text_breaking_and_inline_override() {
    let html = r#"
        <div id="left">aaaa bbbb</div>
        <div id="center">aaaa bbbb</div>
        <div id="right">aaaa bbbb</div>
        <div id="justify">aaaa bbbb</div>
        <div id="anywhere">abcdef</div>
        <div id="break-all">abcdef</div>
        <div id="break-word">abcdef</div>
        <div id="no-break">abcdef</div>
        <div id="inline-parent"><span id="inline-inherit">aa bb</span><span id="inline-override">cc dd</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #left, #center, #right, #justify {
            position: absolute; left: 0; width: 87px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
            word-spacing: 2px;
        }
        #left { top: 0; }
        #center { top: 20px; text-align: center; }
        #right { top: 40px; text-align: right; }
        #justify { top: 60px; text-align: justify; }
        #anywhere, #break-all, #break-word, #no-break {
            width: 17px; font-size: 10px; line-height: 16px; word-spacing: 2px;
        }
        #anywhere { overflow-wrap: anywhere; }
        #break-all { word-break: break-all; }
        #break-word { overflow-wrap: break-word; }
        #no-break { white-space: nowrap; }
        #inline-parent { width: 300px; font-size: 10px; line-height: 16px; white-space: nowrap; word-spacing: 2px; }
        #inline-override { word-spacing: -1px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    for (id, expected_offset) in [("left", 0.0), ("center", 20.0), ("right", 40.0), ("justify", 0.0)] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}");
        approx(run.lines[0].rect.width, 47.0);
        let parent = layout_box(&compilation, id);
        approx(run.lines[0].rect.x - parent.content.x, expected_offset);
    }

    for id in ["anywhere", "break-all", "break-word"] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 2, "{id}: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "abc", "{id}");
        assert_eq!(run.lines[1].text, "def", "{id}");
        approx(run.lines[0].rect.width, 15.0);
        approx(run.lines[1].rect.width, 15.0);
    }
    let no_break = first_text_run(&compilation, "no-break");
    assert_eq!(no_break.lines.len(), 1, "{:?}", no_break.lines);
    assert_eq!(no_break.lines[0].text, "abcdef");
    approx(no_break.lines[0].rect.width, 30.0);

    approx(style(&compilation, "inline-parent").word_spacing, 2.0);
    approx(style(&compilation, "inline-inherit").word_spacing, 2.0);
    approx(style(&compilation, "inline-override").word_spacing, -1.0);
    let inherit_run = first_text_run(&compilation, "inline-inherit");
    let override_run = first_text_run(&compilation, "inline-override");
    assert_eq!(inherit_run.lines[0].text, "aa bb");
    assert_eq!(override_run.lines[0].text, "cc dd");
    approx(inherit_run.lines[0].rect.width, 27.0);
    approx(override_run.lines[0].rect.width, 24.0);
    approx(
        override_run.lines[0].rect.x - inherit_run.lines[0].rect.x,
        27.0,
    );
}

#[test]
fn word_spacing_applies_to_intrinsic_flex_grid_inline_block_and_utf8() {
    let html = r#"
        <div id="flex"><div id="flex-pre">aa   bb</div><div id="flex-nowrap">aa   bb</div></div>
        <div id="grid"><div id="grid-pre">aa   bb</div></div>
        <span id="ib-pre">aa   bb</span><span id="ib-nowrap">aa   bb</span>
        <span id="ib-pre-neg">aa   bb</span><span id="ib-nowrap-neg">aa   bb</span>
        <span id="ib-anywhere">abcdefghij</span><span id="ib-normal">abcdefghij</span>
        <div id="utf8-wrap">日本語</div>
        <div id="utf8-e">ééé</div>
        <div id="nbsp">aa&nbsp;bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; font-size: 10px; line-height: 12px; word-spacing: 2px; }
        #flex { display: flex; width: 200px; gap: 10px; }
        #flex-pre { white-space: pre; flex: none; }
        #flex-nowrap { white-space: nowrap; flex: none; }
        #grid { display: grid; grid-template-columns: auto; width: 200px; }
        #grid-pre { white-space: pre; }
        #ib-pre, #ib-nowrap, #ib-pre-neg, #ib-nowrap-neg, #ib-anywhere, #ib-normal { display: inline-block; }
        #ib-pre { white-space: pre; }
        #ib-nowrap { white-space: nowrap; }
        #ib-pre-neg { white-space: pre; word-spacing: -2px; }
        #ib-nowrap-neg { white-space: nowrap; word-spacing: -2px; }
        #ib-anywhere { overflow-wrap: anywhere; }
        #ib-normal { white-space: nowrap; }
        #utf8-wrap { width: 10px; word-break: break-all; }
        #utf8-e { width: 10px; overflow-wrap: anywhere; }
        #nbsp { width: 200px; white-space: nowrap; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let flex_pre = layout_box(&compilation, "flex-pre");
    let flex_nowrap = layout_box(&compilation, "flex-nowrap");
    approx(flex_pre.content.width, 41.0);
    approx(flex_nowrap.content.width, 27.0);
    approx(flex_nowrap.content.x - flex_pre.content.x, 51.0);
    let flex_pre_text = first_text_run(&compilation, "flex-pre");
    assert_eq!(flex_pre_text.lines.len(), 1);
    assert_eq!(flex_pre_text.lines[0].text, "aa   bb");
    let flex_nowrap_text = first_text_run(&compilation, "flex-nowrap");
    assert_eq!(flex_nowrap_text.lines.len(), 1);
    assert_eq!(flex_nowrap_text.lines[0].text, "aa bb");

    approx(layout_box(&compilation, "grid-pre").content.width, 41.0);
    assert_eq!(first_text_run(&compilation, "grid-pre").lines[0].text, "aa   bb");

    approx(layout_box(&compilation, "ib-pre").content.width, 41.0);
    approx(layout_box(&compilation, "ib-nowrap").content.width, 27.0);
    approx(layout_box(&compilation, "ib-pre-neg").content.width, 29.0);
    approx(layout_box(&compilation, "ib-nowrap-neg").content.width, 23.0);
    approx(layout_box(&compilation, "ib-normal").content.width, 50.0);
    approx(layout_box(&compilation, "ib-anywhere").content.width, 5.0);

    let utf8_wrap = first_text_run(&compilation, "utf8-wrap");
    assert_eq!(utf8_wrap.lines.len(), 2, "{:?}", utf8_wrap.lines);
    assert_eq!(utf8_wrap.lines[0].text, "日本");
    assert_eq!(utf8_wrap.lines[1].text, "語");
    approx(utf8_wrap.lines[0].rect.width, 10.0);
    approx(utf8_wrap.lines[1].rect.width, 5.0);

    let utf8_e = first_text_run(&compilation, "utf8-e");
    assert_eq!(utf8_e.lines.len(), 2, "{:?}", utf8_e.lines);
    assert_eq!(utf8_e.lines[0].text, "éé");
    assert_eq!(utf8_e.lines[1].text, "é");
    approx(utf8_e.lines[0].rect.width, 10.0);
    approx(utf8_e.lines[1].rect.width, 5.0);

    let nbsp = first_text_run(&compilation, "nbsp");
    assert_eq!(nbsp.lines.len(), 1, "{:?}", nbsp.lines);
    assert_eq!(nbsp.lines[0].text, "aa\u{a0}bb");
    approx(nbsp.lines[0].rect.width, 25.0);
}

#[test]
fn word_spacing_applies_to_forced_states_and_inherited_computed_em() {
    let html = r#"<div id="card"><span id="label">aa bb</span></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #card {
            width: 200px; font-size: 10px; line-height: 16px;
            white-space: nowrap; word-spacing: -1px;
        }
        #card:hover { word-spacing: 2px; }
        #card:focus { word-spacing: 1.5em; }
    "#;
    let default = compile_html(html, css);
    assert!(default.diagnostics.is_empty(), "{:?}", default.diagnostics.as_slice());
    approx(style(&default, "card").word_spacing, -1.0);
    approx(style(&default, "label").word_spacing, -1.0);
    approx(first_text_run(&default, "label").lines[0].rect.width, 24.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("card", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    approx(style(&hovered, "card").word_spacing, 2.0);
    approx(style(&hovered, "label").word_spacing, 2.0);
    approx(first_text_run(&hovered, "label").lines[0].rect.width, 27.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("card", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    approx(style(&focused, "card").word_spacing, 15.0);
    approx(style(&focused, "label").word_spacing, 15.0);
    approx(first_text_run(&focused, "label").lines[0].rect.width, 40.0);
}

#[test]
fn word_spacing_extreme_negative_uses_deterministic_fallback() {
    let html = r#"
        <div id="zero">aa bb</div>
        <div id="neg-one">aa bb</div>
        <div id="extreme">aa bb</div>
        <div id="extreme-pre">aa bb</div>
        <div id="extreme-letter">aa bb</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #zero, #neg-one, #extreme, #extreme-pre, #extreme-letter {
            width: 200px; font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #neg-one { word-spacing: -1px; }
        #extreme { word-spacing: -100px; }
        #extreme-pre { white-space: pre; word-spacing: -100px; }
        #extreme-letter { letter-spacing: 2px; word-spacing: -100px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    let zero = first_text_run(&compilation, "zero");
    approx(zero.lines[0].rect.width, 25.0);
    let neg_one = first_text_run(&compilation, "neg-one");
    approx(neg_one.lines[0].rect.width, 24.0);

    for (id, expected) in [("extreme", 25.0), ("extreme-pre", 25.0), ("extreme-letter", 33.0)] {
        let run = first_text_run(&compilation, id);
        assert_eq!(run.lines.len(), 1, "{id}: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "aa bb", "{id}");
        assert!(
            run.lines[0].rect.width.is_finite() && run.lines[0].rect.width >= 0.0,
            "{id}: non-finite or negative width {}",
            run.lines[0].rect.width
        );
        approx(run.lines[0].rect.width, expected);
    }
    approx(first_text_run(&compilation, "extreme").style.word_spacing, -100.0);
    approx(first_text_run(&compilation, "extreme-letter").style.letter_spacing, 2.0);

    let measurer = DeterministicTextMeasurer::default();
    let extreme = first_text_run(&compilation, "extreme");
    approx(measurer.measure(" ", &extreme.style).width, 5.0);
    approx(measurer.measure("aa bb", &extreme.style).width, 25.0);
    approx(measurer.measure("aa  bb", &extreme.style).width, 30.0);
}
