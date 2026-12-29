//! M40 CSS `visibility` v1: keyword parsing and typed diagnostics,
//! inheritance and descendant `visible` overrides in both directions,
//! cascade/specificity/!important/var()/forced states, layout geometry
//! identity versus `visible`, and distinctness from `display: none`.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size, ValueContext,
    ValueErrorKind, Visibility,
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

fn parse_visibility(input: &str, context: ValueContext) -> Visibility {
    match parse_declared_value(PropertyId::Visibility, input, context) {
        Ok(PropertyValue::Visibility(value)) => value,
        Ok(other) => panic!("expected visibility for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid visibility {input:?}, got {error}"),
    }
}

fn assert_visibility(compilation: &Compilation, id: &str, expected: Visibility) {
    let actual = style(compilation, id).visibility;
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
fn visibility_parses_keywords_and_reports_typed_diagnostics() {
    assert!(is_supported_property("visibility"));
    assert_eq!(
        PropertyId::from_name("visibility"),
        Some(PropertyId::Visibility)
    );
    assert_eq!(PropertyId::Visibility.as_str(), "visibility");

    let default = ValueContext::default();
    for (input, expected) in [
        ("visible", Visibility::Visible),
        ("VISIBLE", Visibility::Visible),
        ("Visible", Visibility::Visible),
        ("  hidden  ", Visibility::Hidden),
        ("hidden", Visibility::Hidden),
        ("HIDDEN", Visibility::Hidden),
        ("HiDdEn", Visibility::Hidden),
    ] {
        assert_eq!(parse_visibility(input, default), expected, "{input:?}");
    }

    for input in ["", "   ", "12px", "visible hidden", "hidden !important"] {
        let error = parse_declared_value(PropertyId::Visibility, input, default)
            .expect_err(&format!("expected invalid visibility {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "visibility", "{input:?}");
        assert!(
            error.message.contains("expected a visibility keyword"),
            "{input:?}: {:?}",
            error.message
        );
    }

    for (input, message_part) in [
        (
            "collapse",
            "visibility: collapse is outside the supported subset",
        ),
        (
            "COLLAPSE",
            "visibility: collapse is outside the supported subset",
        ),
        ("inherit", "visibility: inherit is outside the supported subset"),
        ("initial", "outside the supported subset"),
        ("unset", "outside the supported subset"),
        ("revert", "outside the supported subset"),
        ("none", "outside the supported subset"),
    ] {
        let error = parse_declared_value(PropertyId::Visibility, input, default)
            .expect_err(&format!("expected unsupported visibility {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "visibility", "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn visibility_diagnostics_are_typed_and_fall_back_to_prior_values() {
    let invalid_cases = [
        ("invalid-number", "12px", "expected a visibility keyword"),
        (
            "invalid-multi",
            "visible hidden",
            "expected a visibility keyword",
        ),
        (
            "invalid-function",
            "calc(1px)",
            "expected a visibility keyword",
        ),
    ];
    let unsupported_cases = [
        (
            "unsupported-collapse",
            "collapse",
            "visibility: collapse is outside the supported subset",
        ),
        ("unsupported-inherit", "inherit", "outside the supported subset"),
        ("unsupported-initial", "initial", "outside the supported subset"),
        ("unsupported-unset", "unset", "outside the supported subset"),
        ("unsupported-revert", "revert", "outside the supported subset"),
        ("unsupported-none", "none", "outside the supported subset"),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"visibility: hidden; visibility: 2px\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, _, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ visibility: hidden; visibility: {value}; }}\n",
            value = invalid_cases
                .iter()
                .chain(unsupported_cases.iter())
                .find(|(case_id, _, _)| case_id == id)
                .map(|(_, value, _)| *value)
                .expect("case value")
        ));
    }
    css.push_str("#fallthrough { visibility: hidden; visibility: collapse; visibility: visible; }\n");
    markup.push_str("<div id=\"fallthrough\"></div>\n");
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "visibility must be recognized as supported: {:?}",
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
        assert_visibility(&compilation, id, Visibility::Hidden);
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
        assert_visibility(&compilation, id, Visibility::Hidden);
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline.message.contains("expected a visibility keyword"),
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
    assert_visibility(&compilation, "inline-bad", Visibility::Hidden);

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_visibility(&compilation, "fallthrough", Visibility::Visible);
}

#[test]
fn visibility_inherits_overrides_cascades_and_uses_forced_states() {
    let html = r#"
        <div id="root"></div>
        <div id="parent">
            <div id="child"><div id="grand"></div></div>
            <div id="child-visible">
                <div id="grand-visible-in-hidden"><div id="rehidden"></div></div>
            </div>
        </div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="specificity"></div>
        <div id="var-hidden"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="visibility: hidden"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { visibility: hidden; }
        #child-visible { visibility: visible; }
        #rehidden { visibility: hidden; }
        #duplicate { visibility: hidden; visibility: visible; }
        #important { visibility: visible !important; }
        #important { visibility: hidden; }
        #specificity { visibility: visible; }
        div#specificity { visibility: hidden; }
        #var-hidden { --v: hidden; visibility: var(--v); }
        #var-fallback { visibility: var(--missing, visible); }
        #inline { visibility: visible; }
        #state { visibility: visible; }
        #state:hover { visibility: hidden; }
        #state:focus { visibility: hidden; }
        #state:active { visibility: hidden; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_eq!(ComputedStyle::initial().visibility, Visibility::Visible);
    assert_eq!(ComputedStyle::default().visibility, Visibility::Visible);
    assert_visibility(&compilation, "root", Visibility::Visible);
    assert_visibility(&compilation, "parent", Visibility::Hidden);
    assert_visibility(&compilation, "child", Visibility::Hidden);
    assert_visibility(&compilation, "grand", Visibility::Hidden);
    assert_visibility(&compilation, "child-visible", Visibility::Visible);
    assert_visibility(&compilation, "grand-visible-in-hidden", Visibility::Visible);
    assert_visibility(&compilation, "rehidden", Visibility::Hidden);
    assert_visibility(&compilation, "duplicate", Visibility::Visible);
    assert_visibility(&compilation, "important", Visibility::Visible);
    assert_visibility(&compilation, "specificity", Visibility::Hidden);
    assert_visibility(&compilation, "var-hidden", Visibility::Hidden);
    assert_visibility(&compilation, "var-fallback", Visibility::Visible);
    assert_visibility(&compilation, "inline", Visibility::Hidden);
    assert_visibility(&compilation, "state", Visibility::Visible);
    assert_visibility(&compilation, "state-child", Visibility::Visible);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.visibility, Visibility::Hidden);
    let overridden = ComputedStyle::inherited_from(style(&compilation, "child-visible"));
    assert_eq!(overridden.visibility, Visibility::Visible);

    for state in [
        InteractionState::Hover,
        InteractionState::Focus,
        InteractionState::Active,
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_visibility(&forced_compilation, "state", Visibility::Hidden);
        assert_visibility(&forced_compilation, "state-child", Visibility::Hidden);
        assert_visibility(&forced_compilation, "child-visible", Visibility::Visible);
    }
}

#[test]
fn visibility_layout_geometry_matches_visible_and_differs_from_display_none() {
    let html = r#"
        <div id="flow">
            <span id="flow-text">Visible layout text</span>
        </div>
        <div id="after"></div>
        <div id="absolute-parent">
            <div id="absolute"></div>
        </div>
    "#;
    let base_css = r#"
        html, body { margin: 0; }
        #flow { width: 200px; height: 60px; padding: 5px; border: 3px solid #000000; font-family: 'Noto Sans'; font-size: 16px; }
        #flow-text { font-size: 16px; }
        #after { width: 200px; height: 30px; }
        #absolute-parent { position: relative; width: 200px; height: 80px; }
        #absolute { position: absolute; left: 10px; top: 12px; width: 50px; height: 20px; }
    "#;
    let visible_css = format!("{base_css}\n");
    let hidden_css = format!(
        "{base_css}\n#flow, #after, #absolute {{ visibility: hidden; }}\n"
    );
    let display_none_css = format!("{base_css}\n#flow {{ display: none; }}\n");

    let visible = compile_html(html, &visible_css);
    let hidden = compile_html(html, &hidden_css);
    let display_none = compile_html(html, &display_none_css);
    assert!(visible.diagnostics.is_empty(), "{:?}", visible.diagnostics.as_slice());
    assert!(hidden.diagnostics.is_empty(), "{:?}", hidden.diagnostics.as_slice());
    assert!(display_none.diagnostics.is_empty(), "{:?}", display_none.diagnostics.as_slice());

    assert_visibility(&hidden, "flow", Visibility::Hidden);
    assert_visibility(&hidden, "flow-text", Visibility::Hidden);
    assert_visibility(&hidden, "after", Visibility::Hidden);
    assert_visibility(&hidden, "absolute", Visibility::Hidden);
    assert_visibility(&visible, "flow", Visibility::Visible);

    assert_eq!(
        layout_signature(&visible),
        layout_signature(&hidden),
        "visibility: hidden must keep identical layout geometry"
    );

    let visible_flow = layout_box(&visible, "flow").border_box();
    let hidden_flow = layout_box(&hidden, "flow").border_box();
    assert_eq!(hidden_flow.width, visible_flow.width);
    assert_eq!(hidden_flow.height, visible_flow.height);
    let visible_after = layout_box(&visible, "after").content;
    let hidden_after = layout_box(&hidden, "after").content;
    let display_none_after = layout_box(&display_none, "after").content;
    assert_eq!(hidden_after.y, visible_after.y);
    assert_eq!(hidden_after.x, visible_after.x);
    assert_eq!(hidden_after.height, visible_after.height);
    assert!(
        display_none_after.y < hidden_after.y,
        "display: none must remove layout space while visibility: hidden keeps it"
    );
    let visible_absolute = layout_box(&visible, "absolute").border_box();
    let hidden_absolute = layout_box(&hidden, "absolute").border_box();
    assert_eq!(hidden_absolute.x, visible_absolute.x);
    assert_eq!(hidden_absolute.y, visible_absolute.y);
    assert_eq!(hidden_absolute.width, visible_absolute.width);
    assert_eq!(hidden_absolute.height, visible_absolute.height);
}
