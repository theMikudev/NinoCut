//! M40 CSS grid item alignment v1: parsing, defaults, serde, shorthands,
//! typed diagnostics and fallback, cascade/inheritance/!important/var()/forced
//! states, default stretch pixel identity, stretch vs flex-start/flex-end/
//! center on both axes with definite and auto sizes and margin boxes,
//! fit-content wrapping, spans, nested grids/flex, order/dense/column flow,
//! explicit/implicit tracks, content alignment interaction, descendants, and
//! non-grid/out-of-flow no-ops.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, AlignItems,
    AlignSelf, BoxId, BoxKind, Compilation, CompileOptions, ComputedStyle, Diagnostic,
    DiagnosticCode, ForcedStates, InteractionState, JustifyItems, JustifySelf, LayoutBox, NodeId,
    PropertyId, PropertyValue, Size, ValueContext, ValueErrorKind,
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

fn assert_near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 0.05,
        "{label}: expected {expected}, got {actual}"
    );
}

fn assert_position(compilation: &Compilation, id: &str, x: f32, y: f32) {
    let content = layout_box(compilation, id).content;
    assert!(
        (content.x - x).abs() < 0.05 && (content.y - y).abs() < 0.05,
        "html:{id}: expected content position ({x}, {y}), got {:?}",
        content
    );
}

fn assert_size(compilation: &Compilation, id: &str, width: f32, height: f32) {
    let content = layout_box(compilation, id).content;
    assert!(
        (content.width - width).abs() < 0.05 && (content.height - height).abs() < 0.05,
        "html:{id}: expected content size ({width}, {height}), got {:?}",
        content
    );
}

fn assert_margin_box(
    compilation: &Compilation,
    id: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let margin_box = layout_box(compilation, id).margin_box();
    assert!(
        (margin_box.x - x).abs() < 0.05
            && (margin_box.y - y).abs() < 0.05
            && (margin_box.width - width).abs() < 0.05
            && (margin_box.height - height).abs() < 0.05,
        "html:{id}: expected margin box ({x}, {y}, {width}, {height}), got {margin_box:?}"
    );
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
            format!(
                "{label}|{kind}|content={:?}|fragments={:?}",
                layout_box.content, layout_box.fragments
            )
        })
        .collect()
}

fn assert_justify_items(compilation: &Compilation, id: &str, expected: JustifyItems) {
    assert_eq!(
        style(compilation, id).justify_items,
        expected,
        "html:{id} justify-items"
    );
}

fn assert_justify_self(compilation: &Compilation, id: &str, expected: JustifySelf) {
    assert_eq!(
        style(compilation, id).justify_self,
        expected,
        "html:{id} justify-self"
    );
}

fn assert_align_items(compilation: &Compilation, id: &str, expected: AlignItems) {
    assert_eq!(
        style(compilation, id).align_items,
        expected,
        "html:{id} align-items"
    );
}

fn assert_align_self(compilation: &Compilation, id: &str, expected: AlignSelf) {
    assert_eq!(
        style(compilation, id).align_self,
        expected,
        "html:{id} align-self"
    );
}

fn text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a ninocut_html::TextRun {
    let parent = layout_box(compilation, id);
    let child = *parent.children.first().expect("text child");
    compilation
        .layout
        .get(child)
        .and_then(|layout_box| layout_box.text.as_ref())
        .expect("text run")
}

