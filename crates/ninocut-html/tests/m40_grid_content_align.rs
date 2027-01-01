//! M40 CSS grid `justify-content`/`align-content` v1: parsing, defaults,
//! typed diagnostics and fallback, cascade/inheritance/!important/var()/forced
//! states, keyword distribution across fixed/percent/fr/auto tracks, gaps,
//! spans, implicit tracks, all four grid-auto-flow modes, order/dense
//! placement, nested grids/flex, definite height/min-height alignment,
//! stretch of auto rows and columns, overflow fallback, and non-grid no-op.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, AlignContent,
    BoxId, BoxKind, Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode,
    ForcedStates, InteractionState, JustifyContent, LayoutBox, NodeId, PropertyId, PropertyValue,
    Size, ValueContext, ValueErrorKind,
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

fn assert_position(compilation: &Compilation, id: &str, x: f32, y: f32) {
    let content = layout_box(compilation, id).content;
    assert!(
        (content.x - x).abs() < 0.05 && (content.y - y).abs() < 0.05,
        "html:{id}: expected position ({x}, {y}), got {:?}",
        content
    );
}

fn assert_size(compilation: &Compilation, id: &str, width: f32, height: f32) {
    let content = layout_box(compilation, id).content;
    assert!(
        (content.width - width).abs() < 0.05 && (content.height - height).abs() < 0.05,
        "html:{id}: expected size ({width}, {height}), got {:?}",
        content
    );
}

fn assert_near(actual: f32, expected: f32, label: &str) {
    assert!(
        (actual - expected).abs() < 0.05,
        "{label}: expected {expected}, got {actual}"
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

fn assert_justify(compilation: &Compilation, id: &str, expected: JustifyContent) {
    assert_eq!(
        style(compilation, id).justify_content,
        expected,
        "html:{id} justify-content"
    );
}

fn assert_align_content(compilation: &Compilation, id: &str, expected: AlignContent) {
    assert_eq!(
        style(compilation, id).align_content,
        expected,
        "html:{id} align-content"
    );
}

fn two_item_grid() -> &'static str {
    r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#
}

#[test]
fn grid_content_align_parses_keywords_defaults_and_serializes() {
    for (name, id) in [
        ("justify-content", PropertyId::JustifyContent),
        ("align-content", PropertyId::AlignContent),
    ] {
        assert!(is_supported_property(name), "{name}");
        assert_eq!(PropertyId::from_name(name), Some(id), "{name}");
        assert_eq!(id.as_str(), name);
    }
    assert_eq!(
        ComputedStyle::default().justify_content,
        JustifyContent::FlexStart
    );
    assert_eq!(
        ComputedStyle::default().align_content,
        AlignContent::FlexStart
    );
    assert_eq!(
        ComputedStyle::initial().justify_content,
        JustifyContent::FlexStart
    );
    assert_eq!(
        ComputedStyle::initial().align_content,
        AlignContent::FlexStart
    );
    assert_eq!(
        serde_json::to_value(JustifyContent::SpaceEvenly).expect("justify serde"),
        serde_json::json!("space-evenly")
    );
    assert_eq!(
        serde_json::to_value(JustifyContent::Stretch).expect("justify stretch serde"),
        serde_json::json!("stretch")
    );
    assert_eq!(
        serde_json::to_value(AlignContent::SpaceEvenly).expect("align serde"),
        serde_json::json!("space-evenly")
    );
    assert_eq!(
        serde_json::to_value(AlignContent::Stretch).expect("align stretch serde"),
        serde_json::json!("stretch")
    );

    let context = ValueContext::default();
    for (input, expected) in [
        ("flex-start", JustifyContent::FlexStart),
        ("start", JustifyContent::FlexStart),
        ("left", JustifyContent::FlexStart),
        ("normal", JustifyContent::FlexStart),
        ("FLEX-START", JustifyContent::FlexStart),
        ("flex-end", JustifyContent::FlexEnd),
        ("end", JustifyContent::FlexEnd),
        ("right", JustifyContent::FlexEnd),
        ("center", JustifyContent::Center),
        ("CENTER", JustifyContent::Center),
        ("space-between", JustifyContent::SpaceBetween),
        ("space-around", JustifyContent::SpaceAround),
        ("space-evenly", JustifyContent::SpaceEvenly),
        ("Space-Evenly", JustifyContent::SpaceEvenly),
        ("stretch", JustifyContent::Stretch),
    ] {
        match parse_declared_value(PropertyId::JustifyContent, input, context) {
            Ok(PropertyValue::JustifyContent(value)) => {
                assert_eq!(value, expected, "justify-content {input:?}");
            }
            other => panic!("unexpected justify-content parse for {input:?}: {other:?}"),
        }
    }
    for (input, expected) in [
        ("flex-start", AlignContent::FlexStart),
        ("start", AlignContent::FlexStart),
        ("normal", AlignContent::FlexStart),
        ("NORMAL", AlignContent::FlexStart),
        ("flex-end", AlignContent::FlexEnd),
        ("end", AlignContent::FlexEnd),
        ("center", AlignContent::Center),
        ("space-between", AlignContent::SpaceBetween),
        ("space-around", AlignContent::SpaceAround),
        ("space-evenly", AlignContent::SpaceEvenly),
        ("Stretch", AlignContent::Stretch),
    ] {
        match parse_declared_value(PropertyId::AlignContent, input, context) {
            Ok(PropertyValue::AlignContent(value)) => {
                assert_eq!(value, expected, "align-content {input:?}");
            }
            other => panic!("unexpected align-content parse for {input:?}: {other:?}"),
        }
    }

    for (property, invalid_inputs, unsupported_inputs, invalid_message) in [
        (
            PropertyId::JustifyContent,
            vec!["", "   ", "start end", "space-between center", "10px", "auto 1fr", "calc(1px + 2px)", "start,end"],
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "baseline", "foo", "auto"],
            "expected a justify-content keyword",
        ),
        (
            PropertyId::AlignContent,
            vec!["", "   ", "start end", "center flex-end", "10px", "1fr", "calc(1px + 2px)", "start,end"],
            vec!["inherit", "initial", "unset", "revert", "revert-layer", "left", "right", "baseline", "foo", "auto"],
            "expected an align-content keyword",
        ),
    ] {
        for input in invalid_inputs {
            let error = parse_declared_value(property, input, context)
                .expect_err(&format!("expected invalid {property:?} {input:?}"));
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
            assert_eq!(error.property, property.as_str());
            assert!(
                error.message.contains(invalid_message),
                "expected message containing {invalid_message:?}, got {:?}",
                error.message
            );
        }
        for input in unsupported_inputs {
            let error = parse_declared_value(property, input, context)
                .expect_err(&format!("expected unsupported {property:?} {input:?}"));
            assert_eq!(
                error.kind,
                ValueErrorKind::Unsupported,
                "{input:?}: {error}"
            );
            assert_eq!(error.property, property.as_str());
            assert!(
                error.message.contains(property.as_str())
                    && error.message.contains(input),
                "expected property and keyword in {:?}",
                error.message
            );
        }
    }
}

