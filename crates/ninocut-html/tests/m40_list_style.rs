//! M40 CSS `list-style` v1: inherited `list-style-type`/`list-style-position`
//! parsing, shorthand expansion, typed diagnostics and fallback,
//! cascade/specificity/!important/var()/forced states, computed serde
//! defaults, UA list defaults, deterministic outside/inside marker layout,
//! bullet/decimal/alpha/roman numbering, nesting, skipped contexts, limits,
//! and unchanged non-list layout.

use ninocut_html::layout::{
    DeterministicTextMeasurer, ListMarker, TextMeasurer, TextRun,
};
use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, LayoutBox, ListStylePosition, ListStyleType, NodeId, PropertyId,
    PropertyValue, Size, ValueContext, ValueErrorKind,
};

const BULLET: &str = "\u{2022}";
const CIRCLE: &str = "\u{25E6}";
const SQUARE: &str = "\u{25AA}";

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
    compile_with_states(html, &[css], &options(), states).expect("compile with states")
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

fn marker<'a>(compilation: &'a Compilation, id: &str) -> Option<&'a ListMarker> {
    layout_box(compilation, id).marker.as_ref()
}

fn diagnostic_for<'a>(compilation: &'a Compilation, selector: &str) -> &'a Diagnostic {
    let matching: Vec<&Diagnostic> = compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.selector.as_deref() == Some(selector))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "expected one diagnostic for {selector}, got {:?}",
        compilation.diagnostics.as_slice()
    );
    matching[0]
}

fn diagnostics_for_element<'a>(compilation: &'a Compilation, id: &str) -> Vec<&'a Diagnostic> {
    let path = compilation
        .dom
        .path(element(compilation, id))
        .expect("element path")
        .as_str()
        .to_owned();
    compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.element.as_deref() == Some(path.as_str()))
        .collect()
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

fn parse_type(input: &str, context: ValueContext) -> ListStyleType {
    match parse_declared_value(PropertyId::ListStyleType, input, context) {
        Ok(PropertyValue::ListStyleType(value)) => value,
        Ok(other) => panic!("expected list-style-type for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid list-style-type {input:?}, got {error}"),
    }
}

fn parse_position(input: &str, context: ValueContext) -> ListStylePosition {
    match parse_declared_value(PropertyId::ListStylePosition, input, context) {
        Ok(PropertyValue::ListStylePosition(value)) => value,
        Ok(other) => panic!("expected list-style-position for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid list-style-position {input:?}, got {error}"),
    }
}

fn assert_marker(compilation: &Compilation, id: &str, text: &str, position: ListStylePosition) {
    let marker = marker(compilation, id).unwrap_or_else(|| panic!("missing marker html:{id}"));
    assert_eq!(marker.text, text, "html:{id}");
    assert_eq!(marker.position, position, "html:{id}");
}