#[test]
fn grid_item_align_parses_keywords_defaults_serde_and_place_shorthands() {
    for (name, id) in [
        ("justify-items", PropertyId::JustifyItems),
        ("justify-self", PropertyId::JustifySelf),
        ("align-items", PropertyId::AlignItems),
        ("align-self", PropertyId::AlignSelf),
    ] {
        assert!(is_supported_property(name), "{name}");
        assert_eq!(PropertyId::from_name(name), Some(id), "{name}");
        assert_eq!(id.as_str(), name);
    }
    for name in ["place-items", "place-self"] {
        assert!(is_supported_property(name), "{name}");
    }
    assert_eq!(
        ComputedStyle::default().justify_items,
        JustifyItems::Stretch
    );
    assert_eq!(ComputedStyle::default().justify_self, JustifySelf::Auto);
    assert_eq!(ComputedStyle::initial().justify_items, JustifyItems::Stretch);
    assert_eq!(ComputedStyle::initial().justify_self, JustifySelf::Auto);
    assert_eq!(ComputedStyle::default().align_items, AlignItems::Stretch);
    assert_eq!(ComputedStyle::default().align_self, AlignSelf::Auto);

    assert_eq!(
        serde_json::to_value(JustifyItems::FlexStart).expect("justify-items serde"),
        serde_json::json!("flex-start")
    );
    assert_eq!(
        serde_json::to_value(JustifyItems::Stretch).expect("justify-items stretch serde"),
        serde_json::json!("stretch")
    );
    assert_eq!(
        serde_json::to_value(JustifySelf::Auto).expect("justify-self serde"),
        serde_json::json!("auto")
    );
    assert_eq!(
        serde_json::to_value(JustifySelf::Center).expect("justify-self center serde"),
        serde_json::json!("center")
    );
    assert_eq!(
        serde_json::to_value(AlignItems::FlexEnd).expect("align-items serde"),
        serde_json::json!("flex-end")
    );
    assert_eq!(
        serde_json::to_value(AlignSelf::Stretch).expect("align-self serde"),
        serde_json::json!("stretch")
    );

    let context = ValueContext::default();
    for (input, expected) in [
        ("normal", AlignItems::Stretch),
        ("NORMAL", AlignItems::Stretch),
        ("stretch", AlignItems::Stretch),
        ("flex-start", AlignItems::FlexStart),
        ("start", AlignItems::FlexStart),
        ("flex-end", AlignItems::FlexEnd),
        ("end", AlignItems::FlexEnd),
        ("center", AlignItems::Center),
    ] {
        match parse_declared_value(PropertyId::AlignItems, input, context) {
            Ok(PropertyValue::AlignItems(value)) => {
                assert_eq!(value, expected, "align-items {input:?}");
            }
            other => panic!("unexpected align-items parse for {input:?}: {other:?}"),
        }
    }
    for (input, expected) in [
        ("auto", AlignSelf::Auto),
        ("AUTO", AlignSelf::Auto),
        ("normal", AlignSelf::Stretch),
        ("stretch", AlignSelf::Stretch),
        ("flex-start", AlignSelf::FlexStart),
        ("start", AlignSelf::FlexStart),
        ("flex-end", AlignSelf::FlexEnd),
        ("end", AlignSelf::FlexEnd),
        ("center", AlignSelf::Center),
    ] {
        match parse_declared_value(PropertyId::AlignSelf, input, context) {
            Ok(PropertyValue::AlignSelf(value)) => {
                assert_eq!(value, expected, "align-self {input:?}");
            }
            other => panic!("unexpected align-self parse for {input:?}: {other:?}"),
        }
    }
    for (input, expected) in [
        ("normal", JustifyItems::Stretch),
        ("stretch", JustifyItems::Stretch),
        ("flex-start", JustifyItems::FlexStart),
        ("start", JustifyItems::FlexStart),
        ("left", JustifyItems::FlexStart),
        ("LEFT", JustifyItems::FlexStart),
        ("flex-end", JustifyItems::FlexEnd),
        ("end", JustifyItems::FlexEnd),
        ("right", JustifyItems::FlexEnd),
        ("center", JustifyItems::Center),
        ("CENTER", JustifyItems::Center),
    ] {
        match parse_declared_value(PropertyId::JustifyItems, input, context) {
            Ok(PropertyValue::JustifyItems(value)) => {
                assert_eq!(value, expected, "justify-items {input:?}");
            }
            other => panic!("unexpected justify-items parse for {input:?}: {other:?}"),
        }
    }
    for (input, expected) in [
        ("auto", JustifySelf::Auto),
        ("AUTO", JustifySelf::Auto),
        ("normal", JustifySelf::Stretch),
        ("stretch", JustifySelf::Stretch),
        ("flex-start", JustifySelf::FlexStart),
        ("start", JustifySelf::FlexStart),
        ("left", JustifySelf::FlexStart),
        ("flex-end", JustifySelf::FlexEnd),
        ("end", JustifySelf::FlexEnd),
        ("right", JustifySelf::FlexEnd),
        ("center", JustifySelf::Center),
    ] {
        match parse_declared_value(PropertyId::JustifySelf, input, context) {
            Ok(PropertyValue::JustifySelf(value)) => {
                assert_eq!(value, expected, "justify-self {input:?}");
            }
            other => panic!("unexpected justify-self parse for {input:?}: {other:?}"),
        }
    }

    let invalid_cases = [
        (
            PropertyId::AlignItems,
            vec!["", "   ", "start end", "10px", "calc(1px + 2px)", "start,end"],
            "expected an align-items keyword",
        ),
        (
            PropertyId::AlignSelf,
            vec!["", "   ", "start end", "10px", "calc(1px + 2px)", "start,end"],
            "expected an align-self keyword",
        ),
        (
            PropertyId::JustifyItems,
            vec!["", "   ", "start end", "10px", "calc(1px + 2px)", "start,end"],
            "expected a justify-items keyword",
        ),
        (
            PropertyId::JustifySelf,
            vec!["", "   ", "start end", "10px", "calc(1px + 2px)", "start,end"],
            "expected a justify-self keyword",
        ),
    ];
    for (property, inputs, message_part) in invalid_cases {
        for input in inputs {
            let error = parse_declared_value(property, input, context)
                .expect_err(&format!("expected invalid {property:?} {input:?}"));
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
            assert_eq!(error.property, property.as_str());
            assert!(
                error.message.contains(message_part),
                "expected message containing {message_part:?}, got {:?}",
                error.message
            );
        }
    }

    let unsupported_cases = [
        (
            PropertyId::AlignItems,
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "left", "right", "auto", "baseline", "foo"],
        ),
        (
            PropertyId::AlignSelf,
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "left", "right", "baseline", "foo"],
        ),
        (
            PropertyId::JustifyItems,
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "auto", "baseline", "foo"],
        ),
        (
            PropertyId::JustifySelf,
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "baseline", "foo", "self-start"],
        ),
    ];
    for (property, inputs) in unsupported_cases {
        for input in inputs {
            let error = parse_declared_value(property, input, context)
                .expect_err(&format!("expected unsupported {property:?} {input:?}"));
            assert_eq!(
                error.kind,
                ValueErrorKind::Unsupported,
                "{input:?}: {error}"
            );
            assert_eq!(error.property, property.as_str());
            assert!(
                error.message.contains(property.as_str()) && error.message.contains(input),
                "expected property and keyword in {:?}",
                error.message
            );
        }
    }

    let html = r#"
        <div id="one"></div>
        <div id="two"></div>
        <div id="three"></div>
        <div id="left-second"></div>
        <div id="self-one"></div>
        <div id="self-two"></div>
        <div id="self-normal"></div>
        <div id="self-left"></div>
        <div id="case"></div>
        <div id="inline" style="place-items: start end; place-self: center right"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #one { place-items: center; }
        #two { place-items: flex-end start; }
        #three { place-items: stretch right; }
        #left-second { place-items: start left; }
        #self-one { place-self: auto; }
        #self-two { place-self: end center; }
        #self-normal { place-self: normal; }
        #self-left { place-self: center right; }
        #case { place-items: CENTER START; place-self: FLEX-END LEFT; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected shorthand diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(!compilation.diagnostics.contains_code(DiagnosticCode::UnsupportedProperty));
    assert_align_items(&compilation, "one", AlignItems::Center);
    assert_justify_items(&compilation, "one", JustifyItems::Center);
    assert_align_items(&compilation, "two", AlignItems::FlexEnd);
    assert_justify_items(&compilation, "two", JustifyItems::FlexStart);
    assert_align_items(&compilation, "three", AlignItems::Stretch);
    assert_justify_items(&compilation, "three", JustifyItems::FlexEnd);
    assert_align_items(&compilation, "left-second", AlignItems::FlexStart);
    assert_justify_items(&compilation, "left-second", JustifyItems::FlexStart);
    assert_align_self(&compilation, "self-one", AlignSelf::Auto);
    assert_justify_self(&compilation, "self-one", JustifySelf::Auto);
    assert_align_self(&compilation, "self-two", AlignSelf::FlexEnd);
    assert_justify_self(&compilation, "self-two", JustifySelf::Center);
    assert_align_self(&compilation, "self-normal", AlignSelf::Stretch);
    assert_justify_self(&compilation, "self-normal", JustifySelf::Stretch);
    assert_align_self(&compilation, "self-left", AlignSelf::Center);
    assert_justify_self(&compilation, "self-left", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "case", AlignItems::Center);
    assert_justify_items(&compilation, "case", JustifyItems::FlexStart);
    assert_align_self(&compilation, "case", AlignSelf::FlexEnd);
    assert_justify_self(&compilation, "case", JustifySelf::FlexStart);
    assert_align_items(&compilation, "inline", AlignItems::FlexStart);
    assert_justify_items(&compilation, "inline", JustifyItems::FlexEnd);
    assert_align_self(&compilation, "inline", AlignSelf::Center);
    assert_justify_self(&compilation, "inline", JustifySelf::FlexEnd);

    let legacy = compile_html(
        r#"<div id="legacy"></div>"#,
        "html, body { margin: 0; } #legacy { background-position: left 0px top 0px; justify-items: center; justify-self: flex-end; }",
    );
    let mut serialized =
        serde_json::to_value(style(&legacy, "legacy")).expect("serialize styled style");
    let object = serialized.as_object_mut().expect("style object");
    assert!(object.remove("justify_items").is_some());
    assert!(object.remove("justify_self").is_some());
    let restored: ComputedStyle =
        serde_json::from_value(serialized).expect("deserialize legacy style");
    assert_eq!(restored.justify_items, JustifyItems::Stretch);
    assert_eq!(restored.justify_self, JustifySelf::Auto);

    let parent = style(&legacy, "legacy");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.justify_items, JustifyItems::Stretch);
    assert_eq!(inherited.justify_self, JustifySelf::Auto);
    assert_eq!(inherited.align_items, AlignItems::Stretch);
    assert_eq!(inherited.align_self, AlignSelf::Auto);
}