#[test]
fn grid_content_align_cascade_are_not_inherited_and_use_forced_states() {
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
        <div id="inline" style="justify-content: center; align-content: flex-end"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { justify-content: flex-end; align-content: center; }
        #duplicate { justify-content: center; justify-content: space-around; align-content: flex-end; align-content: space-between; }
        #important { justify-content: space-evenly !important; align-content: stretch !important; }
        #important { justify-content: center; align-content: flex-end; }
        #important-late { justify-content: center; }
        #important-late { align-content: center !important; }
        #specificity { justify-content: flex-end; align-content: flex-end; }
        div#specificity { justify-content: space-evenly; align-content: center; }
        #var-value { --j: space-around; --a: flex-end; justify-content: var(--j); align-content: var(--a); }
        #var-fallback { justify-content: var(--missing, center); align-content: var(--missing, space-evenly); }
        #inline { justify-content: flex-end; align-content: flex-start; }
        #state { justify-content: flex-start; align-content: flex-start; }
        #state:hover { justify-content: center; align-content: space-evenly; }
        #state:focus { justify-content: flex-end; align-content: flex-end; }
        #state:active { justify-content: stretch; align-content: stretch; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported grid alignment must not report unsupported_property"
    );

    assert_justify(&compilation, "root", JustifyContent::FlexStart);
    assert_align_content(&compilation, "root", AlignContent::FlexStart);
    assert_justify(&compilation, "parent", JustifyContent::FlexEnd);
    assert_align_content(&compilation, "parent", AlignContent::Center);
    for id in ["child", "grand", "state-child"] {
        assert_justify(&compilation, id, JustifyContent::FlexStart);
        assert_align_content(&compilation, id, AlignContent::FlexStart);
    }
    assert_justify(&compilation, "duplicate", JustifyContent::SpaceAround);
    assert_align_content(&compilation, "duplicate", AlignContent::SpaceBetween);
    assert_justify(&compilation, "important", JustifyContent::SpaceEvenly);
    assert_align_content(&compilation, "important", AlignContent::Stretch);
    assert_justify(&compilation, "important-late", JustifyContent::Center);
    assert_align_content(&compilation, "important-late", AlignContent::Center);
    assert_justify(&compilation, "specificity", JustifyContent::SpaceEvenly);
    assert_align_content(&compilation, "specificity", AlignContent::Center);
    assert_justify(&compilation, "var-value", JustifyContent::SpaceAround);
    assert_align_content(&compilation, "var-value", AlignContent::FlexEnd);
    assert_justify(&compilation, "var-fallback", JustifyContent::Center);
    assert_align_content(&compilation, "var-fallback", AlignContent::SpaceEvenly);
    assert_justify(&compilation, "inline", JustifyContent::Center);
    assert_align_content(&compilation, "inline", AlignContent::FlexEnd);
    assert_justify(&compilation, "state", JustifyContent::FlexStart);
    assert_align_content(&compilation, "state", AlignContent::FlexStart);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.justify_content, JustifyContent::FlexStart);
    assert_eq!(inherited.align_content, AlignContent::FlexStart);

    for (state, justify, align_content) in [
        (
            InteractionState::Hover,
            JustifyContent::Center,
            AlignContent::SpaceEvenly,
        ),
        (
            InteractionState::Focus,
            JustifyContent::FlexEnd,
            AlignContent::FlexEnd,
        ),
        (
            InteractionState::Active,
            JustifyContent::Stretch,
            AlignContent::Stretch,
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
        assert_justify(&forced_compilation, "state", justify);
        assert_align_content(&forced_compilation, "state", align_content);
        assert_justify(&forced_compilation, "state-child", JustifyContent::FlexStart);
        assert_align_content(&forced_compilation, "state-child", AlignContent::FlexStart);
    }
}