fn layout_signature(compilation: &Compilation) -> Vec<String> {
    compilation
        .layout
        .iter()
        .map(|(box_id, layout_box)| {
            let label = layout_box.scene_id.as_ref().map_or_else(
                || format!("box:{}", box_id.index()),
                |scene_id| scene_id.as_str().to_string(),
            );
            let kind = match layout_box.kind {
                BoxKind::Element => "element",
                BoxKind::Text => "text",
            };
            let lines = layout_box
                .text
                .as_ref()
                .map(|run| {
                    run.lines
                        .iter()
                        .map(|line| format!("{}@{:?}", line.text, line.rect))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            format!(
                "{label}|{kind}|content={:?}|padding={:?}|border={:?}|margin={:?}|fragments={:?}|text={:?}|lines={lines:?}",
                layout_box.content,
                layout_box.padding,
                layout_box.border,
                layout_box.margin,
                layout_box.fragments,
                layout_box.text.as_ref().map(|run| run.text.as_str()),
            )
        })
        .collect()
}

fn text_run(compilation: &Compilation, text: &str) -> TextRun {
    compilation
        .layout
        .iter()
        .find_map(|(_, layout_box)| {
            layout_box
                .text
                .as_ref()
                .filter(|run| run.text == text)
                .cloned()
        })
        .unwrap_or_else(|| panic!("missing text run {text:?}"))
}

#[test]
fn list_style_type_and_position_parse_keywords_aliases_and_diagnostics() {
    assert!(is_supported_property("list-style-type"));
    assert!(is_supported_property("list-style-position"));
    assert!(is_supported_property("list-style"));
    assert_eq!(
        PropertyId::from_name("list-style-type"),
        Some(PropertyId::ListStyleType)
    );
    assert_eq!(
        PropertyId::from_name("list-style-position"),
        Some(PropertyId::ListStylePosition)
    );
    assert_eq!(PropertyId::ListStyleType.as_str(), "list-style-type");
    assert_eq!(PropertyId::ListStylePosition.as_str(), "list-style-position");

    let default = ValueContext::default();
    for (input, expected) in [
        ("none", ListStyleType::None),
        ("NONE", ListStyleType::None),
        ("disc", ListStyleType::Disc),
        ("Disc", ListStyleType::Disc),
        ("circle", ListStyleType::Circle),
        ("square", ListStyleType::Square),
        ("decimal", ListStyleType::Decimal),
        ("decimal-leading-zero", ListStyleType::DecimalLeadingZero),
        ("lower-alpha", ListStyleType::LowerAlpha),
        ("lower-latin", ListStyleType::LowerAlpha),
        ("LOWER-LATIN", ListStyleType::LowerAlpha),
        ("upper-alpha", ListStyleType::UpperAlpha),
        ("upper-latin", ListStyleType::UpperAlpha),
        ("lower-roman", ListStyleType::LowerRoman),
        ("upper-roman", ListStyleType::UpperRoman),
    ] {
        assert_eq!(parse_type(input, default), expected, "list-style-type: {input}");
    }
    for (input, expected) in [
        ("outside", ListStylePosition::Outside),
        ("OUTSIDE", ListStylePosition::Outside),
        ("inside", ListStylePosition::Inside),
        ("Inside", ListStylePosition::Inside),
    ] {
        assert_eq!(
            parse_position(input, default),
            expected,
            "list-style-position: {input}"
        );
    }

    for input in ["", "disc square", "disc none", "12", "1px"] {
        let error = parse_declared_value(PropertyId::ListStyleType, input, default)
            .expect_err(&format!("expected invalid list-style-type {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Invalid,
            "list-style-type {input:?}: {error}"
        );
        assert_eq!(error.property, "list-style-type");
    }
    for input in ["", "inside outside", "inside disc", "1px"] {
        let error = parse_declared_value(PropertyId::ListStylePosition, input, default)
            .expect_err(&format!("expected invalid list-style-position {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Invalid,
            "list-style-position {input:?}: {error}"
        );
        assert_eq!(error.property, "list-style-position");
    }
    for input in [
        "inherit",
        "initial",
        "unset",
        "revert",
        "upper-greek",
        "url(marker.png)",
        "symbols(cyclic \"*\")",
        "var(--type)",
        "disc url(marker.png)",
    ] {
        let error = parse_declared_value(PropertyId::ListStyleType, input, default)
            .expect_err(&format!("expected unsupported list-style-type {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "list-style-type {input:?}: {error}"
        );
        assert_eq!(error.property, "list-style-type");
    }
    for input in [
        "inherit",
        "initial",
        "unset",
        "revert",
        "middle",
        "outside inside",
        "var(--pos)",
        "url(marker.png)",
    ] {
        let error = parse_declared_value(PropertyId::ListStylePosition, input, default)
            .expect_err(&format!("expected unsupported list-style-position {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "list-style-position {input:?}: {error}"
        );
        assert_eq!(error.property, "list-style-position");
    }
}

#[test]
fn list_style_shorthand_expands_type_position_and_reports_diagnostics() {
    let html = r#"
        <ul><li id="square"></li></ul>
        <ul><li id="inside"></li></ul>
        <ul><li id="roman-inside"></li></ul>
        <ul><li id="inside-roman"></li></ul>
        <ul><li id="leading-zero"></li></ul>
        <ul><li id="none"></li></ul>
        <ul><li id="none-inside"></li></ul>
        <ul><li id="none-none"></li></ul>
        <ul><li id="none-disc"></li></ul>
        <ul><li id="disc-none"></li></ul>
        <ul><li id="latin-inside"></li></ul>
        <ul><li id="reset"></li></ul>
        <ul><li id="fallback"></li></ul>
        <ul><li id="inline-case" style="LIST-STYLE: upper-alpha inside"></li></ul>
        <ul>
            <li id="inline-bad" style="list-style: circle inside; list-style: url(x)"></li>
        </ul>
        <ul><li id="dup-pos"></li></ul>
        <ul><li id="dup-type"></li></ul>
        <ul><li id="too-many"></li></ul>
        <ul><li id="bad-none"></li></ul>
        <ul><li id="bad-number"></li></ul>
        <ul><li id="bad-ident"></li></ul>
        <ul><li id="bad-inherit"></li></ul>
        <ul><li id="bad-fallback"></li></ul>
        <ul><li id="bad-inherit-fallback"></li></ul>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #square { list-style: square; }
        #inside { list-style: inside; }
        #roman-inside { list-style: upper-roman inside; }
        #inside-roman { list-style: inside upper-roman; }
        #leading-zero { list-style: decimal-leading-zero outside; }
        #none { list-style: none; }
        #none-inside { list-style: none inside; }
        #none-none { list-style: none none; }
        #none-disc { list-style: none disc; }
        #disc-none { list-style: disc none; }
        #latin-inside { list-style: lower-latin inside; }
        #reset { list-style: square inside; list-style: upper-alpha; }
        #fallback { list-style: circle inside; list-style: bogus; }
        #dup-pos { list-style: circle inside; list-style: outside inside; }
        #dup-type { list-style: circle inside; list-style: disc square; }
        #too-many { list-style: circle inside; list-style: disc square inside circle; }
        #bad-none { list-style: circle inside; list-style: none none disc; }
        #bad-number { list-style: circle inside; list-style: 1px; }
        #bad-ident { list-style: circle inside; list-style: upper-greek; }
        #bad-inherit { list-style: circle inside; list-style: inherit; }
        #bad-fallback { list-style: square inside; list-style: url(marker.png); }
        #bad-inherit-fallback { list-style: square inside; list-style: initial; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "list-style properties are supported: {:?}",
        compilation.diagnostics.as_slice()
    );

    let check = |id: &str, kind: ListStyleType, position: ListStylePosition| {
        assert_eq!(style(&compilation, id).list_style_type, kind, "html:{id}");
        assert_eq!(
            style(&compilation, id).list_style_position,
            position,
            "html:{id}"
        );
    };
    check("square", ListStyleType::Square, ListStylePosition::Outside);
    check("inside", ListStyleType::Disc, ListStylePosition::Inside);
    check("roman-inside", ListStyleType::UpperRoman, ListStylePosition::Inside);
    check("inside-roman", ListStyleType::UpperRoman, ListStylePosition::Inside);
    check(
        "leading-zero",
        ListStyleType::DecimalLeadingZero,
        ListStylePosition::Outside,
    );
    check("none", ListStyleType::None, ListStylePosition::Outside);
    check("none-inside", ListStyleType::None, ListStylePosition::Inside);
    check("none-none", ListStyleType::None, ListStylePosition::Outside);
    check("none-disc", ListStyleType::Disc, ListStylePosition::Outside);
    check("disc-none", ListStyleType::Disc, ListStylePosition::Outside);
    check("latin-inside", ListStyleType::LowerAlpha, ListStylePosition::Inside);
    check("reset", ListStyleType::UpperAlpha, ListStylePosition::Outside);
    check("inline-case", ListStyleType::UpperAlpha, ListStylePosition::Inside);
    check("fallback", ListStyleType::Circle, ListStylePosition::Inside);
    check("inline-bad", ListStyleType::Circle, ListStylePosition::Inside);

    for (selector, id) in [
        ("#dup-pos", "dup-pos"),
        ("#dup-type", "dup-type"),
        ("#too-many", "too-many"),
        ("#bad-none", "bad-none"),
        ("#bad-number", "bad-number"),
    ] {
        let diagnostic = diagnostic_for(&compilation, selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::InvalidValue,
            "{selector}: {diagnostic:?}"
        );
        assert!(diagnostic.location.is_some(), "{selector}: {diagnostic:?}");
        assert_eq!(
            diagnostic.element.as_deref(),
            Some(
                compilation
                    .dom
                    .path(element(&compilation, id))
                    .expect("element path")
                    .as_str()
            ),
            "{selector}"
        );
        check(id, ListStyleType::Circle, ListStylePosition::Inside);
    }
    for (selector, id, message_part) in [
        ("#bad-ident", "bad-ident", "upper-greek"),
        ("#bad-inherit", "bad-inherit", "CSS-wide keyword"),
        ("#bad-fallback", "bad-fallback", "url()"),
        ("#bad-inherit-fallback", "bad-inherit-fallback", "CSS-wide keyword"),
    ] {
        let diagnostic = diagnostic_for(&compilation, selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::UnsupportedValue,
            "{selector}: {diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert_eq!(
            diagnostic.element.as_deref(),
            Some(
                compilation
                    .dom
                    .path(element(&compilation, id))
                    .expect("element path")
                    .as_str()
            ),
            "{selector}"
        );
        let expected = if id.starts_with("bad-inherit") {
            (ListStyleType::Square, ListStylePosition::Inside)
        } else {
            (ListStyleType::Circle, ListStylePosition::Inside)
        };
        check(id, expected.0, expected.1);
    }
    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::UnsupportedValue, "{inline:?}");
    assert!(inline.message.contains("url()"), "{inline:?}");
    assert!(inline.location.is_some(), "{inline:?}");
    assert_eq!(
        inline.element.as_deref(),
        Some(
            compilation
                .dom
                .path(element(&compilation, "inline-bad"))
                .expect("inline-bad path")
                .as_str()
        )
    );
}

#[test]
fn list_style_longhand_diagnostics_are_typed_and_preserve_prior_values() {
    let html = r#"
        <div id="bad-type-unknown"></div>
        <div id="bad-type-wide"></div>
        <div id="bad-type-multi"></div>
        <div id="bad-type-empty"></div>
        <div id="bad-pos-unknown"></div>
        <div id="bad-pos-wide"></div>
        <div id="bad-pos-multi"></div>
        <div id="bad-pos-empty"></div>
        <div id="inline-bad" style="list-style-type: lower-alpha; list-style-type: initial"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #bad-type-unknown { list-style-type: upper-roman; list-style-type: upper-greek; }
        #bad-type-wide { list-style-type: upper-roman; list-style-type: unset; }
        #bad-type-multi { list-style-type: square; list-style-type: disc circle; }
        #bad-type-empty { list-style-type: square; list-style-type: ; }
        #bad-pos-unknown { list-style-position: inside; list-style-position: middle; }
        #bad-pos-wide { list-style-position: inside; list-style-position: revert; }
        #bad-pos-multi { list-style-position: into; list-style-position: outside inside; }
        #bad-pos-empty { list-style-position: inside; list-style-position: ; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "list-style properties are supported: {:?}",
        compilation.diagnostics.as_slice()
    );
    for (id, code, message_part) in [
        ("bad-type-unknown", DiagnosticCode::UnsupportedValue, "upper-greek"),
        ("bad-type-wide", DiagnosticCode::UnsupportedValue, "CSS-wide keyword"),
        ("bad-type-multi", DiagnosticCode::InvalidValue, "single list-style-type keyword"),
        ("bad-type-empty", DiagnosticCode::InvalidValue, "expected a list-style-type keyword"),
        ("bad-pos-unknown", DiagnosticCode::UnsupportedValue, "middle"),
        ("bad-pos-wide", DiagnosticCode::UnsupportedValue, "CSS-wide keyword"),
        ("bad-pos-multi", DiagnosticCode::InvalidValue, "single list-style-position keyword"),
        ("bad-pos-empty", DiagnosticCode::InvalidValue, "expected a list-style-position keyword"),
    ] {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, code, "{selector}: {diagnostic:?}");
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{selector}: {diagnostic:?}");
        assert_eq!(
            diagnostic.element.as_deref(),
            Some(
                compilation
                    .dom
                    .path(element(&compilation, id))
                    .expect("element path")
                    .as_str()
            ),
            "{selector}"
        );
    }

    assert_eq!(style(&compilation, "bad-type-unknown").list_style_type, ListStyleType::UpperRoman);
    assert_eq!(style(&compilation, "bad-type-wide").list_style_type, ListStyleType::UpperRoman);
    assert_eq!(style(&compilation, "bad-type-multi").list_style_type, ListStyleType::Square);
    assert_eq!(style(&compilation, "bad-type-empty").list_style_type, ListStyleType::Square);
    assert_eq!(style(&compilation, "bad-pos-unknown").list_style_position, ListStylePosition::Inside);
    assert_eq!(style(&compilation, "bad-pos-wide").list_style_position, ListStylePosition::Inside);
    assert_eq!(style(&compilation, "bad-pos-multi").list_style_position, ListStylePosition::Outside);
    assert_eq!(style(&compilation, "bad-pos-empty").list_style_position, ListStylePosition::Inside);

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::UnsupportedValue, "{inline:?}");
    assert!(inline.message.contains("CSS-wide keyword"), "{inline:?}");
    assert_eq!(style(&compilation, "inline-bad").list_style_type, ListStyleType::LowerAlpha);
}

#[test]
fn list_style_inherits_uses_ua_defaults_and_cascades_with_states() {
    let html = r#"
        <div id="parent"><div id="child"></div></div>
        <ul id="ul1"><li id="li1"><ul id="ul2"><li id="li2"><ul id="ul3"><li id="li3"></li></ul></li></ul></li></ul>
        <ol id="ol1"><li id="ol-li"></li></ol>
        <ol><li><ul id="ul-in-ol"><li id="ul-in-ol-li"></li></ul></li></ol>
        <div id="override-list" style="list-style-type: square"><div id="override-child"></div></div>
        <ul id="ul-parent"><li id="li-child"><span id="span-child"></span></li></ul>
        <div id="dup"></div>
        <div id="important"></div>
        <div id="specificity"></div>
        <div id="var"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="list-style: circle inside"></div>
        <div id="inline-important" style="list-style-type: upper-alpha !important"></div>
        <div id="state"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { list-style: upper-roman inside; }
        #override-list { list-style-type: square !important; }
        #ul-parent { list-style-position: inside; }
        #li-child { list-style-type: lower-alpha; }
        #dup { list-style-type: lower-roman; list-style-type: circle; list-style-position: inside; list-style-position: outside; }
        #important { list-style-type: lower-roman !important; }
        #important { list-style-type: upper-roman; }
        #specificity { list-style-type: lower-alpha; }
        div#specificity { list-style-type: upper-alpha; list-style-position: inside; }
        #var { --t: lower-roman; --p: inside; list-style: var(--t) var(--p); }
        #var-fallback { list-style-type: var(--missing, square); list-style-position: var(--missing, inside); }
        #inline { list-style: upper-alpha outside; }
        #inline-important { list-style-type: lower-alpha !important; }
        #state { list-style: lower-alpha outside; }
        #state:hover { list-style: upper-roman inside; }
        #state:focus { list-style-type: decimal-leading-zero; }
        #state:active { list-style-type: none; list-style-position: outside; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let initial = ComputedStyle::initial();
    assert_eq!(initial.list_style_type, ListStyleType::Disc);
    assert_eq!(initial.list_style_position, ListStylePosition::Outside);
    assert_eq!(ComputedStyle::default().list_style_type, ListStyleType::Disc);
    assert_eq!(ComputedStyle::default().list_style_position, ListStylePosition::Outside);

    let check = |id: &str, kind: ListStyleType, position: ListStylePosition| {
        assert_eq!(style(&compilation, id).list_style_type, kind, "html:{id}");
        assert_eq!(
            style(&compilation, id).list_style_position,
            position,
            "html:{id}"
        );
    };
    check("parent", ListStyleType::UpperRoman, ListStylePosition::Inside);
    check("child", ListStyleType::UpperRoman, ListStylePosition::Inside);
    check("ul1", ListStyleType::Disc, ListStylePosition::Outside);
    check("li1", ListStyleType::Disc, ListStylePosition::Outside);
    check("ul2", ListStyleType::Circle, ListStylePosition::Outside);
    check("li2", ListStyleType::Circle, ListStylePosition::Outside);
    check("ul3", ListStyleType::Square, ListStylePosition::Outside);
    check("li3", ListStyleType::Square, ListStylePosition::Outside);
    check("ol1", ListStyleType::Decimal, ListStylePosition::Outside);
    check("ol-li", ListStyleType::Decimal, ListStylePosition::Outside);
    check("ul-in-ol", ListStyleType::Disc, ListStylePosition::Outside);
    check("ul-in-ol-li", ListStyleType::Disc, ListStylePosition::Outside);
    check("override-list", ListStyleType::Square, ListStylePosition::Outside);
    check("override-child", ListStyleType::Square, ListStylePosition::Outside);
    check("ul-parent", ListStyleType::Disc, ListStylePosition::Inside);
    check("li-child", ListStyleType::LowerAlpha, ListStylePosition::Inside);
    check("span-child", ListStyleType::LowerAlpha, ListStylePosition::Inside);
    check("dup", ListStyleType::Circle, ListStylePosition::Outside);
    check("important", ListStyleType::LowerRoman, ListStylePosition::Outside);
    check("specificity", ListStyleType::UpperAlpha, ListStylePosition::Inside);
    check("var", ListStyleType::LowerRoman, ListStylePosition::Inside);
    check("var-fallback", ListStyleType::Square, ListStylePosition::Inside);
    check("inline", ListStyleType::Circle, ListStylePosition::Inside);
    check("inline-important", ListStyleType::UpperAlpha, ListStylePosition::Outside);
    check("state", ListStyleType::LowerAlpha, ListStylePosition::Outside);
    assert_eq!(style(&compilation, "li-child").display, ninocut_html::Display::Block);

    let inherited = ComputedStyle::inherited_from(style(&compilation, "parent"));
    assert_eq!(inherited.list_style_type, ListStyleType::UpperRoman);
    assert_eq!(inherited.list_style_position, ListStylePosition::Inside);
    let inherited_child = ComputedStyle::inherited_from(style(&compilation, "span-child"));
    assert_eq!(inherited_child.list_style_type, ListStyleType::LowerAlpha);
    assert_eq!(inherited_child.list_style_position, ListStylePosition::Inside);

    for (state, kind, position) in [
        (InteractionState::Hover, ListStyleType::UpperRoman, ListStylePosition::Inside),
        (InteractionState::Focus, ListStyleType::DecimalLeadingZero, ListStylePosition::Outside),
        (InteractionState::Active, ListStyleType::None, ListStylePosition::Outside),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_eq!(style(&forced_compilation, "state").list_style_type, kind, "{state:?}");
        assert_eq!(
            style(&forced_compilation, "state").list_style_position,
            position,
            "{state:?}"
        );
        assert_eq!(style(&forced_compilation, "parent").list_style_type, ListStyleType::UpperRoman);
    }
}

#[test]
fn list_style_computed_style_serde_defaults_and_enum_roundtrip() {
    let initial = ComputedStyle::initial();
    for (value, expected) in [
        (ListStyleType::None, "\"none\""),
        (ListStyleType::Disc, "\"disc\""),
        (ListStyleType::Circle, "\"circle\""),
        (ListStyleType::Square, "\"square\""),
        (ListStyleType::Decimal, "\"decimal\""),
        (ListStyleType::DecimalLeadingZero, "\"decimal-leading-zero\""),
        (ListStyleType::LowerAlpha, "\"lower-alpha\""),
        (ListStyleType::UpperAlpha, "\"upper-alpha\""),
        (ListStyleType::LowerRoman, "\"lower-roman\""),
        (ListStyleType::UpperRoman, "\"upper-roman\""),
    ] {
        let json = serde_json::to_string(&value).expect("serialize list-style-type");
        assert_eq!(json, expected);
        let roundtrip: ListStyleType =
            serde_json::from_str(&json).expect("deserialize list-style-type");
        assert_eq!(roundtrip, value);
    }
    for (value, expected) in [
        (ListStylePosition::Inside, "\"inside\""),
        (ListStylePosition::Outside, "\"outside\""),
    ] {
        let json = serde_json::to_string(&value).expect("serialize list-style-position");
        assert_eq!(json, expected);
        let roundtrip: ListStylePosition =
            serde_json::from_str(&json).expect("deserialize list-style-position");
        assert_eq!(roundtrip, value);
    }

    let mut custom = initial.clone();
    custom.list_style_type = ListStyleType::UpperRoman;
    custom.list_style_position = ListStylePosition::Inside;
    custom.background_position = ninocut_html::style::BackgroundPosition {
        x: ninocut_html::style::BackgroundPositionComponent::Edge {
            edge: ninocut_html::style::BackgroundEdge::Left,
            offset: ninocut_html::style::Dimension::Px(0.0),
        },
        y: ninocut_html::style::BackgroundPositionComponent::Edge {
            edge: ninocut_html::style::BackgroundEdge::Top,
            offset: ninocut_html::style::Dimension::Px(0.0),
        },
    };
    let value = serde_json::to_value(&custom).expect("serialize style");
    assert_eq!(
        value.get("list_style_type").and_then(serde_json::Value::as_str),
        Some("upper-roman")
    );
    assert_eq!(
        value.get("list_style_position").and_then(serde_json::Value::as_str),
        Some("inside")
    );
    let mut object = value
        .as_object()
        .expect("computed style serializes as an object")
        .clone();
    object.remove("list_style_type");
    object.remove("list_style_position");
    let restored: ComputedStyle = serde_json::from_value(serde_json::Value::Object(object))
        .expect("deserialize style without list-style fields");
    assert_eq!(restored.list_style_type, ListStyleType::Disc);
    assert_eq!(restored.list_style_position, ListStylePosition::Outside);
    let mut expected = custom.clone();
    expected.list_style_type = ListStyleType::Disc;
    expected.list_style_position = ListStylePosition::Outside;
    assert_eq!(restored, expected);

    let html = r#"<ul><li id="item" class="box">a</li></ul>"#;
    let compilation = compile_html(
        html,
        r#"html, body { margin: 0; } .box { list-style: square inside; font-size: 20px; }"#,
    );
    let item_box = layout_box(&compilation, "item");
    assert!(item_box.marker.is_some());
    let box_value = serde_json::to_value(item_box).expect("serialize layout box");
    let marker_value = box_value
        .get("marker")
        .and_then(serde_json::Value::as_object)
        .expect("marker field");
    assert_eq!(
        marker_value.get("text").and_then(serde_json::Value::as_str),
        Some(SQUARE)
    );
    assert_eq!(
        marker_value.get("position").and_then(serde_json::Value::as_str),
        Some("inside")
    );
    assert!(marker_value.get("rect").is_some());
    let roundtrip: LayoutBox =
        serde_json::from_value(box_value.clone()).expect("deserialize layout box");
    assert_eq!(&roundtrip, item_box);
    let mut without_marker = box_value
        .as_object()
        .expect("layout box object")
        .clone();
    without_marker.remove("marker");
    let restored_box: LayoutBox =
        serde_json::from_value(serde_json::Value::Object(without_marker))
            .expect("deserialize layout box without marker");
    let mut expected_box = item_box.clone();
    expected_box.marker = None;
    assert_eq!(restored_box, expected_box);
}

#[test]
fn outside_markers_place_in_left_gutter_without_changing_layout_geometry() {
    let html = r#"
        <ul id="list"><li id="item">abc</li><li id="padded" class="pad">abc</li><li id="empty"></li></ul>
        <ul id="zero" class="zero"><li id="zero-item">abc</li></ul>
        <ul id="no-marker" class="zero"><li id="none-item" style="list-style-type: none">abc</li></ul>
        <ul id="baseline"><li id="base-item"><span id="big">Big</span></li><li id="base-empty"></li></ul>
    "#;
    let css = r#"
        html, body { margin: 0; }
        ul { margin: 0; padding: 0 0 0 40px; font-size: 20px; line-height: 24px; list-style-type: disc; list-style-position: outside; }
        li { margin: 0; padding: 0; border: 0; }
        .pad { margin-left: 7px; border-left: 2px solid #000000; padding-left: 5px; }
        .zero { padding-left: 0; }
        #big { font-size: 40px; line-height: 48px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let item_box = layout_box(&compilation, "item");
    assert_eq!(item_box.content.x, 40.0);
    assert_eq!(item_box.content.y, 0.0);
    assert_eq!(item_box.content.height, 24.0);
    let item_marker = item_box.marker.as_ref().expect("outside marker");
    assert_eq!(item_marker.text, BULLET);
    assert_eq!(item_marker.position, ListStylePosition::Outside);
    approx(item_marker.rect.x, 20.0);
    approx(item_marker.rect.y, 0.0);
    approx(item_marker.rect.width, 10.0);
    approx(item_marker.rect.height, 24.0);
    approx(item_marker.rect.x + item_marker.rect.width, 30.0);
    assert!(
        item_marker.rect.x + item_marker.rect.width <= item_box.content.x,
        "outside marker must stay outside the content box: {:?} vs {:?}",
        item_marker.rect,
        item_box.content
    );
    let item_run = text_run(&compilation, "abc");
    assert_eq!(item_run.lines[0].text, "abc");
    approx(item_run.lines[0].rect.x, 40.0);

    let padded_box = layout_box(&compilation, "padded");
    let padded_border = padded_box.border_box();
    let padded_marker = padded_box.marker.as_ref().expect("padded marker");
    approx(
        padded_marker.rect.x + padded_marker.rect.width,
        padded_border.x - 10.0,
    );
    assert!(padded_marker.rect.x + padded_marker.rect.width < padded_box.content.x);
    assert_eq!(padded_box.content.x, padded_border.x + 2.0 + 5.0);

    let zero_box = layout_box(&compilation, "zero-item");
    let zero_marker = zero_box.marker.as_ref().expect("zero marker");
    approx(zero_box.content.x, 0.0);
    approx(zero_marker.rect.x, -20.0);
    approx(zero_marker.rect.x + zero_marker.rect.width, -10.0);
    assert!(zero_marker.rect.x < zero_box.content.x);

    assert!(marker(&compilation, "none-item").is_none());

    let base_item = layout_box(&compilation, "base-item");
    let base_marker = base_item.marker.as_ref().expect("baseline marker");
    let big_run = text_run(&compilation, "Big");
    let big_line = &big_run.lines[0];
    let big_ascent = DeterministicTextMeasurer::default()
        .measure("Big", &big_run.style)
        .ascent;
    let marker_style = style(&compilation, "base-item").text_style();
    let marker_ascent = DeterministicTextMeasurer::default()
        .measure(BULLET, &marker_style)
        .ascent;
    approx(
        base_marker.rect.y + marker_ascent,
        big_line.rect.y + big_ascent,
    );
    approx(base_marker.rect.width, 10.0);
    approx(base_marker.rect.height, 24.0);

    let base_empty = layout_box(&compilation, "base-empty");
    let empty_marker = base_empty.marker.as_ref().expect("empty marker");
    approx(empty_marker.rect.y, base_empty.content.y);
    approx(empty_marker.rect.x + empty_marker.rect.width, 30.0);

    // Outside markers must not change any box or line geometry compared to
    // list-style-type: none.
    let none_html = html.replace(
        "list-style-type: disc; list-style-position: outside;",
        "list-style-type: none;",
    );
    let base_css = r#"
        html, body { margin: 0; }
        ul { margin: 0; padding: 0 0 0 40px; font-size: 20px; line-height: 24px; list-style-type: none; }
        li { margin: 0; padding: 0; border: 0; }
        .pad { margin-left: 7px; border-left: 2px solid #000000; padding-left: 5px; }
        .zero { padding-left: 0; }
        #big { font-size: 40px; line-height: 48px; }
    "#;
    let none_compilation = compile_html(html, &base_css.replace("list-style-type: none;", "list-style-type: none; list-style-position: outside;"));
    assert!(
        none_compilation
            .layout
            .iter()
            .all(|(_, layout_box)| layout_box.marker.is_none()),
        "list-style-type: none must not create markers"
    );
    // Compare against the same document with markers: geometry fields only.
    let marker_geometry = layout_signature(&compilation);
    let none_geometry = layout_signature(&none_compilation);
    assert_eq!(
        marker_geometry, none_geometry,
        "outside markers must not change layout geometry"
    );
    let _ = none_html;
}

#[test]
fn inside_markers_join_first_line_wrap_and_propagate_to_first_block() {
    let html = r#"
        <ol id="list" class="inside"><li id="item">aaa bbb ccc</li></ol>
        <ol id="control" class="inside"><li id="control-item" style="list-style-type: none">aaa bbb ccc</li></ol>
        <ol id="nested-list" class="inside"><li id="nested"><p id="para">abc</p></li></ol>
        <ol id="standalone-list" class="inside"><li id="standalone"><div id="block">x</div></li></ol>
        <ol id="empty-list" class="inside"><li id="empty"></li></ol>
    "#;
    let css = r#"
        html, body { margin: 0; }
        ol.inside { margin: 0; padding: 0; width: 120px; font-size: 20px; line-height: 24px; list-style-type: decimal; list-style-position: inside; }
        li { margin: 0; padding: 0; }
        p { margin: 0; }
        #block { height: 20px; width: 10px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let item_box = layout_box(&compilation, "item");
    let item_marker = item_box.marker.as_ref().expect("inside marker");
    assert_eq!(item_marker.text, "1.");
    assert_eq!(item_marker.position, ListStylePosition::Inside);
    approx(item_marker.rect.x, 0.0);
    approx(item_marker.rect.y, 0.0);
    approx(item_marker.rect.width, 20.0);
    approx(item_marker.rect.height, 24.0);
    let run = text_run(&compilation, "aaa bbb ccc");
    assert_eq!(run.lines.len(), 2, "inside marker shifts first-line wrapping: {:?}", run.lines);
    assert_eq!(run.lines[0].text, "aaa bbb");
    approx(run.lines[0].rect.x, 30.0);
    approx(run.lines[0].rect.y, 0.0);
    approx(run.lines[0].rect.width, 70.0);
    assert_eq!(run.lines[1].text, "ccc");
    approx(run.lines[1].rect.x, 0.0);
    approx(run.lines[1].rect.y, 24.0);
    assert!(item_box.marker.is_some());
    approx(item_box.content.height, 48.0);

    let control_box = layout_box(&compilation, "control-item");
    assert!(control_box.marker.is_none());
    let control_run = control_box
        .children
        .iter()
        .find_map(|child| compilation.layout.get(*child).and_then(|b| b.text.clone()))
        .expect("control text");
    assert_eq!(control_run.lines.len(), 1);
    assert_eq!(control_run.lines[0].text, "aaa bbb ccc");
    approx(control_run.lines[0].rect.x, 0.0);
    approx(control_run.lines[0].rect.width, 110.0);

    let nested_box = layout_box(&compilation, "nested");
    let nested_marker = nested_box.marker.as_ref().expect("nested marker");
    approx(nested_marker.rect.x, 0.0);
    approx(nested_marker.rect.y, 0.0);
    approx(nested_marker.rect.width, 20.0);
    let para_run = text_run(&compilation, "abc");
    assert_eq!(para_run.lines[0].text, "abc");
    approx(para_run.lines[0].rect.x, 30.0);
    approx(layout_box(&compilation, "para").content.y, 0.0);

    let standalone_box = layout_box(&compilation, "standalone");
    let standalone_marker = standalone_box.marker.as_ref().expect("standalone marker");
    approx(standalone_marker.rect.x, 0.0);
    approx(standalone_marker.rect.y, 0.0);
    approx(standalone_marker.rect.width, 20.0);
    approx(standalone_marker.rect.height, 24.0);
    approx(layout_box(&compilation, "block").content.y, 24.0);
    assert!(standalone_box.content.height >= 44.0);

    let empty_box = layout_box(&compilation, "empty");
    let empty_marker = empty_box.marker.as_ref().expect("empty inside marker");
    assert_eq!(empty_marker.text, "1.");
    approx(empty_marker.rect.x, 0.0);
    approx(empty_marker.rect.y, empty_box.content.y);
    approx(empty_marker.rect.width, 20.0);
    approx(empty_marker.rect.height, 24.0);
    approx(empty_box.content.height, 24.0);
}

#[test]
fn markers_render_bullet_and_counter_families_with_nesting_and_attributes() {
    let html = r#"
        <ul id="disc"><li id="disc-a">a</li><li id="disc-b">b</li></ul>
        <ul id="circle-list" style="list-style-type: circle"><li id="circle-a">a</li></ul>
        <ul id="square-list" style="list-style-type: square"><li id="square-a">a</li></ul>
        <ol id="decimal"><li id="dec-1">a</li><li id="dec-2">b</li><li id="dec-3">c</li></ol>
        <ol id="leading-zero" style="list-style-type: decimal-leading-zero" start="9"><li id="z-9">a</li><li id="z-10">b</li></ol>
        <ol id="leading-zero-neg" style="list-style-type: decimal-leading-zero" start="-2"><li id="zn-2">a</li><li id="zn-1">b</li><li id="zn-0">c</li></ol>
        <ol id="lower-alpha" style="list-style-type: lower-alpha" start="26"><li id="la-z">a</li><li id="la-aa">b</li><li id="la-ab">c</li></ol>
        <ol id="lower-latin" style="list-style-type: lower-latin" start="0"><li id="ll-0">a</li><li id="ll-1">b</li></ol>
        <ol id="upper-alpha" style="list-style-type: upper-alpha" start="26"><li id="ua-z">a</li><li id="ua-aa">b</li></ol>
        <ol id="lower-roman" style="list-style-type: lower-roman" start="4"><li id="lr-4">a</li><li id="lr-5">b</li></ol>
        <ol id="lower-roman-9" style="list-style-type: lower-roman" start="9"><li id="lr-9">a</li></ol>
        <ol id="lower-roman-4000" style="list-style-type: lower-roman" start="4000"><li id="lr-4000">a</li></ol>
        <ol id="upper-roman" style="list-style-type: upper-roman" start="1994"><li id="ur-1994">a</li></ol>
        <ol id="upper-roman-zero" style="list-style-type: upper-roman" start="0"><li id="ur-0">a</li></ol>
        <ol id="values"><li id="v-a">a</li><li id="v-b" value="10">b</li><li id="v-c">c</li></ol>
        <ul id="ul-values" style="list-style-type: decimal"><li id="uv-a" value="10">a</li><li id="uv-b">b</li></ul>
        <ol id="none-ol" style="list-style-type: none"><li id="none-a">a</li></ol>
        <div id="parent" style="list-style-type: decimal"><li id="div-li-1">a</li><li id="div-li-2">b</li></div>
        <ol id="nest"><li id="n1">one<ul id="nested-ul"><li id="nu-a">a</li><li id="nu-b">b<ul id="nested-ul2"><li id="nu2-a">c</li></ul></li></ul></li><li id="n2">two<ol id="nested-ol" start="5"><li id="no-5">x</li><li id="no-6">y</li></ol></li><li id="n3">three</li></ol>
        <ol id="hidden-ol"><li id="h-a">a</li><li id="h-hidden" style="display: none">h</li><li id="h-b">b</li></ol>
    "#;
    let css = r#"
        html, body { margin: 0; }
        ul, ol, li, p { margin: 0; padding: 0; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let outside = ListStylePosition::Outside;
    assert_marker(&compilation, "disc-a", BULLET, outside);
    assert_marker(&compilation, "disc-b", BULLET, outside);
    assert_marker(&compilation, "circle-a", CIRCLE, outside);
    assert_marker(&compilation, "square-a", SQUARE, outside);
    assert_marker(&compilation, "dec-1", "1.", outside);
    assert_marker(&compilation, "dec-2", "2.", outside);
    assert_marker(&compilation, "dec-3", "3.", outside);
    assert_marker(&compilation, "z-9", "09.", outside);
    assert_marker(&compilation, "z-10", "10.", outside);
    assert_marker(&compilation, "zn-2", "-02.", outside);
    assert_marker(&compilation, "zn-1", "-01.", outside);
    assert_marker(&compilation, "zn-0", "00.", outside);
    assert_marker(&compilation, "la-z", "z.", outside);
    assert_marker(&compilation, "la-aa", "aa.", outside);
    assert_marker(&compilation, "la-ab", "ab.", outside);
    assert_marker(&compilation, "ll-0", "0.", outside);
    assert_marker(&compilation, "ll-1", "1.", outside);
    assert_marker(&compilation, "ua-z", "Z.", outside);
    assert_marker(&compilation, "ua-aa", "AA.", outside);
    assert_marker(&compilation, "lr-4", "iv.", outside);
    assert_marker(&compilation, "lr-5", "v.", outside);
    assert_marker(&compilation, "lr-9", "ix.", outside);
    assert_marker(&compilation, "lr-4000", "4000.", outside);
    assert_marker(&compilation, "ur-1994", "MCMXCIV.", outside);
    assert_marker(&compilation, "ur-0", "0.", outside);
    assert_marker(&compilation, "v-a", "1.", outside);
    assert_marker(&compilation, "v-b", "10.", outside);
    assert_marker(&compilation, "v-c", "11.", outside);
    assert_marker(&compilation, "uv-a", "1.", outside);
    assert_marker(&compilation, "uv-b", "2.", outside);
    assert!(marker(&compilation, "none-a").is_none());
    assert_marker(&compilation, "div-li-1", "1.", outside);
    assert_marker(&compilation, "div-li-2", "2.", outside);
    assert_marker(&compilation, "n1", "1.", outside);
    assert_marker(&compilation, "nu-a", BULLET, outside);
    assert_marker(&compilation, "nu-b", BULLET, outside);
    assert_marker(&compilation, "nu2-a", CIRCLE, outside);
    assert_marker(&compilation, "n2", "2.", outside);
    assert_marker(&compilation, "no-5", "5.", outside);
    assert_marker(&compilation, "no-6", "6.", outside);
    assert_marker(&compilation, "n3", "3.", outside);
    assert_marker(&compilation, "h-a", "1.", outside);
    assert!(layout_box(&compilation, "h-hidden").dom.index() < compilation.dom.nodes().len());
    assert!(compilation
        .layout
        .iter()
        .all(|(_, b)| b.dom != element(&compilation, "h-hidden") || b.marker.is_none()));
    assert_marker(&compilation, "h-b", "2.", outside);
}

#[test]
fn forced_states_update_inherited_markers_and_positions() {
    let html = r#"
        <ul id="list"><li id="item">abc</li></ul>
        <ul id="single"><li id="single-item">abc</li></ul>
    "#;
    let css = r#"
        html, body { margin: 0; }
        ul, li { margin: 0; padding: 0 0 0 40px; font-size: 20px; line-height: 24px; }
        #list { list-style-type: disc; list-style-position: outside; }
        #list:hover { list-style-type: upper-alpha; list-style-position: inside; }
        #single-item { list-style-type: disc; list-style-position: outside; }
        #single-item:focus { list-style-type: lower-alpha; }
        #single-item:active { list-style-position: inside; }
    "#;
    let base = compile_html(html, css);
    assert!(base.diagnostics.is_empty(), "{:?}", base.diagnostics.as_slice());
    assert_marker(&base, "item", BULLET, ListStylePosition::Outside);
    assert_marker(&base, "single-item", BULLET, ListStylePosition::Outside);

    let mut hover = ForcedStates::new();
    hover.insert_state("list", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    assert!(hovered.diagnostics.is_empty(), "{:?}", hovered.diagnostics.as_slice());
    assert_marker(&hovered, "item", "A.", ListStylePosition::Inside);
    let hovered_marker = marker(&hovered, "item").expect("hovered marker");
    approx(hovered_marker.rect.x, 0.0);
    assert_marker(&hovered, "single-item", BULLET, ListStylePosition::Outside);

    let mut focus = ForcedStates::new();
    focus.insert_state("single-item", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    assert!(focused.diagnostics.is_empty(), "{:?}", focused.diagnostics.as_slice());
    assert_marker(&focused, "single-item", "a.", ListStylePosition::Outside);

    let mut active = ForcedStates::new();
    active.insert_state("single-item", InteractionState::Active);
    let activated = compile_html_states(html, css, &active);
    assert!(
        activated.diagnostics.is_empty(),
        "{:?}",
        activated.diagnostics.as_slice()
    );
    let active_marker = marker(&activated, "single-item").expect("active marker");
    assert_eq!(active_marker.text, BULLET);
    assert_eq!(active_marker.position, ListStylePosition::Inside);
    approx(active_marker.rect.x, 40.0);
}

#[test]
fn unsupported_list_contexts_skip_markers_with_layout_fallback_diagnostics() {
    let html = r#"
        <ul id="flex-list" style="display: flex"><li id="flex-li">a</li><li id="flex-none" style="list-style-type: none">b</li></ul>
        <ul id="grid-list" style="display: grid"><li id="grid-li">a</li></ul>
        <ul id="ib-list" style="display: inline-block"><li id="ib-li">a</li></ul>
        <ul id="inline-ul"><li id="inline-li" style="display: inline">a</li></ul>
        <ul id="inline-block-ul"><li id="inline-block-li" style="display: inline-block">a</li></ul>
        <ul id="flex-item-ul"><li id="flex-item-li" style="display: flex">a</li></ul>
        <ul id="abs-ul"><li id="abs-li" style="position: absolute; top: 0; left: 0">a</li></ul>
        <table id="table"><tr><td><ul id="table-ul"><li id="table-li">a</li></ul></td></tr></table>
    "#;
    let css = r#"
        html, body { margin: 0; }
        ul, li { margin: 0; padding: 0; }
        #flex-list, #grid-list, #ib-list, #inline-ul, #inline-block-ul, #flex-item-ul, #abs-ul, #table-ul {
            list-style-type: disc;
        }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedValue),
        "supported list-style values must not report unsupported values: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, reason) in [
        ("flex-li", "li is outside a normal block container"),
        ("grid-li", "li is outside a normal block container"),
        ("ib-li", "li is outside a normal block container"),
        ("inline-li", "li display: inline is outside the supported block subset"),
        (
            "inline-block-li",
            "li display: inline-block is outside the supported block subset",
        ),
        ("flex-item-li", "li display: flex is outside the supported block subset"),
        ("abs-li", "out-of-flow li is outside the supported subset"),
        (
            "table-li",
            "table or replaced element context is outside the supported subset",
        ),
    ] {
        assert!(
            marker(&compilation, id).is_none(),
            "html:{id} must skip its marker"
        );
        let diagnostics = diagnostics_for_element(&compilation, id);
        assert_eq!(
            diagnostics.len(),
            1,
            "expected one layout fallback for html:{id}, got {:?}",
            compilation.diagnostics.as_slice()
        );
        let diagnostic = diagnostics[0];
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::LayoutFallback,
            "html:{id}: {diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(reason),
            "html:{id}: expected message containing {reason:?}, got {:?}",
            diagnostic.message
        );
    }
    let diagnostics = diagnostics_for_element(&compilation, "flex-none");
    assert!(
        diagnostics.is_empty(),
        "list-style-type: none must not warn in unsupported contexts: {diagnostics:?}"
    );
    assert!(marker(&compilation, "flex-none").is_none());
}

#[test]
fn marker_depth_counter_and_item_limits_fall_back_with_diagnostics() {
    // Depth limit: 32 nested list levels generate markers; deeper levels skip.
    let mut depth_html = String::new();
    for depth in 1..=34 {
        depth_html.push_str(&format!("<ul><li id=\"d{depth}\">t"));
    }
    for _ in 1..=34 {
        depth_html.push_str("</li></ul>");
    }
    let depth_compilation = compile_html(
        &depth_html,
        r#"html, body { margin: 0; } ul, li { margin: 0; padding: 0; } li { list-style-type: decimal; }"#,
    );
    assert!(marker(&depth_compilation, "d32").is_some());
    assert!(marker(&depth_compilation, "d33").is_none());
    assert!(marker(&depth_compilation, "d34").is_none());
    let depth_warnings: Vec<&Diagnostic> = depth_compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.message.contains("list nesting exceeded 32 levels"))
        .collect();
    assert_eq!(
        depth_warnings.len(),
        2,
        "expected depth fallback for levels 33 and 34: {:?}",
        depth_compilation.diagnostics.as_slice()
    );
    for diagnostic in depth_warnings {
        assert_eq!(diagnostic.code, DiagnosticCode::LayoutFallback);
    }

    // Counter and attribute limits.
    let counter_html = r#"
        <ol id="max-start" start="1000000"><li id="max-a">a</li><li id="max-b">b</li></ol>
        <ol id="over-start" start="1000001"><li id="over-a">a</li></ol>
        <ol id="neg-start" start="-1000000"><li id="neg-a">a</li><li id="neg-b">b</li></ol>
        <ol id="reversed" reversed><li id="rev-a">a</li></ol>
        <ol id="bad-start" start="abc"><li id="bad-a">a</li></ol>
        <ol id="value-list"><li id="val-a">a</li><li id="val-b" value="1000001">b</li><li id="val-c" value="xyz">c</li><li id="val-d" value="-3">d</li></ol>
        <ol id="hidden-value"><li id="hva">a</li><li id="hvb" value="10" style="display: none">h</li><li id="hvc">b</li></ol>
    "#;
    let counter_css = r#"
        html, body { margin: 0; }
        ol, li { margin: 0; padding: 0; }
    "#;
    let counter_compilation = compile_html(counter_html, counter_css);
    assert_marker(&counter_compilation, "max-a", "1000000.", ListStylePosition::Outside);
    assert!(marker(&counter_compilation, "max-b").is_none());
    assert_marker(&counter_compilation, "over-a", "1.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "neg-a", "-1000000.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "neg-b", "-999999.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "rev-a", "1.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "bad-a", "1.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "val-a", "1.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "val-b", "2.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "val-c", "3.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "val-d", "-3.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "hva", "1.", ListStylePosition::Outside);
    assert_marker(&counter_compilation, "hvc", "2.", ListStylePosition::Outside);

    let messages: Vec<&str> = counter_compilation
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    for expected in [
        "list counter 1000001 exceeds the supported limit 1000000; marker skipped",
        "ol start attribute exceeds the supported list counter limit 1000000; using 1",
        "ol reversed attribute is not supported; numbering is forward",
        "ol start attribute \"abc\" is not an integer; using 1",
        "li value attribute exceeds the supported list counter limit 1000000; value ignored",
        "li value attribute \"xyz\" is not an integer; value ignored",
    ] {
        assert!(
            messages.iter().any(|message| message.contains(expected)),
            "missing diagnostic containing {expected:?}: {messages:?}"
        );
    }
    assert!(counter_compilation
        .diagnostics
        .iter()
        .all(|diagnostic| diagnostic.code == DiagnosticCode::LayoutFallback));
    assert_eq!(counter_compilation.diagnostics.len(), 6);

    // Item count limit: 10000 direct items keep markers, later items are skipped.
    let mut many_html = String::from("<ul id=\"many\" style=\"list-style-type: decimal\">");
    for _ in 0..10_001 {
        many_html.push_str("<li>a</li>");
    }
    many_html.push_str("</ul>");
    let many_options = CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 30_000,
    };
    let many_compilation =
        compile(&many_html, &[r#"html, body { margin: 0; } ul, li { margin: 0; padding: 0; }"#], &many_options)
            .expect("compile many items");
    let marker_count = many_compilation
        .layout
        .iter()
        .filter(|(_, layout_box)| layout_box.marker.is_some())
        .count();
    assert_eq!(marker_count, 10_000);
    let item_warnings: Vec<&Diagnostic> = many_compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic
                .message
                .contains("list exceeded 10000 items; remaining markers were skipped")
        })
        .collect();
    assert_eq!(
        item_warnings.len(),
        1,
        "expected one item limit fallback: {:?}",
        many_compilation.diagnostics.as_slice()
    );
    assert_eq!(item_warnings[0].code, DiagnosticCode::LayoutFallback);
}

#[test]
fn non_list_documents_have_no_markers_and_list_style_does_not_change_layout() {
    let html = r#"<div id="root"><p id="para">abc</p><span id="span">def</span></div>"#;
    let base_css = r#"
        html, body { margin: 0; }
        #root { width: 200px; padding: 4px; border: 2px solid #000000; }
        #span { display: inline-block; width: 30px; }
    "#;
    let base = compile_html(html, base_css);
    let with_list_style = compile_html(
        html,
        &format!(
            "{base_css}\n#root {{ list-style-type: square; list-style-position: inside; }}\n#para {{ list-style: upper-roman inside; }}\n"
        ),
    );
    assert!(base.diagnostics.is_empty(), "{:?}", base.diagnostics.as_slice());
    assert!(
        with_list_style.diagnostics.is_empty(),
        "{:?}",
        with_list_style.diagnostics.as_slice()
    );
    assert!(base
        .layout
        .iter()
        .all(|(_, layout_box)| layout_box.marker.is_none()));
    assert!(with_list_style
        .layout
        .iter()
        .all(|(_, layout_box)| layout_box.marker.is_none()));
    assert_eq!(
        layout_signature(&base),
        layout_signature(&with_list_style),
        "list-style declarations on non-list elements must not change layout"
    );
    assert_eq!(style(&with_list_style, "root").list_style_type, ListStyleType::Square);
    assert_eq!(
        style(&with_list_style, "span").list_style_type,
        ListStyleType::Square
    );
    assert_eq!(style(&with_list_style, "span").list_style_position, ListStylePosition::Inside);
    let node = element(&base, "para");
    let diagnostics: Vec<&Diagnostic> = base
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.element.as_deref() == base.dom.path(node).map(|p| p.as_str()))
        .collect();
    assert!(diagnostics.is_empty());
}
