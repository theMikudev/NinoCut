//! M40 CSS z-index v1: non-inherited auto/integer parsing, strict integer
//! diagnostics and fallback, cascade/specificity/!important/var()/forced
//! states, computed serde compatibility, layout geometry/order identity, and
//! default-value behavior.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size, ValueContext,
    ValueErrorKind, ZIndex,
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

fn parse_z_index(input: &str, context: ValueContext) -> ZIndex {
    match parse_declared_value(PropertyId::ZIndex, input, context) {
        Ok(PropertyValue::ZIndex(value)) => value,
        Ok(other) => panic!("expected z-index for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid z-index {input:?}, got {error}"),
    }
}

fn assert_z_index(compilation: &Compilation, id: &str, expected: ZIndex) {
    let actual = style(compilation, id).z_index;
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
fn z_index_parses_auto_and_integers_and_reports_typed_diagnostics() {
    assert!(is_supported_property("z-index"));
    assert_eq!(
        PropertyId::from_name("z-index"),
        Some(PropertyId::ZIndex)
    );
    assert_eq!(PropertyId::ZIndex.as_str(), "z-index");
    assert_eq!(ZIndex::default(), ZIndex::Auto);
    assert!(ZIndex::Auto.is_auto());
    assert_eq!(ZIndex::Auto.integer(), None);
    assert!(!ZIndex::Integer(-3).is_auto());
    assert_eq!(ZIndex::Integer(-3).integer(), Some(-3));

    let default = ValueContext::default();
    for (input, expected) in [
        ("auto", ZIndex::Auto),
        ("AUTO", ZIndex::Auto),
        ("Auto", ZIndex::Auto),
        ("  auto  ", ZIndex::Auto),
        ("0", ZIndex::Integer(0)),
        ("+7", ZIndex::Integer(7)),
        ("-1", ZIndex::Integer(-1)),
        ("2147483647", ZIndex::Integer(i32::MAX)),
        ("-2147483648", ZIndex::Integer(i32::MIN)),
    ] {
        assert_eq!(parse_z_index(input, default), expected, "{input:?}");
    }

    for input in [
        "",
        "   ",
        "1.0",
        "1.5",
        "1e2",
        "12px",
        "50%",
        "auto 2",
        "1 2",
        "foo",
        "2147483648",
        "-2147483649",
        "auto !important",
    ] {
        let error = parse_declared_value(PropertyId::ZIndex, input, default)
            .expect_err(&format!("expected invalid z-index {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "z-index", "{input:?}");
    }

    for input in ["1.0", "1.5", "1e2", "2147483648", "-2147483649"] {
        let error = parse_declared_value(PropertyId::ZIndex, input, default)
            .expect_err(&format!("expected invalid integer z-index {input:?}"));
        assert!(
            error
                .message
                .contains("requires a signed integer within the i32 range"),
            "{input:?}: {:?}",
            error.message
        );
    }
    for input in ["12px", "50%"] {
        let error = parse_declared_value(PropertyId::ZIndex, input, default)
            .expect_err(&format!("expected invalid unit z-index {input:?}"));
        assert!(
            error.message.contains("does not accept percentages or units"),
            "{input:?}: {:?}",
            error.message
        );
    }

    for (input, message_part) in [
        ("inherit", "outside the supported subset"),
        ("initial", "outside the supported subset"),
        ("unset", "outside the supported subset"),
        ("revert", "outside the supported subset"),
        ("revert-layer", "outside the supported subset"),
        ("calc(1)", "z-index: calc() is outside the supported subset"),
        ("min(1, 2)", "outside the supported subset"),
        ("var(--z)", "outside the supported subset"),
    ] {
        let error = parse_declared_value(PropertyId::ZIndex, input, default)
            .expect_err(&format!("expected unsupported z-index {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "z-index", "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn z_index_diagnostics_are_typed_and_fall_back_to_prior_values() {
    let invalid_cases = [
        (
            "invalid-float",
            "1.5",
            "z-index requires a signed integer within the i32 range",
        ),
        (
            "invalid-unit",
            "12px",
            "z-index does not accept percentages or units",
        ),
        (
            "invalid-percent",
            "50%",
            "z-index does not accept percentages or units",
        ),
        (
            "invalid-multi",
            "auto 2",
            "expected a z-index value",
        ),
        (
            "invalid-unknown",
            "foo",
            "expected auto or a signed integer for z-index",
        ),
        (
            "invalid-overflow",
            "2147483648",
            "z-index requires a signed integer within the i32 range",
        ),
    ];
    let unsupported_cases = [
        (
            "unsupported-inherit",
            "inherit",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-initial",
            "initial",
            "outside the supported subset",
        ),
        (
            "unsupported-unset",
            "unset",
            "outside the supported subset",
        ),
        (
            "unsupported-revert",
            "revert",
            "outside the supported subset",
        ),
        (
            "unsupported-revert-layer",
            "revert-layer",
            "outside the supported subset",
        ),
        (
            "unsupported-calc",
            "calc(1)",
            "z-index: calc() is outside the supported subset",
        ),
        (
            "unsupported-min",
            "min(1, 2)",
            "outside the supported subset",
        ),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"z-index: 4; z-index: 1.5\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!("#{id} {{ z-index: 7; z-index: {value}; }}\n"));
    }
    css.push_str(
        "#fallthrough { z-index: 3; z-index: calc(1); z-index: auto; }\n",
    );
    markup.push_str("<div id=\"fallthrough\"></div>\n");
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "z-index must be recognized as supported: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message_part) in invalid_cases {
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
        assert_z_index(&compilation, id, ZIndex::Integer(7));
    }
    for (id, _, message_part) in unsupported_cases {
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
        assert_z_index(&compilation, id, ZIndex::Integer(7));
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline
            .message
            .contains("z-index requires a signed integer within the i32 range"),
        "{inline:?}"
    );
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
    assert_z_index(&compilation, "inline-bad", ZIndex::Integer(4));

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_z_index(&compilation, "fallthrough", ZIndex::Auto);
}

#[test]
fn z_index_cascades_is_not_inherited_and_uses_forced_states() {
    let html = r#"
        <div id="root"></div>
        <div id="parent">
            <div id="child"><div id="grand"></div></div>
        </div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="important-late"></div>
        <div id="specificity"></div>
        <div id="var-value"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="z-index: 10"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { position: relative; z-index: 7; }
        #child { position: absolute; }
        #duplicate { z-index: 4; z-index: -2; }
        #important { z-index: 5 !important; }
        #important { z-index: 7; }
        #important-late { z-index: 2; }
        #important-late { z-index: -6 !important; }
        #specificity { z-index: 8; }
        div#specificity { z-index: -3; }
        #var-value { --z: 6; z-index: var(--z); }
        #var-fallback { z-index: var(--missing, -4); }
        #inline { z-index: 2; }
        #state { z-index: 1; }
        #state:hover { z-index: -1; }
        #state:focus { z-index: 2; }
        #state:active { z-index: 3; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_eq!(ComputedStyle::initial().z_index, ZIndex::Auto);
    assert_eq!(ComputedStyle::default().z_index, ZIndex::Auto);
    assert_z_index(&compilation, "root", ZIndex::Auto);
    assert_z_index(&compilation, "parent", ZIndex::Integer(7));
    assert_z_index(&compilation, "child", ZIndex::Auto);
    assert_z_index(&compilation, "grand", ZIndex::Auto);
    assert_z_index(&compilation, "duplicate", ZIndex::Integer(-2));
    assert_z_index(&compilation, "important", ZIndex::Integer(5));
    assert_z_index(&compilation, "important-late", ZIndex::Integer(-6));
    assert_z_index(&compilation, "specificity", ZIndex::Integer(-3));
    assert_z_index(&compilation, "var-value", ZIndex::Integer(6));
    assert_z_index(&compilation, "var-fallback", ZIndex::Integer(-4));
    assert_z_index(&compilation, "inline", ZIndex::Integer(10));
    assert_z_index(&compilation, "state", ZIndex::Integer(1));
    assert_z_index(&compilation, "state-child", ZIndex::Auto);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.z_index, ZIndex::Auto);

    for (state, expected) in [
        (InteractionState::Hover, ZIndex::Integer(-1)),
        (InteractionState::Focus, ZIndex::Integer(2)),
        (InteractionState::Active, ZIndex::Integer(3)),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_z_index(&forced_compilation, "state", expected);
        assert_z_index(&forced_compilation, "state-child", ZIndex::Auto);
    }
}

#[test]
fn z_index_default_and_auto_keep_layout_and_serde_compatible() {
    let html = r#"
        <div id="flow">
            <span id="flow-text">Layout text</span>
        </div>
        <div id="after"></div>
        <div id="abs-parent">
            <div id="abs"></div>
        </div>
    "#;
    let base_css = r#"
        html, body { margin: 0; }
        #flow { width: 200px; height: 60px; padding: 5px; border: 3px solid #000000; font-family: 'Noto Sans'; font-size: 16px; }
        #flow-text { font-size: 16px; }
        #after { width: 200px; height: 30px; }
        #abs-parent { position: relative; width: 200px; height: 80px; }
        #abs { position: absolute; left: 10px; top: 12px; width: 50px; height: 20px; background-position: left 0px top 0px; }
    "#;
    let base = compile_html(html, base_css);
    let auto = compile_html(
        html,
        &format!(
            "{base_css}\n#flow, #after, #abs-parent, #abs {{ z-index: auto; }}\n"
        ),
    );
    let integers = compile_html(
        html,
        &format!(
            "{base_css}\n#flow {{ z-index: 99; }}\n#abs-parent {{ z-index: 5; }}\n#abs {{ z-index: -4; }}\n"
        ),
    );
    for compilation in [&base, &auto, &integers] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
    }

    assert_eq!(
        layout_signature(&base),
        layout_signature(&auto),
        "z-index: auto must not change layout geometry or box order"
    );
    assert_eq!(
        layout_signature(&base),
        layout_signature(&integers),
        "z-index integers must not change layout geometry or box order"
    );
    assert_z_index(&base, "abs", ZIndex::Auto);
    assert_z_index(&auto, "abs", ZIndex::Auto);
    assert_z_index(&integers, "flow", ZIndex::Integer(99));
    assert_z_index(&integers, "abs-parent", ZIndex::Integer(5));
    assert_z_index(&integers, "abs", ZIndex::Integer(-4));

    let abs_parent_children: Vec<Option<&str>> = layout_box(&integers, "abs-parent")
        .children
        .iter()
        .filter_map(|child| compilation_box(&integers, *child))
        .map(|layout_box| layout_box.scene_id.as_ref().map(|id| id.as_str()))
        .collect();
    assert!(
        abs_parent_children.contains(&Some("html:abs")),
        "absolute child box must stay under its parent: {abs_parent_children:?}"
    );

    assert_eq!(
        serde_json::to_string(&ZIndex::Auto).expect("auto json"),
        "\"auto\""
    );
    for value in [
        ZIndex::Auto,
        ZIndex::Integer(-7),
        ZIndex::Integer(0),
        ZIndex::Integer(i32::MIN),
        ZIndex::Integer(i32::MAX),
    ] {
        let json = serde_json::to_string(&value).expect("serialize z-index");
        let roundtrip: ZIndex = serde_json::from_str(&json).expect("deserialize z-index");
        assert_eq!(roundtrip, value, "{json}");
    }
    let styled = style(&integers, "abs").clone();
    let roundtrip: ComputedStyle =
        serde_json::from_value(serde_json::to_value(&styled).expect("style json"))
            .expect("roundtrip style");
    assert_eq!(roundtrip.z_index, ZIndex::Integer(-4));

    let initial_value =
        serde_json::to_value(ComputedStyle::initial()).expect("initial style json");
    assert_eq!(
        initial_value.get("z_index"),
        Some(&serde_json::json!("auto")),
        "serialized default ComputedStyle must include z_index: {initial_value}"
    );

    let mut legacy = serde_json::to_value(&styled).expect("styled style json");
    let legacy_object = legacy.as_object_mut().expect("style object");
    assert_eq!(
        legacy_object.get("z_index"),
        Some(&serde_json::json!({ "integer": -4 })),
        "serialized styled ComputedStyle must include z_index: {legacy}"
    );
    assert!(
        legacy_object.remove("z_index").is_some(),
        "serialized styled ComputedStyle must include z_index"
    );
    let legacy_style: ComputedStyle =
        serde_json::from_value(legacy).expect("deserialize legacy style without z_index");
    assert_eq!(legacy_style.z_index, ZIndex::Auto);
}

fn compilation_box(compilation: &Compilation, box_id: BoxId) -> Option<&LayoutBox> {
    compilation.layout.get(box_id)
}