#[test]
fn grid_content_align_reports_typed_diagnostics_and_falls_back() {
    let invalid_cases = [
        (
            "invalid-justify-multi",
            PropertyId::JustifyContent,
            "start end",
            "expected a justify-content keyword",
        ),
        (
            "invalid-justify-length",
            PropertyId::JustifyContent,
            "10px",
            "expected a justify-content keyword",
        ),
        (
            "invalid-justify-calc",
            PropertyId::JustifyContent,
            "calc(1px + 2px)",
            "expected a justify-content keyword",
        ),
        (
            "invalid-align-multi",
            PropertyId::AlignContent,
            "center flex-end",
            "expected an align-content keyword",
        ),
        (
            "invalid-align-number",
            PropertyId::AlignContent,
            "10px",
            "expected an align-content keyword",
        ),
    ];
    let unsupported_cases = [
        (
            "unsupported-justify-inherit",
            PropertyId::JustifyContent,
            "inherit",
            "justify-content: inherit",
        ),
        (
            "unsupported-justify-unknown",
            PropertyId::JustifyContent,
            "baseline",
            "justify-content: baseline",
        ),
        (
            "unsupported-align-left",
            PropertyId::AlignContent,
            "left",
            "align-content: left",
        ),
        (
            "unsupported-align-inherit",
            PropertyId::AlignContent,
            "inherit",
            "align-content: inherit",
        ),
        (
            "unsupported-align-unknown",
            PropertyId::AlignContent,
            "foo",
            "align-content: foo",
        ),
    ];
    let mut markup = String::from("<div id=\"inline-bad\" style=\"justify-content: center; justify-content: start end\"></div>\n");
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, property, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        let (fallback, property_name) = match property {
            PropertyId::JustifyContent => ("flex-end", "justify-content"),
            PropertyId::AlignContent => ("center", "align-content"),
            other => panic!("unexpected property {other:?}"),
        };
        css.push_str(&format!(
            "#{id} {{ {property_name}: {fallback}; {property_name}: {value}; }}\n"
        ));
    }
    css.push_str(
        "#var-missing { justify-content: center; justify-content: var(--missing); align-content: flex-end; align-content: var(--missing); }\n",
    );
    markup.push_str("<div id=\"var-missing\"></div>\n");
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported alignment properties must not report unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, property, _, message_part) in invalid_cases {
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
        match property {
            PropertyId::JustifyContent => assert_justify(&compilation, id, JustifyContent::FlexEnd),
            PropertyId::AlignContent => assert_align_content(&compilation, id, AlignContent::Center),
            other => panic!("unexpected property {other:?}"),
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
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        match property {
            PropertyId::JustifyContent => assert_justify(&compilation, id, JustifyContent::FlexEnd),
            PropertyId::AlignContent => assert_align_content(&compilation, id, AlignContent::Center),
            other => panic!("unexpected property {other:?}"),
        }
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline
            .message
            .contains("expected a justify-content keyword"),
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
    assert_justify(&compilation, "inline-bad", JustifyContent::Center);

    let missing = compilation
        .diagnostics
        .iter()
        .find(|diagnostic| {
            diagnostic.selector.as_deref() == Some("#var-missing")
                && diagnostic.code == DiagnosticCode::UndefinedCustomProperty
        })
        .unwrap_or_else(|| panic!("missing undefined custom property diagnostic: {:?}", compilation.diagnostics.as_slice()));
    assert!(missing.message.contains("--missing"), "{missing:?}");
    // Two undefined var() declarations replace the fallback property value? No:
    // a var() that fails resolution leaves the previous cascade value.
    assert_justify(&compilation, "var-missing", JustifyContent::Center);
    assert_align_content(&compilation, "var-missing", AlignContent::FlexEnd);
}

#[test]
fn forced_state_grid_content_align_changes_layout() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; justify-content: flex-start; align-content: flex-start; }
        .item { width: 20px; height: 10px; }
        #grid:hover { justify-content: center; align-content: center; }
        #grid:focus { justify-content: flex-end; align-content: flex-end; }
        #grid:active { justify-content: space-between; align-content: space-between; }
    "#;
    let normal = compile_html(markup, css);
    assert!(normal.diagnostics.is_empty(), "{:?}", normal.diagnostics.as_slice());
    assert_position(&normal, "a", 0.0, 0.0);
    assert_position(&normal, "b", 50.0, 0.0);
    assert_position(&normal, "c", 0.0, 30.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = compile_html_states(markup, css, &hover);
    assert!(hovered.diagnostics.is_empty(), "{:?}", hovered.diagnostics.as_slice());
    assert_justify(&hovered, "grid", JustifyContent::Center);
    assert_align_content(&hovered, "grid", AlignContent::Center);
    assert_position(&hovered, "a", 55.0, 25.0);
    assert_position(&hovered, "b", 105.0, 25.0);
    assert_position(&hovered, "c", 55.0, 55.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("grid", InteractionState::Focus);
    let focused = compile_html_states(markup, css, &focus);
    assert!(focused.diagnostics.is_empty(), "{:?}", focused.diagnostics.as_slice());
    assert_justify(&focused, "grid", JustifyContent::FlexEnd);
    assert_align_content(&focused, "grid", AlignContent::FlexEnd);
    assert_position(&focused, "a", 110.0, 50.0);
    assert_position(&focused, "b", 160.0, 50.0);
    assert_position(&focused, "c", 110.0, 80.0);

    let mut active = ForcedStates::new();
    active.insert_state("grid", InteractionState::Active);
    let activated = compile_html_states(markup, css, &active);
    assert!(activated.diagnostics.is_empty(), "{:?}", activated.diagnostics.as_slice());
    assert_justify(&activated, "grid", JustifyContent::SpaceBetween);
    assert_align_content(&activated, "grid", AlignContent::SpaceBetween);
    assert_position(&activated, "a", 0.0, 0.0);
    assert_position(&activated, "b", 160.0, 0.0);
    assert_position(&activated, "c", 0.0, 80.0);
}

#[test]
fn grid_content_align_default_output_and_auto_height_stay_identical() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 60px 60px; column-gap: 10px; }
        .item { height: 20px; }
    "#;
    let default = compile_html(markup, base);
    let starts = compile_html(
        markup,
        &format!(
            "{base}\n#grid {{ justify-content: flex-start; align-content: flex-start; }}"
        ),
    );
    let normals = compile_html(
        markup,
        &format!("{base}\n#grid {{ justify-content: normal; align-content: normal; }}"),
    );
    let auto_height_center = compile_html(
        markup,
        &format!("{base}\n#grid {{ align-content: center; }}"),
    );
    for compilation in [&default, &starts, &normals, &auto_height_center] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
    }
    let expected = layout_signature(&default);
    assert_eq!(layout_signature(&starts), expected);
    assert_eq!(layout_signature(&normals), expected);
    assert_eq!(layout_signature(&auto_height_center), expected);
    assert_position(&default, "a", 0.0, 0.0);
    assert_position(&default, "b", 70.0, 0.0);
    assert_position(&default, "c", 0.0, 20.0);
    assert_near(layout_box(&default, "grid").content.height, 40.0, "auto grid height");
}

