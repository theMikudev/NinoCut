//! M40 CSS `float` and `clear` v1: non-inherited keyword parsing and typed
//! diagnostics, cascade/specificity/!important/var()/forced states, computed
//! serde compatibility, float layout geometry (shrink-to-fit, side-by-side
//! stacking, wrapping, float-aware inline lines), clear placement, unchanged
//! defaults, unsupported-context fallback diagnostics, and bounded
//! pathological float counts/sizes.

use ninocut_html::style::{
    BackgroundEdge, BackgroundPosition, BackgroundPositionComponent, Dimension,
};
use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Clear, Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, Float,
    ForcedStates, InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size, TextRun,
    ValueContext, ValueErrorKind,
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

fn text_runs_from<'a>(compilation: &'a Compilation, box_id: BoxId, runs: &mut Vec<&'a TextRun>) {
    let Some(layout_box) = compilation.layout.get(box_id) else {
        return;
    };
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            runs.push(run);
        }
    }
    for child in &layout_box.children {
        text_runs_from(compilation, *child, runs);
    }
}

fn text_runs<'a>(compilation: &'a Compilation, id: &str) -> Vec<&'a TextRun> {
    let mut runs = Vec::new();
    text_runs_from(compilation, box_id(compilation, id), &mut runs);
    runs
}

fn diagnostics_for<'a>(compilation: &'a Compilation, selector: &str) -> Vec<&'a Diagnostic> {
    compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.selector.as_deref() == Some(selector))
        .collect()
}

fn diagnostic_for<'a>(compilation: &'a Compilation, selector: &str) -> &'a Diagnostic {
    let matching = diagnostics_for(compilation, selector);
    assert_eq!(
        matching.len(),
        1,
        "expected one diagnostic for {selector}, got {:?}",
        compilation.diagnostics.as_slice()
    );
    matching[0]
}

fn layout_diagnostics_for<'a>(compilation: &'a Compilation, selector: &str) -> Vec<&'a Diagnostic> {
    let id = selector.strip_prefix('#').unwrap_or(selector);
    let Some(path) = compilation.dom.path(element(compilation, id)) else {
        return Vec::new();
    };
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

fn parse_float(input: &str, context: ValueContext) -> Float {
    match parse_declared_value(PropertyId::Float, input, context) {
        Ok(PropertyValue::Float(value)) => value,
        Ok(other) => panic!("expected float for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid float {input:?}, got {error}"),
    }
}

fn parse_clear(input: &str, context: ValueContext) -> Clear {
    match parse_declared_value(PropertyId::Clear, input, context) {
        Ok(PropertyValue::Clear(value)) => value,
        Ok(other) => panic!("expected clear for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid clear {input:?}, got {error}"),
    }
}

fn assert_float(compilation: &Compilation, id: &str, expected: Float) {
    let actual = style(compilation, id).float;
    assert_eq!(actual, expected, "html:{id}");
}