#[test]
fn grid_item_align_cascade_is_not_inherited_and_uses_forced_states() {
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
        <div id="inline" style="justify-items: center; justify-self: flex-end; align-items: center; align-self: flex-end"></div>
        <div id="sh-override"></div>
        <div id="sh-later"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { justify-items: flex-end; justify-self: center; align-items: center; align-self: flex-end; }
        #duplicate { justify-items: center; justify-items: flex-end; justify-self: center; justify-self: flex-start; align-items: center; align-items: flex-end; align-self: center; align-self: flex-start; }
        #important { justify-items: flex-start; }
        #important { justify-items: center !important; justify-self: flex-end !important; align-items: center !important; align-self: flex-end !important; }
        #important { justify-items: flex-end; justify-self: flex-start; align-items: flex-end; align-self: flex-start; }
        #important-late { justify-items: flex-end; justify-self: flex-start; align-items: flex-end; align-self: flex-start; }
        #important-late { align-items: center !important; justify-self: flex-start !important; }
        #specificity { justify-items: flex-end; justify-self: center; align-items: flex-end; align-self: center; }
        div#specificity { justify-items: center; justify-self: flex-start; align-items: center; align-self: flex-end; }
        #var-value { --ji: center; --js: flex-end; --ai: flex-end; --as: center; justify-items: var(--ji); justify-self: var(--js); align-items: var(--ai); align-self: var(--as); }
        #var-fallback { justify-items: var(--missing, center); justify-self: var(--missing, flex-start); align-items: var(--missing, center); align-self: var(--missing, flex-end); }
        #inline { justify-items: flex-end; justify-self: center; align-items: flex-end; align-self: center; }
        #sh-override { place-items: center; align-items: flex-end; justify-items: flex-start; place-self: flex-start center; align-self: center; justify-self: flex-end; }
        #sh-later { align-items: flex-end; justify-items: flex-start; align-self: flex-end; justify-self: flex-start; place-items: center flex-end; place-self: flex-start center; }
        #state { justify-items: flex-start; justify-self: auto; align-items: flex-start; align-self: auto; }
        #state:hover { justify-items: center; justify-self: flex-end; align-items: center; align-self: flex-end; }
        #state:focus { justify-items: flex-end; justify-self: center; align-items: flex-end; align-self: center; }
        #state:active { justify-items: stretch; justify-self: stretch; align-items: stretch; align-self: stretch; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(!compilation.diagnostics.contains_code(DiagnosticCode::UnsupportedProperty));

    assert_justify_items(&compilation, "root", JustifyItems::Stretch);
    assert_justify_self(&compilation, "root", JustifySelf::Auto);
    assert_align_items(&compilation, "root", AlignItems::Stretch);
    assert_align_self(&compilation, "root", AlignSelf::Auto);
    assert_justify_items(&compilation, "parent", JustifyItems::FlexEnd);
    assert_justify_self(&compilation, "parent", JustifySelf::Center);
    assert_align_items(&compilation, "parent", AlignItems::Center);
    assert_align_self(&compilation, "parent", AlignSelf::FlexEnd);
    for id in ["child", "grand", "state-child"] {
        assert_justify_items(&compilation, id, JustifyItems::Stretch);
        assert_justify_self(&compilation, id, JustifySelf::Auto);
        assert_align_items(&compilation, id, AlignItems::Stretch);
        assert_align_self(&compilation, id, AlignSelf::Auto);
    }
    assert_justify_items(&compilation, "duplicate", JustifyItems::FlexEnd);
    assert_justify_self(&compilation, "duplicate", JustifySelf::FlexStart);
    assert_align_items(&compilation, "duplicate", AlignItems::FlexEnd);
    assert_align_self(&compilation, "duplicate", AlignSelf::FlexStart);
    assert_justify_items(&compilation, "important", JustifyItems::Center);
    assert_justify_self(&compilation, "important", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "important", AlignItems::Center);
    assert_align_self(&compilation, "important", AlignSelf::FlexEnd);
    assert_justify_items(&compilation, "important-late", JustifyItems::FlexEnd);
    assert_justify_self(&compilation, "important-late", JustifySelf::FlexStart);
    assert_align_items(&compilation, "important-late", AlignItems::Center);
    assert_align_self(&compilation, "important-late", AlignSelf::FlexStart);
    assert_justify_items(&compilation, "specificity", JustifyItems::Center);
    assert_justify_self(&compilation, "specificity", JustifySelf::FlexStart);
    assert_align_items(&compilation, "specificity", AlignItems::Center);
    assert_align_self(&compilation, "specificity", AlignSelf::FlexEnd);
    assert_justify_items(&compilation, "var-value", JustifyItems::Center);
    assert_justify_self(&compilation, "var-value", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "var-value", AlignItems::FlexEnd);
    assert_align_self(&compilation, "var-value", AlignSelf::Center);
    assert_justify_items(&compilation, "var-fallback", JustifyItems::Center);
    assert_justify_self(&compilation, "var-fallback", JustifySelf::FlexStart);
    assert_align_items(&compilation, "var-fallback", AlignItems::Center);
    assert_align_self(&compilation, "var-fallback", AlignSelf::FlexEnd);
    assert_justify_items(&compilation, "inline", JustifyItems::Center);
    assert_justify_self(&compilation, "inline", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "inline", AlignItems::Center);
    assert_align_self(&compilation, "inline", AlignSelf::FlexEnd);
    assert_align_items(&compilation, "sh-override", AlignItems::FlexEnd);
    assert_justify_items(&compilation, "sh-override", JustifyItems::FlexStart);
    assert_align_self(&compilation, "sh-override", AlignSelf::Center);
    assert_justify_self(&compilation, "sh-override", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "sh-later", AlignItems::Center);
    assert_justify_items(&compilation, "sh-later", JustifyItems::FlexEnd);
    assert_align_self(&compilation, "sh-later", AlignSelf::FlexStart);
    assert_justify_self(&compilation, "sh-later", JustifySelf::Center);
    assert_justify_items(&compilation, "state", JustifyItems::FlexStart);
    assert_justify_self(&compilation, "state", JustifySelf::Auto);
    assert_align_items(&compilation, "state", AlignItems::FlexStart);
    assert_align_self(&compilation, "state", AlignSelf::Auto);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.justify_items, JustifyItems::Stretch);
    assert_eq!(inherited.justify_self, JustifySelf::Auto);
    assert_eq!(inherited.align_items, AlignItems::Stretch);
    assert_eq!(inherited.align_self, AlignSelf::Auto);

    for (state, justify_items, justify_self, align_items, align_self) in [
        (
            InteractionState::Hover,
            JustifyItems::Center,
            JustifySelf::FlexEnd,
            AlignItems::Center,
            AlignSelf::FlexEnd,
        ),
        (
            InteractionState::Focus,
            JustifyItems::FlexEnd,
            JustifySelf::Center,
            AlignItems::FlexEnd,
            AlignSelf::Center,
        ),
        (
            InteractionState::Active,
            JustifyItems::Stretch,
            JustifySelf::Stretch,
            AlignItems::Stretch,
            AlignSelf::Stretch,
        ),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_justify_items(&forced_compilation, "state", justify_items);
        assert_justify_self(&forced_compilation, "state", justify_self);
        assert_align_items(&forced_compilation, "state", align_items);
        assert_align_self(&forced_compilation, "state", align_self);
        assert_justify_items(&forced_compilation, "state-child", JustifyItems::Stretch);
        assert_justify_self(&forced_compilation, "state-child", JustifySelf::Auto);
        assert_align_items(&forced_compilation, "state-child", AlignItems::Stretch);
        assert_align_self(&forced_compilation, "state-child", AlignSelf::Auto);
    }
}