#[test]
fn grid_content_align_does_not_shift_container_box() {
    let markup = r#"
        <div id="grid">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; box-sizing: content-box; width: 200px; height: 100px; padding: 10px; border: 2px solid #000; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; justify-content: center; align-content: center; }
        #grid > div { width: 10px; height: 10px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let grid = layout_box(&compilation, "grid");
    assert_near(grid.content.x, 12.0, "grid content x");
    assert_near(grid.content.y, 12.0, "grid content y");
    assert_near(grid.content.width, 200.0, "grid content width");
    assert_near(grid.content.height, 100.0, "grid content height");
    assert_near(grid.padding_box().x, 2.0, "padding box x");
    assert_near(grid.padding_box().y, 2.0, "padding box y");
    assert_near(grid.padding_box().width, 220.0, "padding box width");
    assert_near(grid.padding_box().height, 120.0, "padding box height");
    assert_near(grid.border_box().x, 0.0, "border box x");
    assert_near(grid.border_box().y, 0.0, "border box y");
    assert_near(grid.border_box().width, 224.0, "border box width");
    assert_near(grid.border_box().height, 124.0, "border box height");
    // Columns: 40 + 40 + 10 = 90 used, 110 free, center offset 55.
    // Rows: 20 + 20 + 10 = 50 used, 50 free, center offset 25.
    assert_position(&compilation, "a", 12.0 + 55.0, 12.0 + 25.0);
    assert_position(&compilation, "b", 12.0 + 55.0 + 50.0, 12.0 + 25.0);
    assert_position(&compilation, "c", 12.0 + 55.0, 12.0 + 55.0);
    assert_position(&compilation, "d", 12.0 + 105.0, 12.0 + 55.0);
}

#[test]
fn grid_justify_content_aligns_fixed_and_auto_tracks_for_all_keywords() {
    let fixed_css = |keyword: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 220px; grid-template-columns: 50px 70px; column-gap: 10px; justify-content: {keyword}; }}
            #a, #b {{ height: 10px; }}
            "#
        )
    };
    for (keyword, ax, bx) in [
        ("flex-start", 0.0, 60.0),
        ("start", 0.0, 60.0),
        ("left", 0.0, 60.0),
        ("normal", 0.0, 60.0),
        ("stretch", 0.0, 60.0),
        ("flex-end", 90.0, 150.0),
        ("end", 90.0, 150.0),
        ("right", 90.0, 150.0),
        ("center", 45.0, 105.0),
        ("space-between", 0.0, 150.0),
        ("space-around", 22.5, 127.5),
        ("space-evenly", 30.0, 120.0),
    ] {
        let compilation = compile_html(two_item_grid(), &fixed_css(keyword));
        assert!(
            compilation.diagnostics.is_empty(),
            "{keyword}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_position(&compilation, "a", ax, 0.0);
        assert_position(&compilation, "b", bx, 0.0);
        assert_size(&compilation, "a", 50.0, 10.0);
        assert_size(&compilation, "b", 70.0, 10.0);
        assert_near(layout_box(&compilation, "grid").content.width, 220.0, "fixed grid width");
    }

    let auto_css = |keyword: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 200px; grid-template-columns: auto auto; column-gap: 10px; justify-content: {keyword}; }}
            #a {{ width: 30px; height: 10px; }}
            #b {{ width: 40px; height: 10px; }}
            "#
        )
    };
    for (keyword, ax, bx) in [
        ("flex-start", 0.0, 40.0),
        ("start", 0.0, 40.0),
        ("left", 0.0, 40.0),
        ("normal", 0.0, 40.0),
        // The 120px of extra space adds 60px to each track. Both items
        // retain their declared widths.
        ("stretch", 0.0, 100.0),
        ("flex-end", 120.0, 160.0),
        ("end", 120.0, 160.0),
        ("right", 120.0, 160.0),
        ("center", 60.0, 100.0),
        ("space-between", 0.0, 160.0),
        ("space-around", 30.0, 130.0),
        ("space-evenly", 40.0, 120.0),
    ] {
        let compilation = compile_html(two_item_grid(), &auto_css(keyword));
        assert!(
            compilation.diagnostics.is_empty(),
            "{keyword}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_position(&compilation, "a", ax, 0.0);
        assert_position(&compilation, "b", bx, 0.0);
        assert_size(&compilation, "a", 30.0, 10.0);
        assert_size(&compilation, "b", 40.0, 10.0);
        assert_near(layout_box(&compilation, "grid").content.width, 200.0, "auto grid width");
    }

    // fr tracks consume the remaining width, so alignment has no leftover
    // space and all keywords leave the fr grid at its start positions.
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let fr_css = |keyword: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 200px; grid-template-columns: 40px 1fr 30px; column-gap: 10px; justify-content: {keyword}; }}
            .item {{ width: 10px; height: 10px; }}
            "#
        )
    };
    for keyword in [
        "flex-start",
        "flex-end",
        "center",
        "space-between",
        "space-around",
        "space-evenly",
        "stretch",
    ] {
        let compilation = compile_html(markup, &fr_css(keyword));
        assert!(compilation.diagnostics.is_empty(), "{keyword}: {:?}", compilation.diagnostics.as_slice());
        assert_position(&compilation, "a", 0.0, 0.0);
        assert_position(&compilation, "b", 50.0, 0.0);
        assert_position(&compilation, "c", 170.0, 0.0);
        assert_size(&compilation, "a", 10.0, 10.0);
    }

    // A 0fr track keeps zero width; leftover width still aligns around it.
    let zero_fr = compile_html(
        two_item_grid(),
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 0fr 50px; column-gap: 10px; justify-content: center; }
        #a, #b { width: 10px; height: 10px; }
        "#,
    );
    assert!(zero_fr.diagnostics.is_empty(), "{:?}", zero_fr.diagnostics.as_slice());
    // Used = 0 + 50 + 10 = 60; free = 140; center offset = 70.
    assert_position(&zero_fr, "a", 70.0, 0.0);
    assert_position(&zero_fr, "b", 80.0, 0.0);
}