fn assert_clear(compilation: &Compilation, id: &str, expected: Clear) {
    let actual = style(compilation, id).clear;
    assert_eq!(actual, expected, "html:{id}");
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

#[test]
fn float_and_clear_parse_keywords_and_report_typed_diagnostics() {
    assert!(is_supported_property("float"));
    assert!(is_supported_property("clear"));
    assert_eq!(PropertyId::from_name("float"), Some(PropertyId::Float));
    assert_eq!(PropertyId::from_name("clear"), Some(PropertyId::Clear));
    assert_eq!(PropertyId::Float.as_str(), "float");
    assert_eq!(PropertyId::Clear.as_str(), "clear");

    let default = ValueContext::default();
    for (input, expected) in [
        ("none", Float::None),
        ("NONE", Float::None),
        ("  None  ", Float::None),
        ("left", Float::Left),
        ("LEFT", Float::Left),
        ("Left", Float::Left),
        (" right ", Float::Right),
        ("RIGHT", Float::Right),
    ] {
        assert_eq!(parse_float(input, default), expected, "{input:?}");
    }
    for (input, expected) in [
        ("none", Clear::None),
        ("NONE", Clear::None),
        ("left", Clear::Left),
        ("LEFT", Clear::Left),
        ("right", Clear::Right),
        ("RIGHT", Clear::Right),
        ("both", Clear::Both),
        ("BOTH", Clear::Both),
        ("  BoTh  ", Clear::Both),
    ] {
        assert_eq!(parse_clear(input, default), expected, "{input:?}");
    }

    for (property, input) in [
        (PropertyId::Float, ""),
        (PropertyId::Float, "   "),
        (PropertyId::Float, "12px"),
        (PropertyId::Float, "left / right"),
        (PropertyId::Float, "left right extra"),
        (PropertyId::Float, "left !important"),
        (PropertyId::Clear, ""),
        (PropertyId::Clear, "   "),
        (PropertyId::Clear, "12px"),
        (PropertyId::Clear, "left / right"),
        (PropertyId::Clear, "left right extra"),
        (PropertyId::Clear, "both !important"),
    ] {
        let error = parse_declared_value(property, input, default)
            .expect_err(&format!("expected invalid {property:?} {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{property:?} {input:?}: {error}");
        assert_eq!(error.property, property.as_str());
        assert!(
            error.message.contains("keyword"),
            "{property:?} {input:?}: {:?}",
            error.message
        );
    }

    for (property, input, message_part) in [
        (
            PropertyId::Float,
            "left right",
            "two-keyword float values are outside the supported subset",
        ),
        (
            PropertyId::Float,
            "inline-start",
            "float: inline-start is outside the supported subset",
        ),
        (
            PropertyId::Float,
            "inline-end",
            "float: inline-end is outside the supported subset",
        ),
        (
            PropertyId::Float,
            "inherit",
            "float: inherit CSS-wide keyword is outside the supported subset",
        ),
        (PropertyId::Float, "initial", "CSS-wide keyword is outside the supported subset"),
        (PropertyId::Float, "unset", "CSS-wide keyword is outside the supported subset"),
        (PropertyId::Float, "revert", "CSS-wide keyword is outside the supported subset"),
        (
            PropertyId::Float,
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        (PropertyId::Float, "calc(1px)", "() is outside the supported subset"),
        (PropertyId::Float, "var(--x)", "() is outside the supported subset"),
        (
            PropertyId::Clear,
            "left right",
            "two-keyword clear values are outside the supported subset",
        ),
        (
            PropertyId::Clear,
            "inline-start",
            "clear: inline-start is outside the supported subset",
        ),
        (
            PropertyId::Clear,
            "inline-end",
            "clear: inline-end is outside the supported subset",
        ),
        (
            PropertyId::Clear,
            "inherit",
            "clear: inherit CSS-wide keyword is outside the supported subset",
        ),
        (PropertyId::Clear, "initial", "CSS-wide keyword is outside the supported subset"),
        (PropertyId::Clear, "unset", "CSS-wide keyword is outside the supported subset"),
        (PropertyId::Clear, "revert", "CSS-wide keyword is outside the supported subset"),
        (
            PropertyId::Clear,
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        (PropertyId::Clear, "min(1px, 2px)", "() is outside the supported subset"),
    ] {
        let error = parse_declared_value(property, input, default)
            .expect_err(&format!("expected unsupported {property:?} {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{property:?} {input:?}: {error}"
        );
        assert_eq!(error.property, property.as_str());
        assert!(
            error.message.contains(message_part),
            "{property:?} {input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn float_and_clear_diagnostics_are_typed_and_fall_back_to_prior_values() {
    let invalid_cases = [
        ("float-invalid-number", "float", "12px", "expected a float keyword"),
        ("float-invalid-slash", "float", "left / right", "expected a single float keyword"),
        (
            "float-invalid-three",
            "float",
            "left right extra",
            "expected a single float keyword",
        ),
        ("clear-invalid-number", "clear", "12px", "expected a clear keyword"),
        ("clear-invalid-slash", "clear", "left / right", "expected a single clear keyword"),
        (
            "clear-invalid-three",
            "clear",
            "left right extra",
            "expected a single clear keyword",
        ),
    ];
    let unsupported_cases = [
        (
            "float-unsupported-two",
            "float",
            "left right",
            "two-keyword float values are outside the supported subset",
        ),
        (
            "float-unsupported-inline-start",
            "float",
            "inline-start",
            "float: inline-start is outside the supported subset",
        ),
        (
            "float-unsupported-inline-end",
            "float",
            "inline-end",
            "float: inline-end is outside the supported subset",
        ),
        (
            "float-unsupported-inherit",
            "float",
            "inherit",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "float-unsupported-initial",
            "float",
            "initial",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "float-unsupported-unset",
            "float",
            "unset",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "float-unsupported-revert",
            "float",
            "revert",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "float-unsupported-revert-layer",
            "float",
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "float-unsupported-calc",
            "float",
            "calc(1px)",
            "() is outside the supported subset",
        ),
        (
            "clear-unsupported-two",
            "clear",
            "left right",
            "two-keyword clear values are outside the supported subset",
        ),
        (
            "clear-unsupported-inline-start",
            "clear",
            "inline-start",
            "clear: inline-start is outside the supported subset",
        ),
        (
            "clear-unsupported-inherit",
            "clear",
            "inherit",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "clear-unsupported-unset",
            "clear",
            "unset",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "clear-unsupported-calc",
            "clear",
            "calc(1px)",
            "() is outside the supported subset",
        ),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"float: left; float: 2px; clear: both; clear: 2px\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, property, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        if *property == "float" {
            css.push_str(&format!(
                "#{id} {{ float: left; float: {value}; clear: both; }}\n"
            ));
        } else {
            css.push_str(&format!(
                "#{id} {{ float: right; clear: both; clear: {value}; }}\n"
            ));
        }
    }
    css.push_str("#float-unsupported-var { float: left; float: var(--side); clear: both; }\n");
    markup.push_str("<div id=\"float-unsupported-var\"></div>\n");
    css.push_str("#fallthrough { float: right; float: inherit; float: none; }\n");
    css.push_str("#clear-fallthrough { clear: both; clear: revert; clear: left; }\n");
    markup.push_str("<div id=\"fallthrough\"></div>\n");
    markup.push_str("<div id=\"clear-fallthrough\"></div>\n");
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "float and clear must be recognized as supported: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, _, message_part) in invalid_cases.iter() {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::InvalidValue,
            "{diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        if id.starts_with("float") {
            assert_float(&compilation, id, Float::Left);
            assert_clear(&compilation, id, Clear::Both);
        } else {
            assert_float(&compilation, id, Float::Right);
            assert_clear(&compilation, id, Clear::Both);
        }
    }
    for (id, _, _, message_part) in unsupported_cases.iter() {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::UnsupportedValue,
            "{diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        if id.starts_with("float") {
            assert_float(&compilation, id, Float::Left);
            assert_clear(&compilation, id, Clear::Both);
        } else {
            assert_float(&compilation, id, Float::Right);
            assert_clear(&compilation, id, Clear::Both);
        }
    }

    let var_diagnostics = diagnostics_for(&compilation, "#float-unsupported-var");
    assert_eq!(var_diagnostics.len(), 2, "{var_diagnostics:?}");
    assert!(
        var_diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UndefinedCustomProperty
                && diagnostic.message.contains("--side")
        }),
        "{var_diagnostics:?}"
    );
    assert!(
        var_diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::InvalidValue
                && diagnostic.message.contains("keyword")
        }),
        "{var_diagnostics:?}"
    );
    assert_float(&compilation, "float-unsupported-var", Float::Left);
    assert_clear(&compilation, "float-unsupported-var", Clear::Both);

    let inline = diagnostics_for(&compilation, "inline style");
    assert_eq!(inline.len(), 2, "{inline:?}");
    for diagnostic in inline {
        assert_eq!(diagnostic.code, DiagnosticCode::InvalidValue, "{diagnostic:?}");
        assert!(diagnostic.message.contains("keyword"), "{diagnostic:?}");
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert_eq!(
            diagnostic.element.as_deref(),
            Some(
                compilation
                    .dom
                    .path(element(&compilation, "inline-bad"))
                    .expect("inline-bad path")
                    .as_str()
            )
        );
    }
    assert_float(&compilation, "inline-bad", Float::Left);
    assert_clear(&compilation, "inline-bad", Clear::Both);

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_float(&compilation, "fallthrough", Float::None);
    let clear_fallthrough = diagnostic_for(&compilation, "#clear-fallthrough");
    assert_eq!(
        clear_fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{clear_fallthrough:?}"
    );
    assert_clear(&compilation, "clear-fallthrough", Clear::Left);
}