#[test]
fn grid_item_align_reports_typed_diagnostics_and_preserves_previous_values() {
    let invalid_cases = [
        ("inv-ji", "justify-items", "start end", "expected a justify-items keyword"),
        ("inv-js", "justify-self", "10px", "expected a justify-self keyword"),
        ("inv-ai", "align-items", "calc(1px + 2px)", "expected an align-items keyword"),
        ("inv-as", "align-self", "flex-start end", "expected an align-self keyword"),
    ];
    let unsupported_cases = [
        ("uns-ji", "justify-items", "inherit", "justify-items: inherit"),
        ("uns-ji-unknown", "justify-items", "auto", "justify-items: auto"),
        ("uns-js", "justify-self", "baseline", "justify-self: baseline"),
        ("uns-ai", "align-items", "left", "align-items: left"),
        ("uns-as", "align-self", "right", "align-self: right"),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"justify-items: center; justify-items: start end\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    let fallback = |property: &str| match property {
        "justify-items" => "flex-end",
        "justify-self" => "center",
        "align-items" => "center",
        "align-self" => "flex-end",
        other => panic!("unexpected property {other}"),
    };
    for (id, property, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ {property}: {}; {property}: {value}; }}\n",
            fallback(property)
        ));
    }
    css.push_str(
        "#sh-three { align-items: center; justify-items: flex-end; place-items: start center end; }\n\
         #sh-bad { align-self: center; justify-self: flex-end; place-self: flex-start center end; }\n\
         #sh-left { align-items: center; justify-items: center; place-items: left; }\n\
         #sh-second { align-self: flex-end; justify-self: flex-end; place-self: center foo; }\n\
         #sh-auto { align-items: center; justify-items: center; place-items: auto; }\n\
         #sh-number { align-items: center; justify-items: center; place-items: 10px; }\n\
         #sh-self-number { align-self: center; justify-self: center; place-self: start 10px; }\n\
         #var-missing { justify-items: center; justify-items: var(--missing); align-self: flex-end; align-self: var(--missing); }\n",
    );
    for id in [
        "sh-three",
        "sh-bad",
        "sh-left",
        "sh-second",
        "sh-auto",
        "sh-number",
        "sh-self-number",
        "var-missing",
    ] {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
    }
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported item alignment properties must not report unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, property, _, message_part) in invalid_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, DiagnosticCode::InvalidValue, "{diagnostic:?}");
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        match property {
            "justify-items" => assert_justify_items(&compilation, id, JustifyItems::FlexEnd),
            "justify-self" => assert_justify_self(&compilation, id, JustifySelf::Center),
            "align-items" => assert_align_items(&compilation, id, AlignItems::Center),
            "align-self" => assert_align_self(&compilation, id, AlignSelf::FlexEnd),
            other => panic!("unexpected property {other}"),
        }
    }
    for (id, property, _, message_part) in unsupported_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::UnsupportedValue,
            "{diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        match property {
            "justify-items" => assert_justify_items(&compilation, id, JustifyItems::FlexEnd),
            "justify-self" => assert_justify_self(&compilation, id, JustifySelf::Center),
            "align-items" => assert_align_items(&compilation, id, AlignItems::Center),
            "align-self" => assert_align_self(&compilation, id, AlignSelf::FlexEnd),
            other => panic!("unexpected property {other}"),
        }
    }

    for (id, code, message_part) in [
        ("sh-three", DiagnosticCode::InvalidValue, "expected one or two keywords"),
        ("sh-bad", DiagnosticCode::InvalidValue, "expected one or two keywords"),
        ("sh-left", DiagnosticCode::UnsupportedValue, "place-items: left"),
        ("sh-second", DiagnosticCode::UnsupportedValue, "place-self: foo"),
        ("sh-auto", DiagnosticCode::UnsupportedValue, "place-items: auto"),
        ("sh-number", DiagnosticCode::InvalidValue, "expected a place-items keyword"),
        ("sh-self-number", DiagnosticCode::InvalidValue, "expected a place-self keyword"),
    ] {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, code, "{selector}: {diagnostic:?}");
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
    }
    assert_align_items(&compilation, "sh-three", AlignItems::Center);
    assert_justify_items(&compilation, "sh-three", JustifyItems::FlexEnd);
    assert_align_self(&compilation, "sh-bad", AlignSelf::Center);
    assert_justify_self(&compilation, "sh-bad", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "sh-left", AlignItems::Center);
    assert_justify_items(&compilation, "sh-left", JustifyItems::Center);
    assert_align_self(&compilation, "sh-second", AlignSelf::FlexEnd);
    assert_justify_self(&compilation, "sh-second", JustifySelf::FlexEnd);
    assert_align_items(&compilation, "sh-auto", AlignItems::Center);
    assert_justify_items(&compilation, "sh-auto", JustifyItems::Center);
    assert_align_items(&compilation, "sh-number", AlignItems::Center);
    assert_justify_items(&compilation, "sh-number", JustifyItems::Center);
    assert_align_self(&compilation, "sh-self-number", AlignSelf::Center);
    assert_justify_self(&compilation, "sh-self-number", JustifySelf::Center);

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline.message.contains("expected a justify-items keyword"),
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
    assert_justify_items(&compilation, "inline-bad", JustifyItems::Center);

    let missing = compilation
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.selector.as_deref() == Some("#var-missing")
                && diagnostic.code == DiagnosticCode::UndefinedCustomProperty
        })
        .unwrap_or_else(|| {
            panic!(
                "missing undefined custom property diagnostic: {:?}",
                compilation.diagnostics.as_slice()
            )
        });
    assert!(missing.message.contains("--missing"), "{missing:?}");
    assert_justify_items(&compilation, "var-missing", JustifyItems::Center);
    assert_align_self(&compilation, "var-missing", AlignSelf::FlexEnd);
}

#[test]
fn grid_item_align_is_a_noop_outside_grid_and_for_out_of_flow_children() {
    let block_html = r#"
        <div id="block">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let block_base = "html, body { margin: 0; } .item { width: 20px; height: 10px; }";
    let block_aligned = r#"
        html, body { margin: 0; }
        #block { justify-items: flex-end; align-items: flex-end; }
        .item { width: 20px; height: 10px; }
        #a { justify-self: center; align-self: center; }
        #b { place-self: flex-end flex-start; }
    "#;
    let base = compile_html(block_html, block_base);
    let aligned = compile_html(block_html, block_aligned);
    assert!(base.diagnostics.is_empty(), "{:?}", base.diagnostics.as_slice());
    assert!(aligned.diagnostics.is_empty(), "{:?}", aligned.diagnostics.as_slice());
    assert_eq!(layout_signature(&base), layout_signature(&aligned));
    assert_justify_items(&aligned, "block", JustifyItems::FlexEnd);
    assert_align_items(&aligned, "block", AlignItems::FlexEnd);
    assert_justify_self(&aligned, "a", JustifySelf::Center);
    assert_align_self(&aligned, "b", AlignSelf::FlexEnd);
    assert_justify_self(&aligned, "b", JustifySelf::FlexStart);

    let flex_html = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let flex_base = "html, body { margin: 0; } #flex { display: flex; width: 100px; } .item { width: 20px; height: 10px; }";
    let flex_aligned = r#"
        html, body { margin: 0; }
        #flex { display: flex; width: 100px; justify-items: flex-end; }
        .item { width: 20px; height: 10px; justify-self: flex-end; }
    "#;
    let flex_base_compiled = compile_html(flex_html, flex_base);
    let flex_aligned_compiled = compile_html(flex_html, flex_aligned);
    assert!(flex_base_compiled.diagnostics.is_empty(), "{:?}", flex_base_compiled.diagnostics.as_slice());
    assert!(flex_aligned_compiled.diagnostics.is_empty(), "{:?}", flex_aligned_compiled.diagnostics.as_slice());
    assert_eq!(
        layout_signature(&flex_base_compiled),
        layout_signature(&flex_aligned_compiled)
    );
    assert_justify_items(&flex_aligned_compiled, "flex", JustifyItems::FlexEnd);
    assert_justify_self(&flex_aligned_compiled, "a", JustifySelf::FlexEnd);

    let grid_html = r#"
        <div id="grid">
            <div id="abs" class="item"></div>
            <div id="fixed" class="item"></div>
        </div>
    "#;
    let grid_base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; }
        .item { width: 20px; height: 10px; }
        #abs { position: absolute; left: 10px; top: 5px; }
        #fixed { position: fixed; left: 30px; top: 15px; }
    "#;
    let grid_aligned = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: flex-end; align-items: center; }
        .item { width: 20px; height: 10px; justify-self: flex-end; align-self: flex-end; }
        #abs { position: absolute; left: 10px; top: 5px; justify-self: flex-end; align-self: center; }
        #fixed { position: fixed; left: 30px; top: 15px; justify-self: center; align-self: flex-end; }
    "#;
    let grid_base_compiled = compile_html(grid_html, grid_base);
    let grid_aligned_compiled = compile_html(grid_html, grid_aligned);
    assert!(grid_base_compiled.diagnostics.is_empty(), "{:?}", grid_base_compiled.diagnostics.as_slice());
    assert!(grid_aligned_compiled.diagnostics.is_empty(), "{:?}", grid_aligned_compiled.diagnostics.as_slice());
    assert_eq!(
        layout_signature(&grid_base_compiled),
        layout_signature(&grid_aligned_compiled)
    );
    assert_position(&grid_aligned_compiled, "abs", 10.0, 5.0);
    assert_position(&grid_aligned_compiled, "fixed", 30.0, 15.0);
}