#[test]
fn grid_stretch_adds_to_intrinsic_column_widths_and_sizes_spans() {
    let markup = r#"
        <div id="grid">
            <div id="a"><div id="inner"></div></div>
            <div id="fixed"></div>
            <div id="b"></div>
            <div id="wide"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 240px; grid-template-columns: auto 25% auto;
                grid-auto-rows: 20px; column-gap: 10px; }
        #inner { width: 40px; }
        #b { width: 20px; justify-self: end; }
        #wide { grid-column: span 3; }
        #grid:hover { place-content: start stretch; }
    "#;
    let initial = compile_html(markup, css);
    assert!(initial.diagnostics.is_empty(), "{:?}", initial.diagnostics.as_slice());
    assert_size(&initial, "a", 40.0, 20.0);
    assert_size(&initial, "wide", 140.0, 20.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let stretched = compile_html_states(markup, css, &hover);
    assert!(stretched.diagnostics.is_empty(), "{:?}", stretched.diagnostics.as_slice());
    // The two auto tracks grow from 40 and 20 to 90 and 70 respectively.
    assert_size(&stretched, "a", 90.0, 20.0);
    assert_position(&stretched, "fixed", 100.0, 0.0);
    assert_size(&stretched, "fixed", 60.0, 20.0);
    assert_position(&stretched, "b", 220.0, 0.0);
    assert_position(&stretched, "wide", 0.0, 20.0);
    assert_size(&stretched, "wide", 240.0, 20.0);
}

#[test]
fn grid_stretch_includes_implicit_columns_and_preserves_fixed_tracks() {
    let markup = r#"
        <div id="grid"><div id="a"></div><div id="fixed"></div><div id="b"></div></div>
    "#;
    for flow in ["column", "column dense"] {
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 201px; grid-auto-flow: {flow};
                    grid-template-columns: auto; grid-auto-columns: 30px auto;
                    grid-template-rows: 20px; column-gap: 10px; justify-content: stretch; }}
            "#
        );
        let grid = compile_html(markup, &css);
        assert!(grid.diagnostics.is_empty(), "{flow}: {:?}", grid.diagnostics.as_slice());
        assert_size(&grid, "a", 75.5, 20.0);
        assert_position(&grid, "fixed", 85.5, 0.0);
        assert_size(&grid, "fixed", 30.0, 20.0);
        assert_position(&grid, "b", 125.5, 0.0);
        assert_size(&grid, "b", 75.5, 20.0);
    }
}

#[test]
fn place_content_stretch_grows_both_grid_axes_and_keeps_flex_start_packing() {
    let grid = compile_html(
        two_item_grid(),
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 210px; height: 60px; column-gap: 10px;
                grid-template-columns: min-content max-content; place-content: stretch; }
        "#,
    );
    assert!(grid.diagnostics.is_empty(), "{:?}", grid.diagnostics.as_slice());
    assert_size(&grid, "a", 100.0, 60.0);
    assert_position(&grid, "b", 110.0, 0.0);
    assert_size(&grid, "b", 100.0, 60.0);

    let flex = compile_html(
        two_item_grid(),
        r#"
        html, body { margin: 0; }
        #grid { display: flex; width: 210px; column-gap: 10px; place-content: stretch; }
        .item { width: 30px; height: 10px; }
        "#,
    );
    assert!(flex.diagnostics.is_empty(), "{:?}", flex.diagnostics.as_slice());
    assert_position(&flex, "b", 40.0, 0.0);
    assert_size(&flex, "b", 30.0, 10.0);
}

#[test]
fn grid_stretch_uses_only_remaining_space_after_fractions_and_never_shrinks() {
    for (width, second_track, bx, bw) in [
        (200, "1fr", 50.0, 150.0),
        (200, "0fr", 200.0, 0.0),
        (70, "40px", 50.0, 40.0),
    ] {
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: {width}px; grid-template-columns: auto {second_track};
                    grid-template-rows: 20px; column-gap: 10px; justify-content: stretch; }}
            #a {{ width: 40px; }}
            "#
        );
        let grid = compile_html(two_item_grid(), &css);
        assert!(grid.diagnostics.is_empty(), "{second_track}: {:?}", grid.diagnostics.as_slice());
        assert_position(&grid, "a", 0.0, 0.0);
        assert_size(&grid, "a", 40.0, 20.0);
        assert_position(&grid, "b", bx, 0.0);
        assert_size(&grid, "b", bw, 20.0);
    }
}

#[test]
fn grid_justify_content_spans_and_implicit_tracks_include_alignment_spacing() {
    let markup = r#"
        <div id="grid">
            <div id="wide"></div>
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let span_css = |keyword: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 220px; grid-template-columns: 50px 50px; column-gap: 10px; grid-auto-rows: 30px; justify-content: {keyword}; }}
            #wide {{ grid-column: span 2; height: 20px; }}
            .item {{ width: 20px; height: 10px; }}
            "#
        )
    };
    let start = compile_html(markup, &span_css("flex-start"));
    assert!(start.diagnostics.is_empty(), "{:?}", start.diagnostics.as_slice());
    assert_size(&start, "wide", 110.0, 20.0);
    assert_position(&start, "a", 0.0, 30.0);
    assert_position(&start, "b", 60.0, 30.0);

    let between = compile_html(markup, &span_css("space-between"));
    assert!(between.diagnostics.is_empty(), "{:?}", between.diagnostics.as_slice());
    // Columns: 50 + 50 + 10 base gap, 110 free all inserted between tracks.
    assert_size(&between, "wide", 220.0, 20.0);
    assert_position(&between, "wide", 0.0, 0.0);
    assert_position(&between, "a", 0.0, 30.0);
    assert_position(&between, "b", 170.0, 30.0);

    // Column flow grows one implicit column using grid-auto-columns;
    // alignment applies to explicit plus implicit tracks.
    let explicit_and_implicit = compile_html(
        two_item_grid(),
        r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-template-columns: 40px; grid-auto-columns: 30px; column-gap: 10px; justify-content: center; }
        #a, #b { height: 10px; }
        "#,
    );
    assert!(explicit_and_implicit.diagnostics.is_empty(), "{:?}", explicit_and_implicit.diagnostics.as_slice());
    // Used = 40 + 30 + 10 = 80; free = 120; center offset = 60.
    assert_position(&explicit_and_implicit, "a", 60.0, 0.0);
    assert_position(&explicit_and_implicit, "b", 110.0, 0.0);
    assert_size(&explicit_and_implicit, "a", 40.0, 10.0);
    assert_size(&explicit_and_implicit, "b", 30.0, 10.0);

    // Column flow cycles grid-auto-columns across implicit columns (30, 40, 30).
    let column_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let implicit_column_flow = compile_html(
        column_markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-auto-columns: 30px 40px; column-gap: 10px; justify-content: space-evenly; }
        .item { height: 10px; }
        "#,
    );
    assert!(implicit_column_flow.diagnostics.is_empty(), "{:?}", implicit_column_flow.diagnostics.as_slice());
    // Used = 30 + 40 + 30 + 2*10 = 120; free = 80; between = 80 / 4 = 20.
    assert_position(&implicit_column_flow, "a", 20.0, 0.0);
    assert_position(&implicit_column_flow, "b", 80.0, 0.0);
    assert_position(&implicit_column_flow, "c", 150.0, 0.0);
    assert_size(&implicit_column_flow, "a", 30.0, 10.0);
    assert_size(&implicit_column_flow, "b", 40.0, 10.0);
    assert_size(&implicit_column_flow, "c", 30.0, 10.0);
}