#[test]
fn float_and_clear_are_non_inherited_cascade_and_use_forced_states() {
    let html = r#"
        <div id="parent"><div id="child"></div></div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="specificity"></div>
        <div id="var-float"></div>
        <div id="var-clear"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="float: right; clear: left"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { float: left; clear: both; }
        #duplicate { float: left; float: right; clear: left; clear: both; }
        #important { float: none !important; clear: none !important; }
        #important { float: left; clear: right; }
        #specificity { float: left; clear: right; }
        div#specificity { float: right; clear: left; }
        #var-float { --f: left; float: var(--f); }
        #var-clear { --c: both; clear: var(--c); }
        #var-fallback { float: var(--missing, right); clear: var(--missing, left); }
        #inline { float: left; clear: right; }
        #state { float: left; clear: left; }
        #state:hover { float: right; clear: right; }
        #state:focus { float: right; clear: both; }
        #state:active { float: none; clear: none; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_eq!(ComputedStyle::initial().float, Float::None);
    assert_eq!(ComputedStyle::initial().clear, Clear::None);
    assert_eq!(ComputedStyle::default().float, Float::None);
    assert_eq!(ComputedStyle::default().clear, Clear::None);
    assert_float(&compilation, "parent", Float::Left);
    assert_clear(&compilation, "parent", Clear::Both);
    assert_float(&compilation, "child", Float::None);
    assert_clear(&compilation, "child", Clear::None);
    assert_float(&compilation, "duplicate", Float::Right);
    assert_clear(&compilation, "duplicate", Clear::Both);
    assert_float(&compilation, "important", Float::None);
    assert_clear(&compilation, "important", Clear::None);
    assert_float(&compilation, "specificity", Float::Right);
    assert_clear(&compilation, "specificity", Clear::Left);
    assert_float(&compilation, "var-float", Float::Left);
    assert_clear(&compilation, "var-clear", Clear::Both);
    assert_float(&compilation, "var-fallback", Float::Right);
    assert_clear(&compilation, "var-fallback", Clear::Left);
    assert_float(&compilation, "inline", Float::Right);
    assert_clear(&compilation, "inline", Clear::Left);
    assert_float(&compilation, "state", Float::Left);
    assert_clear(&compilation, "state", Clear::Left);
    assert_float(&compilation, "state-child", Float::None);
    assert_clear(&compilation, "state-child", Clear::None);

    let inherited = ComputedStyle::inherited_from(style(&compilation, "parent"));
    assert_eq!(inherited.float, Float::None);
    assert_eq!(inherited.clear, Clear::None);

    for (state, expected_float, expected_clear) in [
        (InteractionState::Hover, Float::Right, Clear::Right),
        (InteractionState::Focus, Float::Right, Clear::Both),
        (InteractionState::Active, Float::None, Clear::None),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_float(&forced_compilation, "state", expected_float);
        assert_clear(&forced_compilation, "state", expected_clear);
        assert_float(&forced_compilation, "state-child", Float::None);
        assert_clear(&forced_compilation, "state-child", Clear::None);
        assert_float(&forced_compilation, "parent", Float::Left);
        assert_clear(&forced_compilation, "parent", Clear::Both);
    }
}