#[test]
fn grid_item_align_default_stretch_output_is_identical() {
    let html = r#"
        <div id="grid">
            <div id="a">hello</div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; line-height: 20px; }
        #grid { display: grid; width: 200px; grid-template-columns: 60px 60px; column-gap: 10px; grid-auto-rows: 30px; }
        .item { width: 20px; }
        #b { padding: 2px; border: 1px solid #000; margin: 3px; }
        #c { width: 50%; height: 10px; }
    "#;
    let default = compile_html(html, base);
    let variants = [
        "#grid { justify-items: normal; align-items: normal; }".to_string(),
        "#grid { justify-items: stretch; align-items: stretch; } #grid > div { justify-self: auto; align-self: auto; }".to_string(),
        "#grid { place-items: stretch; } #grid > div { place-self: auto; }".to_string(),
        "#grid { justify-items: stretch; align-items: stretch; } #a { justify-self: normal; align-self: normal; }".to_string(),
    ];
    for extra in variants {
        let compilation = compile_html(html, &format!("{base}\n{extra}"));
        assert!(
            compilation.diagnostics.is_empty(),
            "variant {extra}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_eq!(
            layout_signature(&default),
            layout_signature(&compilation),
            "variant {extra} must keep default stretch geometry"
        );
    }
    assert!(default.diagnostics.is_empty(), "{:?}", default.diagnostics.as_slice());
    assert_position(&default, "a", 0.0, 0.0);
    assert_size(&default, "a", 60.0, 30.0);
    assert_position(&default, "b", 76.0, 6.0);
    assert_size(&default, "b", 20.0, 18.0);
    assert_margin_box(&default, "b", 70.0, 0.0, 32.0, 30.0);
    assert_position(&default, "c", 0.0, 30.0);
    assert_size(&default, "c", 30.0, 10.0);
    assert_near(layout_box(&default, "grid").content.height, 60.0, "auto grid height");
}

#[test]
fn grid_item_align_inline_keywords_position_margin_boxes_and_override_container() {
    let html = r#"<div id="grid"><div id="a"></div></div>"#;
    let template = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: KW; }
        #a { width: 30px; height: 10px; margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
    "#;
    for (keyword, margin_x) in [
        ("stretch", 0.0),
        ("normal", 0.0),
        ("flex-start", 0.0),
        ("start", 0.0),
        ("left", 0.0),
        ("flex-end", 40.0),
        ("end", 40.0),
        ("right", 40.0),
        ("center", 20.0),
    ] {
        let compilation = compile_html(html, &template.replace("KW", keyword));
        assert!(
            compilation.diagnostics.is_empty(),
            "{keyword}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_margin_box(&compilation, "a", margin_x, 0.0, 60.0, 26.0);
        assert_position(&compilation, "a", margin_x + 15.0, 8.0);
        assert_size(&compilation, "a", 30.0, 10.0);
    }

    let override_html = r#"<div id="grid"><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div></div>"#;
    let overridden = compile_html(
        override_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 400px; grid-template-columns: 100px 100px 100px 100px; grid-auto-rows: 40px; justify-items: flex-end; }
        #grid > div { width: 30px; height: 10px; margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
        #a { justify-self: flex-start; }
        #b { justify-self: auto; }
        #d { justify-self: center; }
        "#,
    );
    assert!(overridden.diagnostics.is_empty(), "{:?}", overridden.diagnostics.as_slice());
    for (id, margin_x) in [("a", 0.0), ("b", 140.0), ("c", 240.0), ("d", 320.0)] {
        assert_margin_box(&overridden, id, margin_x, 0.0, 60.0, 26.0);
        assert_position(&overridden, id, margin_x + 15.0, 8.0);
    }
}

#[test]
fn grid_item_align_block_axis_keywords_definite_content_and_auto_rows() {
    let html = r#"<div id="grid"><div id="a"></div></div>"#;
    let template = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; align-items: KW; }
        #a { width: 30px; height: 10px; margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
    "#;
    for (keyword, margin_y) in [
        ("stretch", 0.0),
        ("normal", 0.0),
        ("flex-start", 0.0),
        ("start", 0.0),
        ("flex-end", 14.0),
        ("end", 14.0),
        ("center", 7.0),
    ] {
        let compilation = compile_html(html, &template.replace("KW", keyword));
        assert!(
            compilation.diagnostics.is_empty(),
            "{keyword}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_margin_box(&compilation, "a", 0.0, margin_y, 60.0, 26.0);
        assert_position(&compilation, "a", 15.0, margin_y + 8.0);
        assert_size(&compilation, "a", 30.0, 10.0);
    }

    let self_html = r#"<div id="grid"><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div></div>"#;
    let self_override = compile_html(
        self_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; align-items: flex-end; }
        #grid > div { width: 30px; height: 10px; margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
        #a { align-self: flex-start; }
        #b { align-self: auto; }
        #d { align-self: center; }
        "#,
    );
    assert!(self_override.diagnostics.is_empty(), "{:?}", self_override.diagnostics.as_slice());
    for (id, margin_y) in [("a", 0.0), ("b", 54.0), ("c", 94.0), ("d", 127.0)] {
        assert_margin_box(&self_override, id, 0.0, margin_y, 60.0, 26.0);
        assert_position(&self_override, id, 15.0, margin_y + 8.0);
    }

    for (rows_css, second_row_y) in [
        ("grid-template-rows: 40px 30px;", 40.0),
        ("grid-auto-rows: 40px 30px;", 40.0),
    ] {
        let markup = r#"<div id="grid"><div id="a"></div><div id="b"></div></div>"#;
        let start_css = format!(
            "html, body {{ margin: 0; }} #grid {{ display: grid; width: 100px; grid-template-columns: 100px; {rows_css} align-items: flex-start; }} #a, #b {{ width: 30px; height: 10px; margin: 5px 0; }}"
        );
        let end_css = format!(
            "html, body {{ margin: 0; }} #grid {{ display: grid; width: 100px; grid-template-columns: 100px; {rows_css} align-items: flex-end; }} #a, #b {{ width: 30px; height: 10px; margin: 5px 0; }}"
        );
        let center_css = format!(
            "html, body {{ margin: 0; }} #grid {{ display: grid; width: 100px; grid-template-columns: 100px; {rows_css} align-items: center; }} #a, #b {{ width: 30px; height: 10px; margin: 5px 0; }}"
        );
        let start = compile_html(markup, &start_css);
        let end = compile_html(markup, &end_css);
        let center = compile_html(markup, &center_css);
        assert!(start.diagnostics.is_empty(), "{:?}", start.diagnostics.as_slice());
        assert!(end.diagnostics.is_empty(), "{:?}", end.diagnostics.as_slice());
        assert!(center.diagnostics.is_empty(), "{:?}", center.diagnostics.as_slice());
        assert_position(&start, "a", 0.0, 5.0);
        assert_position(&start, "b", 0.0, second_row_y + 5.0);
        assert_position(&end, "a", 0.0, 25.0);
        assert_position(&end, "b", 0.0, second_row_y + 15.0);
        assert_position(&center, "a", 0.0, 15.0);
        assert_position(&center, "b", 0.0, second_row_y + 10.0);
    }
}