#[test]
fn grid_align_content_keywords_definite_height_percent_fr_auto_rows_and_auto_noop() {
    let markup = two_item_grid();
    let fixed_css = |keyword: &str, height: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 200px; {height} grid-template-rows: 20px 30px; row-gap: 10px; align-content: {keyword}; }}
            #a, #b {{ width: 20px; height: 10px; }}
            "#
        )
    };
    for (keyword, ay, by) in [
        ("flex-start", 0.0, 30.0),
        ("start", 0.0, 30.0),
        ("normal", 0.0, 30.0),
        ("stretch", 0.0, 30.0),
        ("flex-end", 100.0, 130.0),
        ("end", 100.0, 130.0),
        ("center", 50.0, 80.0),
        ("space-between", 0.0, 130.0),
        ("space-around", 25.0, 105.0),
        (
            "space-evenly",
            100.0 / 3.0,
            20.0 + 10.0 + 2.0 * (100.0 / 3.0),
        ),
    ] {
        let compilation = compile_html(markup, &fixed_css(keyword, "height: 160px;"));
        assert!(
            compilation.diagnostics.is_empty(),
            "{keyword}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_position(&compilation, "a", 0.0, ay);
        assert_position(&compilation, "b", 0.0, by);
        assert_near(layout_box(&compilation, "grid").content.height, 160.0, "definite grid height");
        // Also verify auto height is a no-op for the same keyword.
        let auto = compile_html(markup, &fixed_css(keyword, ""));
        assert!(auto.diagnostics.is_empty(), "auto {keyword}: {:?}", auto.diagnostics.as_slice());
        assert_position(&auto, "a", 0.0, 0.0);
        assert_position(&auto, "b", 0.0, 30.0);
        assert_near(layout_box(&auto, "grid").content.height, 60.0, "auto grid height");
    }

    // Percentage rows resolve against the definite height before alignment.
    let percent = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 200px; grid-template-rows: 25% 30px; row-gap: 10px; align-content: flex-end; }
        #a, #b { width: 20px; height: 10px; }
        "#,
    );
    assert!(percent.diagnostics.is_empty(), "{:?}", percent.diagnostics.as_slice());
    // Rows 50 + 30 + gap 10 = 90 used; free 110; flex-end start 110.
    assert_position(&percent, "a", 0.0, 110.0);
    assert_position(&percent, "b", 0.0, 170.0);

    // fr rows consume the definite free height, leaving no alignment space.
    let fr = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 200px; grid-template-rows: 1fr 50px; row-gap: 10px; align-content: center; }
        #a, #b { width: 20px; height: 10px; }
        "#,
    );
    assert!(fr.diagnostics.is_empty(), "{:?}", fr.diagnostics.as_slice());
    // fr row = 200 - 50 - 10 = 140; row0 at 0, row1 at 150.
    assert_position(&fr, "a", 0.0, 0.0);
    assert_position(&fr, "b", 0.0, 150.0);

    // Auto rows use intrinsic item heights (20 and 30) and align in the
    // definite container height.
    let auto_rows = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 160px; grid-template-rows: auto auto; row-gap: 10px; align-content: flex-end; }
        #a { width: 20px; height: 20px; }
        #b { width: 20px; height: 30px; }
        "#,
    );
    assert!(auto_rows.diagnostics.is_empty(), "{:?}", auto_rows.diagnostics.as_slice());
    assert_position(&auto_rows, "a", 0.0, 100.0);
    assert_position(&auto_rows, "b", 0.0, 130.0);
    assert_near(layout_box(&auto_rows, "grid").content.height, 160.0, "auto-row grid height");
}