#[test]
fn float_and_clear_computed_style_serde_defaults_missing_fields_to_none() {
    let initial = ComputedStyle::initial();
    assert_eq!(initial.float, Float::None);
    assert_eq!(initial.clear, Clear::None);
    for (value, expected) in [
        (Float::None, "\"none\""),
        (Float::Left, "\"left\""),
        (Float::Right, "\"right\""),
    ] {
        let json = serde_json::to_string(&value).expect("serialize float");
        assert_eq!(json, expected);
        let roundtrip: Float = serde_json::from_str(&json).expect("deserialize float");
        assert_eq!(roundtrip, value);
    }
    for (value, expected) in [
        (Clear::None, "\"none\""),
        (Clear::Left, "\"left\""),
        (Clear::Right, "\"right\""),
        (Clear::Both, "\"both\""),
    ] {
        let json = serde_json::to_string(&value).expect("serialize clear");
        assert_eq!(json, expected);
        let roundtrip: Clear = serde_json::from_str(&json).expect("deserialize clear");
        assert_eq!(roundtrip, value);
    }

    let mut styled = initial.clone();
    styled.float = Float::Right;
    styled.clear = Clear::Both;
    // Use edge background-position components so the full ComputedStyle JSON
    // roundtrip is not masked by the pre-existing internally tagged
    // BackgroundPosition/Dimension "kind" key collision.
    styled.background_position = BackgroundPosition {
        x: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Left,
            offset: Dimension::Px(0.0),
        },
        y: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Top,
            offset: Dimension::Px(0.0),
        },
    };
    let value = serde_json::to_value(&styled).expect("serialize styled style");
    assert_eq!(
        value.get("float").and_then(serde_json::Value::as_str),
        Some("right")
    );
    assert_eq!(
        value.get("clear").and_then(serde_json::Value::as_str),
        Some("both")
    );
    let mut object = value
        .as_object()
        .expect("computed style serializes as an object")
        .clone();
    object.remove("float");
    object.remove("clear");
    let restored: ComputedStyle = serde_json::from_value(serde_json::Value::Object(object))
        .expect("deserialize style without float/clear");
    assert_eq!(restored.float, Float::None);
    assert_eq!(restored.clear, Clear::None);
    let mut expected = styled.clone();
    expected.float = Float::None;
    expected.clear = Clear::None;
    assert_eq!(restored, expected);
}

#[test]
fn float_left_right_geometry_margins_and_auto_shrink_to_fit() {
    let html = r#"
        <div id="c-left"><div id="left"></div></div>
        <div id="c-right"><div id="right"></div></div>
        <div id="c-short"><div id="auto-short">aa bb</div></div>
        <div id="c-fill"><div id="auto-fill">aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt</div></div>
        <div id="c-boxed"><div id="boxed"></div><div id="after-boxed"></div></div>
        <div id="c-before"><div id="before"></div><div id="at-cursor"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #c-left, #c-right, #c-short, #c-fill, #c-boxed, #c-before {
            position: absolute; left: 0; top: 0; width: 300px;
            font-size: 10px; line-height: 16px;
        }
        #left { float: left; width: 80px; height: 40px; }
        #right { float: right; width: 50px; height: 30px; }
        #auto-short { float: left; font-size: 10px; line-height: 16px; }
        #auto-fill { float: left; font-size: 10px; line-height: 16px; }
        #boxed {
            float: left; width: 80px; height: 20px;
            margin: 4px 6px 8px 3px; padding: 5px; border: 2px solid #000000;
        }
        #after-boxed { float: left; width: 50px; height: 20px; }
        #before { height: 30px; }
        #at-cursor { float: left; width: 30px; height: 10px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let left = layout_box(&compilation, "left");
    approx(left.border_box().x, 0.0);
    approx(left.border_box().y, 0.0);
    approx(left.border_box().width, 80.0);
    approx(left.border_box().height, 40.0);
    assert_float(&compilation, "left", Float::Left);

    let right = layout_box(&compilation, "right");
    approx(right.border_box().x, 250.0);
    approx(right.border_box().y, 0.0);
    approx(right.border_box().width, 50.0);
    approx(right.border_box().height, 30.0);
    assert_float(&compilation, "right", Float::Right);

    let auto_short = layout_box(&compilation, "auto-short");
    approx(auto_short.border_box().x, 0.0);
    approx(auto_short.border_box().width, 25.0);
    assert!(auto_short.border_box().height > 0.0);
    assert!(auto_short.border_box().height.is_finite());

    let auto_fill = layout_box(&compilation, "auto-fill");
    approx(auto_fill.border_box().x, 0.0);
    approx(auto_fill.border_box().width, 300.0);
    assert!(auto_fill.border_box().height > 0.0);
    assert!(auto_fill.border_box().height.is_finite());

    let boxed = layout_box(&compilation, "boxed");
    approx(boxed.margin_box().x, 0.0);
    approx(boxed.margin_box().y, 0.0);
    approx(boxed.margin_box().width, 103.0);
    approx(boxed.margin_box().height, 46.0);
    approx(boxed.border_box().x, 3.0);
    approx(boxed.border_box().y, 4.0);
    approx(boxed.border_box().width, 94.0);
    approx(boxed.border_box().height, 34.0);
    approx(boxed.content.x, 10.0);
    approx(boxed.content.y, 11.0);
    approx(boxed.content.width, 80.0);
    approx(boxed.content.height, 20.0);
    let after_boxed = layout_box(&compilation, "after-boxed");
    approx(after_boxed.margin_box().x, 103.0);
    approx(after_boxed.margin_box().y, 0.0);
    approx(after_boxed.border_box().x, 103.0);
    approx(after_boxed.border_box().y, 0.0);

    let before = layout_box(&compilation, "before");
    approx(before.border_box().y, 0.0);
    approx(before.border_box().height, 30.0);
    let at_cursor = layout_box(&compilation, "at-cursor");
    approx(at_cursor.border_box().x, 0.0);
    approx(at_cursor.border_box().y, 30.0);
}