#[test]
fn grid_item_align_auto_width_fit_content_wrapping_and_auto_height() {
    let wrapped_html = r#"<div id="grid"><div id="fit2">aaaa bbbb</div></div>"#;
    let wrapped = compile_html(
        wrapped_html,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 50px; grid-template-columns: 50px; justify-items: flex-start; }
        #fit2 { justify-self: flex-start; align-self: flex-start; }
        "#,
    );
    assert!(wrapped.diagnostics.is_empty(), "{:?}", wrapped.diagnostics.as_slice());
    assert_size(&wrapped, "fit2", 50.0, 40.0);
    assert_position(&wrapped, "fit2", 0.0, 0.0);
    assert_eq!(text_run(&wrapped, "fit2").lines.len(), 2);

    let shrink_html = r#"<div id="grid"><div id="fit1">abcd</div></div>"#;
    let shrink = compile_html(
        shrink_html,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: flex-end; }
        "#,
    );
    assert!(shrink.diagnostics.is_empty(), "{:?}", shrink.diagnostics.as_slice());
    assert_margin_box(&shrink, "fit1", 68.0, 0.0, 32.0, 40.0);
    assert_position(&shrink, "fit1", 68.0, 0.0);
    assert_size(&shrink, "fit1", 32.0, 40.0);

    let boxed_html = r#"<div id="grid"><div id="boxed">abcd</div></div>"#;
    let boxed = compile_html(
        boxed_html,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: flex-end; }
        #boxed { margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
        "#,
    );
    assert!(boxed.diagnostics.is_empty(), "{:?}", boxed.diagnostics.as_slice());
    assert_margin_box(&boxed, "boxed", 38.0, 0.0, 62.0, 40.0);
    assert_position(&boxed, "boxed", 53.0, 8.0);
    assert_size(&boxed, "boxed", 32.0, 24.0);

    let stretch = compile_html(
        boxed_html,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; }
        #boxed { margin: 5px 10px; padding: 2px 4px; border: 1px solid #000; }
        "#,
    );
    assert!(stretch.diagnostics.is_empty(), "{:?}", stretch.diagnostics.as_slice());
    assert_margin_box(&stretch, "boxed", 0.0, 0.0, 100.0, 40.0);
    assert_position(&stretch, "boxed", 15.0, 8.0);
    assert_size(&stretch, "boxed", 70.0, 24.0);

    let definite_html = r#"<div id="grid"><div id="pct"></div><div id="calc"></div></div>"#;
    let definite_template = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: KW; }
        #pct, #calc { height: 10px; }
        #pct { width: 50%; }
        #calc { width: calc(20px + 10%); }
    "#;
    let stretch_definite = compile_html(definite_html, &definite_template.replace("KW", "stretch"));
    assert!(stretch_definite.diagnostics.is_empty(), "{:?}", stretch_definite.diagnostics.as_slice());
    assert_position(&stretch_definite, "pct", 0.0, 0.0);
    assert_size(&stretch_definite, "pct", 50.0, 10.0);
    assert_position(&stretch_definite, "calc", 0.0, 40.0);
    assert_size(&stretch_definite, "calc", 30.0, 10.0);
    let end_definite = compile_html(definite_html, &definite_template.replace("KW", "flex-end"));
    assert_position(&end_definite, "pct", 50.0, 0.0);
    assert_size(&end_definite, "pct", 50.0, 10.0);
    assert_position(&end_definite, "calc", 70.0, 40.0);
    assert_size(&end_definite, "calc", 30.0, 10.0);

    let height_html = r#"<div id="grid"><div id="hs">abcd</div><div id="he">abcd</div><div id="hc">abcd</div><div id="hd">abcd</div></div>"#;
    let heights = compile_html(
        height_html,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; justify-items: stretch; }
        #hs { align-self: flex-start; }
        #he { align-self: flex-end; }
        #hc { align-self: center; }
        "#,
    );
    assert!(heights.diagnostics.is_empty(), "{:?}", heights.diagnostics.as_slice());
    assert_position(&heights, "hs", 0.0, 0.0);
    assert_size(&heights, "hs", 100.0, 20.0);
    assert_position(&heights, "he", 0.0, 60.0);
    assert_size(&heights, "he", 100.0, 20.0);
    assert_position(&heights, "hc", 0.0, 90.0);
    assert_size(&heights, "hc", 100.0, 20.0);
    assert_position(&heights, "hd", 0.0, 120.0);
    assert_size(&heights, "hd", 100.0, 40.0);
}

#[test]
fn grid_auto_rows_measure_wrapping_at_the_resolved_item_width() {
    let markup = r#"<div id="grid"><div id="text">aaaa bbbb</div><div id="next"></div></div>"#;
    // At 8px per character both words fit on one line at 72px.
    for (column, item, width, lines) in [
        ("50px", "", 50.0, 2),
        ("50px", "justify-self: start", 50.0, 2),
        ("50px", "margin-left: auto", 50.0, 2),
        ("100px", "width: 50%", 50.0, 2),
        ("100px", "width: calc(60% - 10px)", 50.0, 2),
        ("100px", "max-width: 50px", 50.0, 2),
        ("50px", "min-width: 80px", 80.0, 1),
        ("50px", "white-space: nowrap", 50.0, 1),
        ("1fr", "", 200.0, 1),
    ] {
        let css = format!(
            r#"
            html, body {{ margin: 0; font-size: 16px; line-height: 20px; }}
            #grid {{ display: grid; width: 200px; grid-template-columns: {column}; row-gap: 6px; }}
            #text {{ {item} }}
            #next {{ height: 8px; }}
            "#
        );
        let result = compile_html(markup, &css);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
        assert_eq!(text_run(&result, "text").lines.len(), lines, "{column} {item}");
        let height = lines as f32 * 20.0;
        assert_size(&result, "text", width, height);
        assert_position(&result, "next", 0.0, height + 6.0);
        assert_size(&result, "grid", 200.0, height + 14.0);
    }
}

