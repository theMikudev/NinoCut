//! Security regressions for CSS font-size bounds and tab expansion.

use ninocut_html::{
    compile, compile_with_measurer, parse_declared_value, Compilation, CompileError,
    CompileOptions, DiagnosticCode, KeyframeDeclaration, PropertyId, PropertyValue, Size,
    TextMeasurer, TextMetrics, TextStyle, ValueContext, ValueErrorKind, MAX_FONT_SIZE,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn element(compilation: &Compilation, id: &str) -> ninocut_html::NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn font_size(compilation: &Compilation, id: &str) -> f32 {
    compilation
        .style(element(compilation, id))
        .unwrap_or_else(|| panic!("missing style for html:{id}"))
        .font_size
}

fn text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a ninocut_html::TextRun {
    let parent = compilation
        .layout_box(element(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box for html:{id}"));
    let child = *parent.children.first().expect("text child");
    compilation
        .layout
        .get(child)
        .and_then(|layout_box| layout_box.text.as_ref())
        .expect("text run")
}

fn assert_computed_font_sizes_bounded(compilation: &Compilation) {
    for node in compilation.dom.elements() {
        let style = compilation.style(node).expect("element style");
        assert!(
            style.font_size.is_finite(),
            "non-finite computed font size: {}",
            style.font_size
        );
        assert!(style.font_size > 0.0, "non-positive computed font size");
        assert!(
            style.font_size <= MAX_FONT_SIZE,
            "computed font size {} exceeds {MAX_FONT_SIZE}",
            style.font_size
        );
    }
}

fn assert_rect_finite(rect: ninocut_core::Rect, context: &str) {
    for (name, value) in [
        ("x", rect.x),
        ("y", rect.y),
        ("width", rect.width),
        ("height", rect.height),
    ] {
        assert!(
            value.is_finite(),
            "non-finite {name} in {context}: {value}"
        );
    }
}

fn assert_layout_finite(compilation: &Compilation) {
    for (id, layout_box) in compilation.layout.iter() {
        let context = format!("box {}", id.index());
        assert_rect_finite(layout_box.content, &context);
        assert_rect_finite(layout_box.bounds(), &context);
        if let Some(text) = &layout_box.text {
            for line in &text.lines {
                assert_rect_finite(line.rect, &format!("{context} line {:?}", line.text));
            }
        }
    }
}

#[test]
fn declared_font_size_enforces_finite_positive_maximum_across_units_and_calc() {
    let context = ValueContext::default();
    let invalid = [
        "1e38px",
        "1e39px",
        "4097px",
        "4096.5px",
        "1e38em",
        "256.1em",
        "1e38rem",
        "1e38%",
        "25700%",
        "-1px",
        "-0.5em",
        "0px",
        "0",
        "calc(1e38px)",
        "calc(4096px + 1px)",
        "calc(1e38px * 1e38)",
        "calc(1px / 0)",
        "calc(0px / 0)",
        "calc(-1px)",
        "calc(0px)",
    ];
    for value in invalid {
        let error = parse_declared_value(PropertyId::FontSize, value, context)
            .expect_err(&format!("font-size {value} must be rejected"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Invalid,
            "font-size {value} must be html_invalid_value: {error:?}"
        );
        assert_eq!(error.property, "font-size");
        assert!(!error.message.is_empty());
    }
    for value in ["1e38px", "4097px", "calc(1e38px)", "calc(4096px + 1px)"] {
        let error = parse_declared_value(PropertyId::FontSize, value, context)
            .expect_err("over-limit font size must be rejected");
        assert!(
            error.message.contains(&MAX_FONT_SIZE.to_string()),
            "error should name the maximum for {value}: {error:?}"
        );
    }

    let max_parent = ValueContext {
        font_size: MAX_FONT_SIZE,
        parent_font_size: MAX_FONT_SIZE,
        root_font_size: MAX_FONT_SIZE,
        ..ValueContext::default()
    };
    let over_em = parse_declared_value(PropertyId::FontSize, "2em", max_parent)
        .expect_err("2em of the maximum parent size exceeds the maximum");
    assert_eq!(over_em.kind, ValueErrorKind::Invalid);
    let over_rem = parse_declared_value(PropertyId::FontSize, "1.01rem", max_parent)
        .expect_err("rem above the maximum root size must be rejected");
    assert_eq!(over_rem.kind, ValueErrorKind::Invalid);
    let over_percent = parse_declared_value(PropertyId::FontSize, "150%", max_parent)
        .expect_err("percentage above the maximum parent size must be rejected");
    assert_eq!(over_percent.kind, ValueErrorKind::Invalid);

    let non_finite_contexts = [
        ValueContext {
            parent_font_size: f32::INFINITY,
            ..context
        },
        ValueContext {
            parent_font_size: f32::NAN,
            ..context
        },
    ];
    for non_finite in non_finite_contexts {
        let error = parse_declared_value(PropertyId::FontSize, "1em", non_finite)
            .expect_err("non-finite em resolution must be rejected");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("finite"), "{}", error.message);
    }
    for root_font_size in [f32::INFINITY, f32::NAN] {
        let non_finite = ValueContext {
            root_font_size,
            ..context
        };
        let error = parse_declared_value(PropertyId::FontSize, "1rem", non_finite)
            .expect_err("non-finite rem resolution must be rejected");
        assert_eq!(error.kind, ValueErrorKind::Invalid);
        assert!(error.message.contains("finite"), "{}", error.message);
    }

    let valid = [
        ("medium", 16.0),
        ("small", 13.0),
        ("large", 18.0),
        ("4096px", 4096.0),
        ("256em", 4096.0),
        ("25600%", 4096.0),
        ("calc(2048px + 2048px)", 4096.0),
        ("calc(256em)", 4096.0),
    ];
    for (value, expected) in valid {
        match parse_declared_value(PropertyId::FontSize, value, context)
            .unwrap_or_else(|error| panic!("font-size {value} should parse: {error:?}"))
        {
            PropertyValue::FontSize(size) => {
                assert!((size - expected).abs() <= 0.05, "{value}: {size} != {expected}");
            }
            other => panic!("unexpected value for {value}: {other:?}"),
        }
    }
    match parse_declared_value(PropertyId::FontSize, "1rem", max_parent).expect("max rem")
    {
        PropertyValue::FontSize(size) => assert!((size - MAX_FONT_SIZE).abs() <= 0.05),
        other => panic!("unexpected max rem value: {other:?}"),
    }
    let unsupported = parse_declared_value(PropertyId::FontSize, "giant", context)
        .expect_err("unknown font-size keyword stays unsupported");
    assert_eq!(unsupported.kind, ValueErrorKind::Unsupported);

    let keyframe_invalid = KeyframeDeclaration {
        property: PropertyId::FontSize,
        value: "1e38px".to_owned(),
    }
    .parse_value(context)
    .expect_err("huge keyframe font-size must be rejected");
    assert_eq!(keyframe_invalid.kind, ValueErrorKind::Invalid);
    let keyframe_calc_invalid = KeyframeDeclaration {
        property: PropertyId::FontSize,
        value: "calc(1px / 0)".to_owned(),
    }
    .parse_value(context)
    .expect_err("non-finite calc keyframe font-size must be rejected");
    assert_eq!(keyframe_calc_invalid.kind, ValueErrorKind::Invalid);
    let keyframe_valid = KeyframeDeclaration {
        property: PropertyId::FontSize,
        value: "24px".to_owned(),
    }
    .parse_value(context)
    .expect("valid keyframe font-size");
    assert!(matches!(keyframe_valid, PropertyValue::FontSize(size) if (size - 24.0).abs() <= 0.05));
}

#[test]
fn compile_rejects_invalid_font_sizes_with_invalid_value_fallback_and_finite_layout() {
    let html = concat!(
        r#"<div id="px">x</div>"#,
        r#"<div id="em">x</div>"#,
        r#"<div id="rem">x</div>"#,
        r#"<div id="pct">x</div>"#,
        r#"<div id="calc-huge">x</div>"#,
        r#"<div id="calc-overflow">x</div>"#,
        r#"<div id="calc-inf">x</div>"#,
        r#"<div id="calc-nan">x</div>"#,
        r#"<div id="neg">x</div>"#,
        r#"<div id="zero">x</div>"#,
        r#"<div id="short">x</div>"#,
        r#"<div id="short-calc">x</div>"#,
        r#"<div id="short-neg">x</div>"#,
        r#"<div id="inline" style="font-size: 1e38px">x</div>"#,
        r#"<div id="kw-medium">x</div>"#,
        r#"<div id="kw-large">x</div>"#,
        r#"<div id="max">x</div>"#,
        r#"<div id="valid-short">x</div>"#,
        "<pre id=\"huge-tabs\">a\tb\tc</pre>",
        "<pre id=\"huge-spacing-tabs\">a b\tc\td</pre>",
    );
    let css = r#"
        body { margin: 0; font-size: 16px; }
        #px { font-size: 12px; font-size: 1e38px; }
        #em { font-size: 1e38em; }
        #rem { font-size: 1e38rem; }
        #pct { font-size: 1e38%; }
        #calc-huge { font-size: calc(1e38px); }
        #calc-overflow { font-size: calc(1e38px * 1e38); }
        #calc-inf { font-size: calc(1px / 0); }
        #calc-nan { font-size: calc(0px / 0); }
        #neg { font-size: -1px; }
        #zero { font-size: 0px; }
        #short { font-size: 14px; font: 1e38px serif; }
        #short-calc { font-size: 14px; font: calc(1px / 0) serif; }
        #short-neg { font-size: 14px; font: -1px serif; }
        #kw-medium { font-size: medium; }
        #kw-large { font-size: large; }
        #max { font-size: 4096px; }
        #valid-short { font: 20px serif; }
        #huge-tabs { font-size: 1e38px; }
        #huge-spacing-tabs {
            font-size: 16px;
            letter-spacing: 1e38px;
            word-spacing: 1e38px;
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let expected_invalid = [
        ("#px", "font-size"),
        ("#em", "font-size"),
        ("#rem", "font-size"),
        ("#pct", "font-size"),
        ("#calc-huge", "font-size"),
        ("#calc-overflow", "font-size"),
        ("#calc-inf", "font-size"),
        ("#calc-nan", "font-size"),
        ("#neg", "font-size"),
        ("#zero", "font-size"),
        ("#short", "font"),
        ("#short-calc", "font"),
        ("#short-neg", "font"),
        ("inline style", "font-size"),
        ("#huge-tabs", "font-size"),
    ];
    for (selector, property) in expected_invalid {
        assert!(
            compilation
                .diagnostics
                .with_code(DiagnosticCode::InvalidValue)
                .any(|diagnostic| {
                    diagnostic.selector.as_deref() == Some(selector)
                        && diagnostic.message.contains(property)
                }),
            "missing html_invalid_value for {selector} ({property}): {:?}",
            compilation.diagnostics
        );
    }
    for selector in ["#kw-medium", "#kw-large", "#max", "#valid-short", "#huge-spacing-tabs"] {
        assert!(
            compilation
                .diagnostics
                .with_code(DiagnosticCode::InvalidValue)
                .all(|diagnostic| diagnostic.selector.as_deref() != Some(selector)),
            "valid declarations for {selector} must not emit html_invalid_value: {:?}",
            compilation.diagnostics
        );
    }

    assert!((font_size(&compilation, "px") - 12.0).abs() <= 0.05);
    for id in [
        "em",
        "rem",
        "pct",
        "calc-huge",
        "calc-overflow",
        "calc-inf",
        "calc-nan",
        "neg",
        "zero",
        "inline",
        "kw-medium",
        "huge-tabs",
        "huge-spacing-tabs",
    ] {
        assert!(
            (font_size(&compilation, id) - 16.0).abs() <= 0.05,
            "expected inherited 16px fallback for {id}, got {}",
            font_size(&compilation, id)
        );
    }
    for id in ["short", "short-calc", "short-neg"] {
        assert!(
            (font_size(&compilation, id) - 14.0).abs() <= 0.05,
            "expected previous 14px fallback for {id}, got {}",
            font_size(&compilation, id)
        );
    }
    assert!((font_size(&compilation, "kw-large") - 18.0).abs() <= 0.05);
    assert!((font_size(&compilation, "max") - MAX_FONT_SIZE).abs() <= 0.05);
    assert!((font_size(&compilation, "valid-short") - 20.0).abs() <= 0.05);
    let spacing = compilation
        .style(element(&compilation, "huge-spacing-tabs"))
        .expect("spacing style");
    assert!(spacing.letter_spacing.is_finite() && spacing.letter_spacing > 0.0);
    assert!(spacing.word_spacing.is_finite() && spacing.word_spacing > 0.0);

    assert_computed_font_sizes_bounded(&compilation);
    assert_layout_finite(&compilation);

    let huge_tabs = text_run(&compilation, "huge-tabs");
    assert_eq!(huge_tabs.lines.len(), 1);
    let generated = huge_tabs.lines[0].tab_generated_space_offsets.len();
    assert!((1..=16).contains(&generated), "unexpected tab spaces: {generated}");
    assert!(
        huge_tabs.lines[0].text.len() <= "a\tb\tc".len() + 16,
        "tab expansion grew without bound: {:?}",
        huge_tabs.lines[0].text
    );

    let huge_spacing = text_run(&compilation, "huge-spacing-tabs");
    assert!(!huge_spacing.lines.is_empty());
    let generated: usize = huge_spacing
        .lines
        .iter()
        .map(|line| line.tab_generated_space_offsets.len())
        .sum();
    assert!((1..=16).contains(&generated), "unexpected spacing tab spaces: {generated}");
}

#[test]
fn root_font_size_and_user_agent_scaling_stay_within_maximum() {
    let base = options();
    for size in [
        0.0,
        -1.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        MAX_FONT_SIZE + 1.0,
    ] {
        let mut options = base.clone();
        options.root_font_size = size;
        let error = compile("<div>x</div>", &[], &options)
            .expect_err("invalid root font size must fail compilation");
        assert!(
            matches!(&error, CompileError::InvalidRootFontSize { .. }),
            "unexpected error for root_font_size={size}: {error:?}"
        );
        if size == MAX_FONT_SIZE + 1.0 {
            assert!(error.to_string().contains(&MAX_FONT_SIZE.to_string()), "{error}");
        }
    }

    let mut options = base;
    options.root_font_size = MAX_FONT_SIZE;
    let html = r#"
        <h1 id="h1">x</h1>
        <big id="big">x</big>
        <small id="small">x</small>
    "#;
    let compilation = compile(html, &["html, body { margin: 0; }"], &options).expect("compile");
    assert_computed_font_sizes_bounded(&compilation);
    assert!(compilation
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .next()
        .is_none());
    assert_eq!(font_size(&compilation, "h1"), MAX_FONT_SIZE);
    assert_eq!(font_size(&compilation, "big"), MAX_FONT_SIZE);
    let small = font_size(&compilation, "small");
    assert!(small.is_finite() && small > 0.0 && small < MAX_FONT_SIZE);
    assert_layout_finite(&compilation);
}

struct SpaceWidthMeasurer(f32);

impl TextMeasurer for SpaceWidthMeasurer {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        let characters = text.chars().count() as f32;
        let width = if text == " " {
            self.0
        } else {
            style.font_size * 0.5 * characters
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
fn extreme_measurer_space_width_keeps_tab_expansion_bounded_and_finite() {
    let html = "<pre id=\"p\">a b\tc\td</pre>";
    let css = r#"
        body { margin: 0; }
        #p { font-size: 16px; word-spacing: 1e38px; }
    "#;
    for width in [3.0e38, f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.0, -8.0] {
        let compilation = compile_with_measurer(
            html,
            &[css],
            &options(),
            &SpaceWidthMeasurer(width),
        )
        .unwrap_or_else(|error| panic!("compile with space width {width}: {error:?}"));
        assert_layout_finite(&compilation);
        let run = text_run(&compilation, "p");
        let generated: usize = run
            .lines
            .iter()
            .map(|line| line.tab_generated_space_offsets.len())
            .sum();
        assert!(
            (1..=16).contains(&generated),
            "space width {width} produced {generated} generated tab spaces"
        );
        for line in &run.lines {
            assert!(
                line.text.len() <= "a b\tc\td".len() + 16,
                "space width {width} expanded text too far: {:?}",
                line.text
            );
        }
    }
}