#[test]
fn floats_stack_side_by_side_and_drop_below_when_they_do_not_fit() {
    let html = r#"
        <div id="c-row">
            <div id="f1" class="box"></div>
            <div id="f2" class="box"></div>
            <div id="f3" class="small"></div>
            <div id="f4" class="box"></div>
        </div>
        <div id="c-drop">
            <div id="g1" class="box"></div>
            <div id="g2" class="box"></div>
            <div id="g3" class="wide"></div>
        </div>
        <div id="c-right">
            <div id="r1" class="rbox"></div>
            <div id="r2" class="rbox"></div>
            <div id="r3" class="rwide"></div>
        </div>
        <div id="c-mix">
            <div id="l1" class="lbox"></div>
            <div id="r4" class="rbox2"></div>
            <div id="l2" class="lbox"></div>
        </div>
        <div id="c-clear-float">
            <div id="cf1" class="tall"></div>
            <div id="cf2"></div>
        </div>
        <div id="c-clear-right-float">
            <div id="cr1" class="tall"></div>
            <div id="cr2"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #c-row, #c-drop, #c-right, #c-mix, #c-clear-float, #c-clear-right-float {
            position: absolute; left: 0; top: 0; width: 300px;
        }
        .box { float: left; width: 100px; height: 40px; }
        .small { float: left; width: 50px; height: 40px; }
        .wide { float: left; width: 150px; height: 20px; }
        .rbox { float: right; width: 100px; height: 30px; }
        .rwide { float: right; width: 150px; height: 20px; }
        .lbox { float: left; width: 100px; height: 30px; }
        .rbox2 { float: right; width: 100px; height: 30px; }
        .tall { float: left; width: 50px; height: 60px; }
        #cf2 { float: left; clear: left; width: 50px; height: 20px; }
        #cr2 { float: left; clear: right; width: 50px; height: 20px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, x, y) in [
        ("f1", 0.0, 0.0),
        ("f2", 100.0, 0.0),
        ("f3", 200.0, 0.0),
        ("f4", 0.0, 40.0),
        ("g1", 0.0, 0.0),
        ("g2", 100.0, 0.0),
        ("g3", 0.0, 40.0),
        ("r1", 200.0, 0.0),
        ("r2", 100.0, 0.0),
        ("r3", 150.0, 30.0),
        ("l1", 0.0, 0.0),
        ("r4", 200.0, 0.0),
        ("l2", 100.0, 0.0),
        ("cf1", 0.0, 0.0),
        ("cf2", 0.0, 60.0),
        ("cr1", 0.0, 0.0),
        ("cr2", 50.0, 0.0),
    ] {
        let layout_box = layout_box(&compilation, id);
        approx(layout_box.border_box().x, x);
        approx(layout_box.border_box().y, y);
    }
}