#[test]
fn grid_auto_rows_use_cell_percentages_for_margins_padding_and_border_boxes() {
    let result = compile_html(
        r#"<div id="grid"><div id="text">aaaa bbbb</div><div id="box"></div><div id="next"></div></div>"#,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 240px; grid-template-columns: 100px; }
        #text { margin: 5%; padding: 10%; border: 1px solid #000; }
        #box { box-sizing: border-box; width: 80px; height: 50px; padding: 10%; }
        #next { height: 8px; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_eq!(text_run(&result, "text").lines.len(), 2);
    assert_position(&result, "text", 16.0, 16.0);
    assert_size(&result, "text", 68.0, 40.0);
    assert_margin_box(&result, "text", 0.0, 0.0, 100.0, 72.0);
    assert_size(&result, "box", 60.0, 30.0);
    assert_margin_box(&result, "box", 0.0, 72.0, 80.0, 50.0);
    assert_position(&result, "next", 0.0, 122.0);
}

#[test]
fn grid_auto_rows_include_column_gaps_and_alignment_space_in_spans() {
    let markup = r#"<div id="grid"><div id="text">aaaa bbbb</div><div id="next"></div></div>"#;
    for (gap, alignment, width, height) in [
        (10, "start", 70.0, 40.0),
        (20, "start", 80.0, 20.0),
        (10, "space-between", 180.0, 20.0),
    ] {
        let css = format!(
            r#"
            html, body {{ margin: 0; font-size: 16px; line-height: 20px; }}
            #grid {{ display: grid; width: 180px; grid-template-columns: 30px 30px;
                    column-gap: {gap}px; row-gap: 6px; justify-content: {alignment}; }}
            #text {{ grid-row: span 2; grid-column: span 2; }}
            #next {{ height: 8px; }}
            "#
        );
        let result = compile_html(markup, &css);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
        assert_size(&result, "text", width, height);
        assert_position(&result, "next", 0.0, height + 6.0);
        assert_size(&result, "grid", 180.0, height + 14.0);
    }
}

#[test]
fn grid_item_percentage_heights_and_limits_use_their_own_row() {
    let markup = r#"<div id="grid"><div id="a"></div><div id="b"></div>
        <div id="c"></div><div id="d"></div></div>"#;
    for container in ["", "height: 200px;"] {
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 100px; grid-template-columns: 100px;
                    grid-auto-rows: 40px; row-gap: 10px; {container} }}
            #a {{ height: 50%; align-self: center; }}
            #b {{ height: calc(50% + 5px); align-self: end; }}
            #c {{ height: 48px; max-height: 50%; }}
            #d {{ height: 5px; min-height: 25%; }}
            "#
        );
        let result = compile_html(markup, &css);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
        for (id, y, height) in [
            ("a", 10.0, 20.0),
            ("b", 65.0, 25.0),
            ("c", 100.0, 20.0),
            ("d", 150.0, 10.0),
        ] {
            assert_position(&result, id, 0.0, y);
            assert_size(&result, id, 100.0, height);
        }
    }
}

#[test]
fn grid_item_percentage_height_includes_row_gaps_and_distributed_spacing() {
    let result = compile_html(
        r#"<div id="grid"><div id="span"><div id="child"></div></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; height: 150px; grid-template-columns: 100px;
                grid-template-rows: 30px 30px 30px; row-gap: 10px; align-content: space-between; }
        #span { grid-row: span 2; height: 50%; align-self: end; }
        #child { height: 50%; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    // Two 30px rows plus the base gap and 20px of distributed spacing span 90px.
    assert_position(&result, "span", 0.0, 45.0);
    assert_size(&result, "span", 100.0, 45.0);
    assert_size(&result, "child", 100.0, 22.5);
}

#[test]
fn grid_auto_rows_measure_before_resolving_item_percentages() {
    let result = compile_html(
        r#"<div id="grid"><div id="text">aaaa bbbb</div><div id="min"></div>
            <div id="max"></div><div id="percent"></div><div id="next"></div></div>"#,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 200px; grid-template-columns: 50px; }
        #text { height: 100%; }
        #min { height: 10px; min-height: 30px; }
        #max { height: 30px; max-height: 15px; }
        #percent { height: 16px; max-height: 50%; }
        #next { height: 5px; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_size(&result, "text", 50.0, 40.0);
    assert_position(&result, "min", 0.0, 40.0);
    assert_size(&result, "min", 50.0, 30.0);
    assert_position(&result, "max", 0.0, 70.0);
    assert_size(&result, "max", 50.0, 15.0);
    // This item contributes its full 16px before max-height resolves to 8px.
    assert_position(&result, "percent", 0.0, 85.0);
    assert_size(&result, "percent", 50.0, 8.0);
    assert_position(&result, "next", 0.0, 101.0);
    assert_size(&result, "grid", 200.0, 106.0);
}

#[test]
fn grid_height_math_resolves_after_auto_row_stretch() {
    let result = compile_html(
        r#"<div id="grid"><div id="math"></div><div id="other"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 120px; height: 140px; grid-template-columns: 120px;
                grid-template-rows: auto 50px; row-gap: 10px; align-content: stretch; }
        #math { height: clamp(10px, 50%, 55px); margin-top: auto; }
        #other { height: 100%; max-height: min(45px, 60%); }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_position(&result, "math", 0.0, 40.0);
    assert_size(&result, "math", 120.0, 40.0);
    assert_position(&result, "other", 0.0, 90.0);
    assert_size(&result, "other", 120.0, 30.0);
}

#[test]
fn grid_auto_margins_share_free_space_after_padding_borders_and_fixed_margins() {
    let markup = r#"<div id="grid"><div id="item"></div></div>"#;
    // A 30 × 10 content box with this padding and border occupies 40 × 16.
    for (margins, left, top, right, bottom) in [
        ("auto", 30.0, 22.0, 30.0, 22.0),
        ("auto 7px 4px auto", 53.0, 40.0, 7.0, 4.0),
        ("4px auto auto 7px", 7.0, 4.0, 53.0, 40.0),
    ] {
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 100px; grid-template-columns: 100px;
                    grid-template-rows: 60px; }}
            #item {{ width: 30px; height: 10px; padding: 2px 4px;
                    border: 1px solid #000; place-self: end; margin: {margins}; }}
            "#
        );
        let result = compile_html(markup, &css);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
        assert_position(&result, "item", left + 5.0, top + 3.0);
        assert_margin_box(&result, "item", 0.0, 0.0, 100.0, 60.0);
        let used = &layout_box(&result, "item").margin;
        assert_near(used.left, left, "left margin");
        assert_near(used.top, top, "top margin");
        assert_near(used.right, right, "right margin");
        assert_near(used.bottom, bottom, "bottom margin");
    }
}

#[test]
fn grid_auto_margins_disable_stretch_on_their_own_axis_only() {
    let result = compile_html(
        r#"<div id="grid"><div id="x">abcd</div><div id="y">abcd</div></div>"#,
        r#"
        html, body { margin: 0; font-size: 16px; line-height: 20px; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 60px; }
        #x { margin-left: auto; }
        #y { margin-top: auto; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_position(&result, "x", 68.0, 0.0);
    assert_size(&result, "x", 32.0, 60.0);
    assert_position(&result, "y", 0.0, 100.0);
    assert_size(&result, "y", 100.0, 20.0);
    let first = text_run(&result, "x").lines[0].rect;
    let second = text_run(&result, "y").lines[0].rect;
    assert_near(second.y - first.y, 100.0, "shifted text");
}

#[test]
fn grid_auto_margins_follow_stretched_spans_and_move_descendants_once() {
    let result = compile_html(
        r#"<div id="grid"><div id="item"><div id="abs"></div><div id="child"></div></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: auto auto;
                grid-template-rows: 20px 30px; gap: 10px; justify-content: stretch; }
        #item { grid-column: span 2; grid-row: span 2; width: 40px; height: 20px;
                margin-left: auto; margin-top: auto; margin-right: 10%; }
        #abs { position: absolute; width: 5px; height: 5px; }
        #child { width: 10px; height: 10px; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_position(&result, "item", 140.0, 40.0);
    assert_margin_box(&result, "item", 0.0, 0.0, 200.0, 60.0);
    assert_position(&result, "child", 140.0, 40.0);
    assert_position(&result, "abs", 140.0, 40.0);
}