#[test]
fn grid_align_content_min_height_and_stretch_auto_rows() {
    let markup = two_item_grid();
    let min_height_center = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; min-height: 120px; grid-template-rows: 20px 30px; row-gap: 10px; align-content: center; }
        #a, #b { width: 20px; height: 20px; }
        "#,
    );
    assert!(min_height_center.diagnostics.is_empty(), "{:?}", min_height_center.diagnostics.as_slice());
    // Used rows 60 in 120 min-height; free 60; center offset 30.
    assert_position(&min_height_center, "a", 0.0, 30.0);
    assert_position(&min_height_center, "b", 0.0, 60.0);
    assert_near(layout_box(&min_height_center, "grid").content.height, 120.0, "min-height grid");

    let stretch_min = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; min-height: 150px; grid-template-columns: 100px; grid-template-rows: auto auto; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; }
        #b { height: 30px; }
        "#,
    );
    assert!(stretch_min.diagnostics.is_empty(), "{:?}", stretch_min.diagnostics.as_slice());
    // Auto rows 20 and 30 + gap 10 = 60 used; free 90 split equally (+45).
    assert_position(&stretch_min, "a", 0.0, 0.0);
    assert_position(&stretch_min, "b", 0.0, 75.0);
    assert_near(layout_box(&stretch_min, "grid").content.height, 150.0, "stretched min-height grid");

    let stretch_height = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 150px; grid-template-columns: 100px; grid-template-rows: auto auto; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; }
        #b { height: 30px; }
        "#,
    );
    assert!(stretch_height.diagnostics.is_empty(), "{:?}", stretch_height.diagnostics.as_slice());
    assert_position(&stretch_height, "a", 0.0, 0.0);
    assert_position(&stretch_height, "b", 0.0, 75.0);
    assert_near(layout_box(&stretch_height, "grid").content.height, 150.0, "stretched height grid");

    let stretch_fixed = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 150px; grid-template-rows: 20px 30px; row-gap: 10px; align-content: stretch; }
        #a, #b { width: 20px; height: 10px; }
        "#,
    );
    assert!(stretch_fixed.diagnostics.is_empty(), "{:?}", stretch_fixed.diagnostics.as_slice());
    // No auto rows to stretch: stretch behaves as start.
    assert_position(&stretch_fixed, "a", 0.0, 0.0);
    assert_position(&stretch_fixed, "b", 0.0, 30.0);

    let stretch_mixed = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 160px; grid-template-rows: auto 20px; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; }
        #b { height: 10px; }
        "#,
    );
    assert!(stretch_mixed.diagnostics.is_empty(), "{:?}", stretch_mixed.diagnostics.as_slice());
    // Auto row 20 becomes 130 (all 110 free space); fixed row stays 20.
    assert_position(&stretch_mixed, "a", 0.0, 0.0);
    assert_position(&stretch_mixed, "b", 0.0, 140.0);

    let stretch_auto_height = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-rows: auto auto; row-gap: 10px; align-content: stretch; }
        #a { height: 20px; }
        #b { height: 30px; }
        "#,
    );
    assert!(stretch_auto_height.diagnostics.is_empty(), "{:?}", stretch_auto_height.diagnostics.as_slice());
    // Auto height has no free block space, so stretch is a no-op.
    assert_position(&stretch_auto_height, "a", 0.0, 0.0);
    assert_position(&stretch_auto_height, "b", 0.0, 30.0);
    assert_near(layout_box(&stretch_auto_height, "grid").content.height, 60.0, "auto stretch height");
}

#[test]
fn grid_content_align_overflow_falls_back_to_start_for_all_keywords() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let css = |justify: &str, align_content: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 200px; height: 80px; grid-template-columns: 120px 120px; grid-template-rows: 40px 50px; column-gap: 10px; row-gap: 10px; justify-content: {justify}; align-content: {align_content}; }}
            .item {{ width: 20px; height: 10px; }}
            "#
        )
    };
    let base_css = css("flex-start", "flex-start");
    let expected = layout_signature(&compile_html(markup, &base_css));
    let keywords = [
        "flex-start",
        "flex-end",
        "center",
        "space-between",
        "space-around",
        "space-evenly",
        "normal",
        "stretch",
    ];
    for keyword in keywords {
        let justify = compile_html(markup, &css(keyword, "flex-start"));
        assert!(justify.diagnostics.is_empty(), "justify {keyword}: {:?}", justify.diagnostics.as_slice());
        assert_eq!(layout_signature(&justify), expected, "justify {keyword}");
        assert_position(&justify, "a", 0.0, 0.0);
        assert_position(&justify, "b", 130.0, 0.0);
        assert_position(&justify, "c", 0.0, 50.0);
        assert_position(&justify, "d", 130.0, 50.0);

        let align_content = compile_html(markup, &css("flex-start", keyword));
        assert!(
            align_content.diagnostics.is_empty(),
            "align {keyword}: {:?}",
            align_content.diagnostics.as_slice()
        );
        assert_eq!(layout_signature(&align_content), expected, "align {keyword}");
        assert_position(&align_content, "a", 0.0, 0.0);
        assert_position(&align_content, "b", 130.0, 0.0);
        assert_position(&align_content, "c", 0.0, 50.0);
        assert_position(&align_content, "d", 130.0, 50.0);
    }
}

#[test]
fn grid_content_align_all_auto_flow_modes_and_order_dense_placement() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let row_css = |flow: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; grid-auto-flow: {flow}; width: 200px; height: 120px; grid-template-columns: 40px 40px; grid-template-rows: 30px 20px; column-gap: 10px; row-gap: 10px; justify-content: flex-end; align-content: flex-end; }}
            .item {{ width: 20px; height: 10px; }}
            "#
        )
    };
    for flow in ["row", "row dense"] {
        let compilation = compile_html(markup, &row_css(flow));
        assert!(compilation.diagnostics.is_empty(), "{flow}: {:?}", compilation.diagnostics.as_slice());
        // Columns 90 used in 200 => offset 110, second at 160.
        // Rows 60 used in 120 => offset 60, second at 100.
        assert_position(&compilation, "a", 110.0, 60.0);
        assert_position(&compilation, "b", 160.0, 60.0);
        assert_position(&compilation, "c", 110.0, 100.0);
        assert_position(&compilation, "d", 160.0, 100.0);
    }

    let column_css = |flow: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; grid-auto-flow: {flow}; width: 200px; height: 120px; grid-template-rows: 30px 20px; grid-template-columns: 40px; grid-auto-columns: 40px; column-gap: 10px; row-gap: 10px; justify-content: space-between; align-content: center; }}
            .item {{ width: 20px; height: 10px; }}
            "#
        )
    };
    for flow in ["column", "column dense"] {
        let compilation = compile_html(markup, &column_css(flow));
        assert!(compilation.diagnostics.is_empty(), "{flow}: {:?}", compilation.diagnostics.as_slice());
        // Columns 90 used in 200 => free 110 inserted between tracks.
        // Rows 60 used in 120 => center offset 30, second at 70.
        assert_position(&compilation, "a", 0.0, 30.0);
        assert_position(&compilation, "b", 0.0, 70.0);
        assert_position(&compilation, "c", 160.0, 30.0);
        assert_position(&compilation, "d", 160.0, 70.0);
    }

    // Order-modified dense packing fills the row0 col2 hole while sparse
    // packing keeps the cursor on row1; alignment offsets apply to both.
    let dense_markup = r#"
        <div id="grid">
            <div id="r"></div>
            <div id="q"></div>
            <div id="p"></div>
        </div>
    "#;
    let dense_css = |flow: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; grid-auto-flow: {flow}; width: 200px; height: 100px; grid-template-columns: 40px 40px 40px; column-gap: 10px; grid-auto-rows: 20px; row-gap: 10px; justify-content: center; align-content: flex-end; }}
            #grid > div {{ height: 10px; }}
            #p {{ order: 0; grid-column: span 2; }}
            #q {{ order: 1; grid-column: span 2; }}
            #r {{ order: 2; }}
            "#
        )
    };
    // Columns: 140 used in 200 => center offset 30, tracks at 30, 80, 130.
    // Rows: two 20px rows + gap 10 = 50 used in 100 => flex-end offset 50,
    // second row at 80.
    let dense = compile_html(dense_markup, &dense_css("row dense"));
    assert!(dense.diagnostics.is_empty(), "{:?}", dense.diagnostics.as_slice());
    assert_position(&dense, "p", 30.0, 50.0);
    assert_size(&dense, "p", 90.0, 10.0);
    assert_position(&dense, "q", 30.0, 80.0);
    assert_size(&dense, "q", 90.0, 10.0);
    assert_position(&dense, "r", 130.0, 50.0);
    assert_size(&dense, "r", 40.0, 10.0);
    assert_near(layout_box(&dense, "grid").content.height, 100.0, "dense grid height");

    let sparse = compile_html(dense_markup, &dense_css("row"));
    assert!(sparse.diagnostics.is_empty(), "{:?}", sparse.diagnostics.as_slice());
    assert_position(&sparse, "p", 30.0, 50.0);
    assert_position(&sparse, "q", 30.0, 80.0);
    assert_position(&sparse, "r", 130.0, 80.0);
    assert_size(&sparse, "r", 40.0, 10.0);
}