#[test]
fn following_inline_lines_avoid_left_and_right_floats() {
    let unit = "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu vvvv wwww xxxx yyyy zzzz aaaa bbbb cccc dddd eeee ffff gggg hhhh";
    let words = format!("{unit} {unit}");
    let html = format!(
        r#"
        <div id="left-wrap"><div id="lf"></div><div id="lt">{words}</div></div>
        <div id="right-wrap"><div id="rf"></div><div id="rt">{words}</div></div>
        <div id="both-wrap"><div id="bl"></div><div id="br"></div><div id="bt">{words}</div></div>
        <div id="br-wrap"><div id="bf"></div><div id="btext">aa<br>bb</div></div>
        "#
    );
    let css = r#"
        html, body { margin: 0; }
        #left-wrap, #right-wrap, #both-wrap, #br-wrap {
            position: absolute; left: 0; top: 0; width: 300px;
            font-size: 10px; line-height: 16px;
        }
        #lf { float: left; width: 80px; height: 40px; }
        #rf { float: right; width: 80px; height: 40px; }
        #bl { float: left; width: 80px; height: 40px; }
        #br { float: right; width: 60px; height: 40px; }
        #bf { float: left; width: 80px; height: 40px; }
        #lt, #rt, #bt, #btext { font-size: 10px; line-height: 16px; }
    "#;
    let compilation = compile_html(&html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    for id in ["lt", "rt", "bt", "btext"] {
        let copy = layout_box(&compilation, id);
        approx(copy.content.x, 0.0);
        approx(copy.content.width, 300.0);
    }

    let lt = first_text_run(&compilation, "lt");
    assert!(lt.lines.len() >= 6, "expected wrapped lines: {:?}", lt.lines);
    let mut narrowed = 0;
    let mut full = 0;
    for line in &lt.lines {
        assert!(
            line.rect.x + line.rect.width <= 300.05,
            "left float line overflows container: {:?}",
            line
        );
        if line.rect.y < 39.99 {
            assert!(
                line.rect.x >= 79.95,
                "line overlapping left float must start after it: {:?}",
                line
            );
            assert!(
                line.rect.x + line.rect.width <= 300.05,
                "narrowed line overflows: {:?}",
                line
            );
            narrowed += 1;
        } else {
            approx(line.rect.x, 0.0);
            full += 1;
        }
    }
    assert!(narrowed > 0, "expected narrowed lines beside left float: {:?}", lt.lines);
    assert!(full > 0, "expected full-width lines below left float: {:?}", lt.lines);

    let rt = first_text_run(&compilation, "rt");
    let mut narrowed = 0;
    let mut full = 0;
    for line in &rt.lines {
        approx(line.rect.x, 0.0);
        if line.rect.y < 39.99 {
            assert!(
                line.rect.x + line.rect.width <= 220.05,
                "line overlapping right float must end before it: {:?}",
                line
            );
            narrowed += 1;
        } else {
            full += 1;
        }
    }
    assert!(narrowed > 0, "expected narrowed lines beside right float: {:?}", rt.lines);
    assert!(full > 0, "expected full-width lines below right float: {:?}", rt.lines);
    assert!(
        rt.lines
            .iter()
            .any(|line| line.rect.x + line.rect.width > 220.1),
        "expected at least one line to use the width freed below the float: {:?}",
        rt.lines
    );

    let bt = first_text_run(&compilation, "bt");
    let mut narrowed = 0;
    let mut full = 0;
    for line in &bt.lines {
        if line.rect.y < 39.99 {
            assert!(
                line.rect.x >= 79.95,
                "line overlapping left float must start after it: {:?}",
                line
            );
            assert!(
                line.rect.x + line.rect.width <= 240.05,
                "line overlapping right float must end before it: {:?}",
                line
            );
            narrowed += 1;
        } else {
            approx(line.rect.x, 0.0);
            full += 1;
        }
    }
    assert!(narrowed > 0, "expected narrowed lines beside both floats: {:?}", bt.lines);
    assert!(full > 0, "expected full-width lines below both floats: {:?}", bt.lines);

    let btext_runs = text_runs(&compilation, "btext");
    assert_eq!(btext_runs.len(), 2, "{btext_runs:?}");
    let btext_lines: Vec<_> = btext_runs
        .iter()
        .flat_map(|run| run.lines.iter())
        .collect();
    assert_eq!(btext_lines.len(), 2, "{btext_lines:?}");
    for line in btext_lines {
        assert!(
            line.rect.x >= 79.95,
            "line after a hard break must still avoid the float: {:?}",
            line
        );
    }
}

#[test]
fn clear_moves_blocks_and_floats_below_matching_floats() {
    let html = r#"
        <div id="c-clear">
            <div id="f-left"></div>
            <div id="f-right"></div>
            <div id="plain"></div>
            <div id="clear-left"></div>
            <div id="clear-right"></div>
            <div id="clear-both"></div>
        </div>
        <div id="c-margin">
            <div id="mf"></div>
            <div id="margined"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #c-clear, #c-margin { position: absolute; left: 0; top: 0; width: 300px; }
        #f-left { float: left; width: 80px; height: 50px; }
        #f-right { float: right; width: 80px; height: 80px; }
        #plain { height: 10px; }
        #clear-left { clear: left; height: 10px; }
        #clear-right { clear: right; height: 10px; }
        #clear-both { clear: both; height: 10px; }
        #mf { float: left; width: 80px; height: 50px; }
        #margined { clear: left; margin-top: 6px; height: 10px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, y) in [
        ("plain", 0.0),
        ("clear-left", 50.0),
        ("clear-right", 80.0),
        ("clear-both", 90.0),
    ] {
        let layout_box = layout_box(&compilation, id);
        approx(layout_box.border_box().y, y);
        approx(layout_box.content.y, y);
    }
    let margined = layout_box(&compilation, "margined");
    approx(margined.margin.top, 6.0);
    approx(margined.margin_box().y, 44.0);
    approx(margined.border_box().y, 50.0);
    approx(margined.content.y, 50.0);
    assert_clear(&compilation, "clear-left", Clear::Left);
    assert_clear(&compilation, "clear-right", Clear::Right);
    assert_clear(&compilation, "clear-both", Clear::Both);
    assert_float(&compilation, "f-left", Float::Left);
    assert_float(&compilation, "mf", Float::Left);
}