#[test]
fn grid_overflow_zeroes_auto_margins_before_self_alignment() {
    let result = compile_html(
        r#"<div id="grid"><div id="item"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 50px; grid-template-columns: 50px; grid-auto-rows: 20px; }
        #item { width: 60px; height: 40px; margin: auto; place-self: end; }
        "#,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics.as_slice());
    assert_position(&result, "item", 0.0, 0.0);
    assert_margin_box(&result, "item", 0.0, 0.0, 60.0, 40.0);
}

#[test]
fn grid_item_align_spans_nested_flows_tracks_content_and_descendants() {
    let span_html = r#"<div id="grid"><div id="span"></div></div>"#;
    let span = compile_html(
        span_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 50px; grid-template-rows: 20px 30px; column-gap: 10px; row-gap: 10px; }
        #span { grid-column: span 2; grid-row: span 2; width: 20px; height: 10px; justify-self: center; align-self: flex-end; }
        "#,
    );
    assert!(span.diagnostics.is_empty(), "{:?}", span.diagnostics.as_slice());
    assert_position(&span, "span", 40.0, 50.0);
    assert_size(&span, "span", 20.0, 10.0);

    let span_auto = compile_html(
        r#"<div id="grid"><div id="span"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 50px; column-gap: 10px; grid-auto-rows: 20px; }
        #span { grid-column: span 2; }
        "#,
    );
    assert!(span_auto.diagnostics.is_empty(), "{:?}", span_auto.diagnostics.as_slice());
    assert_position(&span_auto, "span", 0.0, 0.0);
    assert_size(&span_auto, "span", 100.0, 20.0);

    let nested_html = r#"
        <div id="grid">
            <div id="inner"><div id="i1"></div><div id="i2"></div></div>
            <div id="flex"><div id="fchild"></div><div id="ftall"></div></div>
        </div>
    "#;
    let nested = compile_html(
        nested_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 40px; justify-items: flex-end; align-items: center; }
        #inner { display: grid; width: 60px; height: 20px; grid-template-columns: 10px 10px; column-gap: 5px; justify-items: center; align-items: flex-start; }
        #i1, #i2 { width: 4px; height: 6px; }
        #flex { display: flex; width: 30px; height: 10px; }
        #fchild { width: 5px; height: 5px; align-self: flex-end; }
        #ftall { width: 2px; height: 10px; }
        "#,
    );
    assert!(nested.diagnostics.is_empty(), "{:?}", nested.diagnostics.as_slice());
    assert_position(&nested, "inner", 40.0, 10.0);
    assert_position(&nested, "i1", 43.0, 10.0);
    assert_position(&nested, "i2", 58.0, 10.0);
    assert_position(&nested, "flex", 170.0, 15.0);
    assert_position(&nested, "fchild", 170.0, 20.0);

    let flow_html = r#"
        <div id="grid">
            <div id="r"></div>
            <div id="q"></div>
            <div id="p"></div>
        </div>
    "#;
    let flow = compile_html(
        flow_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row dense; width: 120px; grid-template-columns: 40px 40px 40px; grid-auto-rows: 20px; }
        #r { order: 2; width: 10px; height: 10px; justify-self: flex-end; }
        #q { order: 1; grid-column: span 2; width: 10px; height: 10px; justify-self: center; }
        #p { order: 0; grid-column: span 2; width: 20px; height: 10px; justify-self: center; }
        "#,
    );
    assert!(flow.diagnostics.is_empty(), "{:?}", flow.diagnostics.as_slice());
    assert_position(&flow, "p", 30.0, 0.0);
    assert_position(&flow, "q", 35.0, 20.0);
    assert_position(&flow, "r", 110.0, 0.0);

    let column_html = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let column = compile_html(
        column_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 120px; grid-template-rows: 30px 30px; grid-template-columns: 40px 50px; grid-auto-flow: column; grid-auto-columns: 30px; }
        .item { width: 10px; height: 10px; justify-self: flex-end; }
        "#,
    );
    assert!(column.diagnostics.is_empty(), "{:?}", column.diagnostics.as_slice());
    assert_position(&column, "a", 30.0, 0.0);
    assert_position(&column, "b", 30.0, 30.0);
    assert_position(&column, "c", 80.0, 0.0);

    let implicit_row = compile_html(
        r#"<div id="grid"><div id="imp"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 40px; grid-template-rows: 20px; grid-auto-rows: 30px; }
        #imp { grid-column: 1 / 2; grid-row: 2; width: 10px; height: 10px; justify-self: flex-end; align-self: center; }
        "#,
    );
    assert!(implicit_row.diagnostics.is_empty(), "{:?}", implicit_row.diagnostics.as_slice());
    assert_position(&implicit_row, "imp", 30.0, 30.0);

    let implicit_column = compile_html(
        r#"<div id="grid"><div id="imp"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 100px; grid-template-columns: 40px; grid-auto-columns: 30px; grid-template-rows: 20px; }
        #imp { grid-column: 2; grid-row: 1; width: 10px; height: 10px; justify-self: flex-end; align-self: center; }
        "#,
    );
    assert!(implicit_column.diagnostics.is_empty(), "{:?}", implicit_column.diagnostics.as_slice());
    assert_position(&implicit_column, "imp", 60.0, 5.0);

    let content_align_html = r#"
        <div id="grid">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
        </div>
    "#;
    let content_align = compile_html(
        content_align_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; justify-content: center; align-content: flex-end; }
        #a, #b, #c { width: 10px; height: 10px; justify-self: flex-end; align-self: center; }
        "#,
    );
    assert!(content_align.diagnostics.is_empty(), "{:?}", content_align.diagnostics.as_slice());
    assert_position(&content_align, "a", 85.0, 55.0);
    assert_position(&content_align, "b", 135.0, 55.0);
    assert_position(&content_align, "c", 85.0, 85.0);

    let span_content = compile_html(
        r#"<div id="grid"><div id="span"></div></div>"#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 40px; column-gap: 10px; justify-content: space-between; grid-auto-rows: 20px; }
        #span { grid-column: span 2; width: 20px; height: 10px; justify-self: center; align-self: flex-start; }
        "#,
    );
    assert!(span_content.diagnostics.is_empty(), "{:?}", span_content.diagnostics.as_slice());
    assert_position(&span_content, "span", 90.0, 0.0);

    let descendants_html = r#"
        <div id="grid">
            <div id="p">
                <div id="rel"></div>
                <div id="abs"></div>
            </div>
            <div id="pc"><div id="absstatic"></div></div>
        </div>
    "#;
    let descendants = compile_html(
        descendants_html,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-auto-rows: 40px; }
        #p { position: relative; width: 20px; height: 10px; justify-self: flex-end; }
        #rel { position: relative; left: 5px; top: 3px; width: 4px; height: 4px; }
        #abs { position: absolute; left: 2px; top: 1px; width: 5px; height: 5px; }
        #pc { width: 20px; height: 10px; justify-self: center; }
        #absstatic { position: absolute; width: 5px; height: 5px; }
        "#,
    );
    assert!(descendants.diagnostics.is_empty(), "{:?}", descendants.diagnostics.as_slice());
    assert_position(&descendants, "p", 80.0, 0.0);
    assert_position(&descendants, "rel", 85.0, 3.0);
    assert_position(&descendants, "abs", 82.0, 1.0);
    assert_position(&descendants, "pc", 40.0, 40.0);
    assert_position(&descendants, "absstatic", 40.0, 40.0);
}