#[test]
fn grid_content_align_nested_grid_flex_and_non_container_noop() {
    let markup = r#"
        <div id="outer">
            <div id="inner">
                <div id="ia" class="inner-item"></div>
                <div id="ib" class="inner-item"></div>
            </div>
            <div id="flex"><div id="fc" class="flex-item"></div></div>
        </div>
        <div id="block"><div id="block-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #outer { display: grid; width: 240px; height: 160px; grid-template-columns: 100px 80px; grid-template-rows: 60px 40px; column-gap: 10px; row-gap: 10px; justify-content: flex-end; align-content: center; }
        #inner { display: grid; grid-template-columns: 20px 20px; grid-template-rows: 15px 15px; column-gap: 10px; row-gap: 5px; justify-content: space-evenly; align-content: center; }
        .inner-item { width: 5px; height: 5px; }
        #ib { grid-column: 2 / 3; grid-row: 2 / 3; }
        #flex { display: flex; grid-column: 1 / 2; grid-row: 2 / 3; justify-content: flex-end; align-items: flex-start; }
        #fc { width: 20px; height: 10px; }
        #block { width: 200px; height: 100px; justify-content: center; align-content: center; }
        #block-child { width: 20px; height: 10px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    // Outer columns: 190 used in 240 => flex-end offset 50, col1 at 160.
    // Outer rows: 110 used in 160 => center offset 25, row1 at 95.
    assert_near(layout_box(&compilation, "outer").content.height, 160.0, "outer height");
    // Inner grid receives the outer cell hint 100x60; its own alignment
    // applies inside that cell: columns used 50 => even offset 50/3;
    // rows used 35 in 60 => center offset 12.5.
    let inner_x = 50.0 + 50.0 / 3.0;
    let inner_y = 25.0 + 12.5;
    assert_position(&compilation, "inner", 50.0, 25.0);
    assert_size(&compilation, "inner", 100.0, 60.0);
    assert_position(&compilation, "ia", inner_x, inner_y);
    let second_col_x = 50.0 + 50.0 / 3.0 + 20.0 + 10.0 + 50.0 / 3.0;
    let second_row_y = 25.0 + 12.5 + 15.0 + 5.0;
    assert_position(&compilation, "ib", second_col_x, second_row_y);
    assert_size(&compilation, "ia", 5.0, 5.0);
    assert_size(&compilation, "ib", 5.0, 5.0);

    // The flex item sits in outer row1 col0 (50, 95) with a 100x40 cell hint.
    assert_position(&compilation, "flex", 50.0, 95.0);
    assert_size(&compilation, "flex", 100.0, 40.0);
    assert_position(&compilation, "fc", 50.0 + 80.0, 95.0);
    assert_size(&compilation, "fc", 20.0, 10.0);

    // Non-flex/grid block ignores both alignment properties.
    let block = layout_box(&compilation, "block");
    assert_near(block.content.y, 160.0, "block after outer");
    assert_near(block.content.width, 200.0, "block width");
    assert_near(block.content.height, 100.0, "block height");
    assert_position(&compilation, "block-child", 0.0, 160.0);
}

#[test]
fn grid_content_align_column_flow_justify_and_align_across_modes_are_covered() {
    // Extra parser acceptance without diagnostics for both properties on a
    // non-grid container keeps the computed value exposed but layout-neutral.
    let markup = r#"
        <div id="block"><div id="child"></div></div>
        <div id="flex"><div id="f" class="item"></div><div id="g" class="item"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #block { display: block; width: 200px; height: 100px; justify-content: center; align-content: flex-end; }
        #child { width: 20px; height: 10px; }
        #flex { display: flex; width: 200px; height: 40px; justify-content: space-evenly; align-content: space-evenly; }
        .item { width: 20px; height: 10px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_justify(&compilation, "block", JustifyContent::Center);
    assert_align_content(&compilation, "block", AlignContent::FlexEnd);
    assert_position(&compilation, "child", 0.0, 0.0);
    assert_justify(&compilation, "flex", JustifyContent::SpaceEvenly);
    assert_align_content(&compilation, "flex", AlignContent::SpaceEvenly);
    // Flex row: free = 200 - 40 = 160; space-evenly between = 160 / 3.
    // The flex container follows the 100px block, so item y is 100.
    assert_position(&compilation, "f", 160.0 / 3.0, 100.0);
    assert_position(&compilation, "g", 160.0 / 3.0 * 2.0 + 20.0, 100.0);
}