#[test]
fn floating_at_cursor_position_and_clear_on_none_are_layout_identical_to_default() {
    let compile_variant = |declaration: &str| {
        let markup = format!(
            r#"<div id="a" style="width:100px;height:20px;{declaration}"><span>aa bb</span></div>
               <div id="b" style="width:50px;height:10px;{declaration}"></div>"#
        );
        compile_html(&markup, "html, body { margin: 0; }")
    };
    let baseline = compile_variant("");
    let explicit = compile_variant("float: none; clear: none;");
    assert!(
        baseline.diagnostics.is_empty(),
        "{:?}",
        baseline.diagnostics.as_slice()
    );
    assert!(
        explicit.diagnostics.is_empty(),
        "{:?}",
        explicit.diagnostics.as_slice()
    );
    assert_eq!(layout_signature(&baseline), layout_signature(&explicit));
    for id in ["a", "b"] {
        assert_float(&baseline, id, Float::None);
        assert_clear(&baseline, id, Clear::None);
        assert_float(&explicit, id, Float::None);
        assert_clear(&explicit, id, Clear::None);
    }
}

#[test]
fn unsupported_float_and_clear_contexts_fall_back_with_diagnostics() {
    let html = r#"
        <div id="flex"><div id="flex-child"></div></div>
        <div id="grid"><div id="grid-child"></div></div>
        <div id="abs"></div>
        <div id="inline-host"><span id="inline-child">x</span></div>
        <div id="ib"></div>
        <img id="replaced" width="10" height="10">
        <table id="table"><tr id="row"><td id="cell">t</td></tr></table>
        <div id="flexfloat"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #flex { display: flex; width: 100px; }
        #flex-child { float: left; clear: both; width: 20px; height: 10px; }
        #grid { display: grid; width: 100px; grid-template-columns: 50px 50px; }
        #grid-child { float: right; clear: left; width: 20px; height: 10px; }
        #abs { position: absolute; left: 0; top: 0; float: left; clear: both; width: 20px; height: 10px; }
        #inline-child { float: left; clear: both; }
        #ib { display: inline-block; float: left; clear: both; width: 20px; height: 10px; }
        #replaced { float: left; clear: both; }
        #table { float: left; clear: both; }
        #flexfloat { display: flex; float: left; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "float and clear are supported properties: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (selector, property, value, reason) in [
        ("#flex-child", "float", "left", "inside a flex container is ignored"),
        ("#flex-child", "clear", "both", "inside a flex container is ignored"),
        ("#grid-child", "float", "right", "inside a grid container is ignored"),
        ("#grid-child", "clear", "left", "inside a grid container is ignored"),
        (
            "#abs",
            "float",
            "left",
            "on an out-of-flow (position: absolute/fixed) box is ignored",
        ),
        (
            "#abs",
            "clear",
            "both",
            "on an out-of-flow (position: absolute/fixed) box is ignored",
        ),
        (
            "#inline-child",
            "float",
            "left",
            "inside an inline formatting context is ignored",
        ),
        (
            "#inline-child",
            "clear",
            "both",
            "inside an inline formatting context is ignored",
        ),
        (
            "#ib",
            "float",
            "left",
            "inside an inline formatting context is ignored",
        ),
        (
            "#ib",
            "clear",
            "both",
            "inside an inline formatting context is ignored",
        ),
        (
            "#replaced",
            "float",
            "left",
            "on a table or replaced element is ignored",
        ),
        (
            "#replaced",
            "clear",
            "both",
            "on a table or replaced element is ignored",
        ),
        (
            "#table",
            "float",
            "left",
            "on a table or replaced element is ignored",
        ),
        (
            "#table",
            "clear",
            "both",
            "on a table or replaced element is ignored",
        ),
        (
            "#flexfloat",
            "float",
            "left",
            "on a flex or grid container outside the supported float subset is ignored",
        ),
    ] {
        let matching = layout_diagnostics_for(&compilation, selector);
        let expected_message = format!("{property}: {value} {reason}");
        let found = matching.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::LayoutFallback
                && diagnostic.message.contains(&expected_message)
        });
        assert!(
            found,
            "missing layout fallback {expected_message:?} for {selector}: {:?}",
            matching.iter().map(|d| (&d.code, &d.message)).collect::<Vec<_>>()
        );
    }
    for selector in [
        "#flex-child",
        "#grid-child",
        "#abs",
        "#inline-child",
        "#ib",
        "#replaced",
        "#table",
        "#flexfloat",
    ] {
        for diagnostic in layout_diagnostics_for(&compilation, selector) {
            assert!(
                matches!(
                    diagnostic.code,
                    DiagnosticCode::LayoutFallback | DiagnosticCode::UnsupportedElement
                ),
                "unexpected diagnostic: {diagnostic:?}"
            );
        }
    }
    // Skipped floats stay in normal flow instead of being shifted.
    let flex_child = layout_box(&compilation, "flex-child");
    let flex = layout_box(&compilation, "flex");
    approx(flex_child.content.y, flex.content.y);
    let abs = layout_box(&compilation, "abs");
    approx(abs.content.x, 0.0);
    approx(abs.content.y, 0.0);
}

#[test]
fn pathological_floats_are_bounded_and_fall_back_safely() {
    // Per-flow float limit: 70 floats in one flow, the first 64 place and the
    // remaining six fall back to normal flow.
    let mut many_html = String::from("<div id=\"many\">");
    for index in 0..70 {
        many_html.push_str(&format!(
            "<div id=\"m{index}\" style=\"float:left;width:20px;height:10px\"></div>"
        ));
    }
    many_html.push_str("</div>");
    let many_css = "html, body { margin: 0; } #many { position: absolute; left: 0; top: 0; width: 300px; }";
    let many = compile_html(&many_html, many_css);
    let limit_warnings: Vec<_> = many
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == DiagnosticCode::LayoutFallback
                && diagnostic
                    .message
                    .contains("reached the per-flow float limit; laid out in normal flow")
        })
        .collect();
    assert_eq!(
        limit_warnings.len(),
        6,
        "expected six per-flow limit fallbacks: {:?}",
        many.diagnostics.as_slice()
    );
    for index in 0..70 {
        let layout_box = layout_box(&many, &format!("m{index}"));
        let border = layout_box.border_box();
        assert!(
            border.x.is_finite()
                && border.y.is_finite()
                && border.width.is_finite()
                && border.height.is_finite(),
            "m{index} must stay finite: {border:?}"
        );
    }
    for index in 0..64 {
        let layout_box = layout_box(&many, &format!("m{index}"));
        let border = layout_box.border_box();
        assert!(
            border.x >= -0.05 && border.x + border.width <= 300.05,
            "m{index} must be placed inside the container: {border:?}"
        );
    }

    // Excessive float extent: falls back to normal flow without registering an
    // active float and reports the guard diagnostic.
    let huge_html = r#"
        <div id="huge-wrap">
            <div id="huge"></div>
            <div id="after"></div>
        </div>
    "#;
    let huge_css = r#"
        html, body { margin: 0; }
        #huge-wrap { position: absolute; left: 0; top: 0; width: 300px; }
        #huge { float: left; width: 10px; height: 2000000px; }
        #after { float: left; width: 40px; height: 20px; }
    "#;
    let huge = compile_html(huge_html, huge_css);
    let huge_diagnostics = layout_diagnostics_for(&huge, "#huge");
    assert_eq!(huge_diagnostics.len(), 1, "{huge_diagnostics:?}");
    assert_eq!(huge_diagnostics[0].code, DiagnosticCode::LayoutFallback);
    assert!(
        huge_diagnostics[0].message.contains("excessive size"),
        "{:?}",
        huge_diagnostics[0].message
    );
    let huge_box = layout_box(&huge, "huge");
    let huge_border = huge_box.border_box();
    assert!(
        huge_border.x.is_finite()
            && huge_border.y.is_finite()
            && huge_border.width.is_finite()
            && huge_border.height.is_finite(),
        "huge fallback must stay finite: {huge_border:?}"
    );
    approx(huge_border.height, 2_000_000.0);
    let after = layout_box(&huge, "after");
    assert!(
        after.border_box().x.is_finite()
            && after.border_box().y.is_finite()
            && after.border_box().width.is_finite()
            && after.border_box().height.is_finite(),
        "following float must stay finite after fallback"
    );

    // Active-float limit across nested flows: five nested blocks each place 60
    // floats while enclosing flows stay active; after 256 active floats the
    // remaining floats fall back to normal flow.
    let mut nested_html = String::new();
    for level in 0..5 {
        nested_html.push_str(&format!("<div id=\"n{level}\" class=\"n\">"));
        for index in 0..60 {
            nested_html.push_str(&format!(
                "<div class=\"f\" style=\"float:left;width:1px;height:1px\"></div>"
            ));
            let _ = index;
        }
    }
    for _ in 0..5 {
        nested_html.push_str("</div>");
    }
    let nested_css = "html, body { margin: 0; } .n { width: 300px; }";
    let nested = compile_html(&nested_html, nested_css);
    let active_warnings: Vec<_> = nested
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.code == DiagnosticCode::LayoutFallback
                && diagnostic.message.contains("active float limit")
        })
        .collect();
    assert!(
        !active_warnings.is_empty(),
        "expected active-float limit fallbacks: {:?}",
        nested.diagnostics.as_slice()
    );
    for (_, layout_box) in nested.layout.iter() {
        let border = layout_box.border_box();
        assert!(
            border.x.is_finite()
                && border.y.is_finite()
                && border.width.is_finite()
                && border.height.is_finite(),
            "nested fallback layout must stay finite: {border:?}"
        );
    }
}
