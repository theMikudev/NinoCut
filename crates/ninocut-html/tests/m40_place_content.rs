//! M40 CSS `place-content` shorthand v1: one/two-keyword expansion to
//! `align-content` + `justify-content`, case-insensitivity, all keyword
//! combinations, typed diagnostics and fallback (no partial application),
//! CSS-wide keywords, var()/fallback, cascade/!important/specificity/inline
//! and forced states, serialization/inheritance, default layout identity,
//! grid container alignment on both axes, definite/auto height, stretch,
//! column flow, flex multi-line behavior, and non-flex/grid no-op.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, AlignContent, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, JustifyContent, LayoutBox, NodeId, PropertyId, Size,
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

#[test]
fn place_content_parses_one_and_two_keyword_forms_and_serializes() {
    assert!(is_supported_property("place-content"));
    assert_eq!(PropertyId::from_name("place-content"), None);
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

    let single_cases = [
        ("normal", AlignContent::FlexStart, JustifyContent::FlexStart),
        (
            "flex-start",
            AlignContent::FlexStart,
            JustifyContent::FlexStart,
        ),
        ("start", AlignContent::FlexStart, JustifyContent::FlexStart),
        ("flex-end", AlignContent::FlexEnd, JustifyContent::FlexEnd),
        ("end", AlignContent::FlexEnd, JustifyContent::FlexEnd),
        ("center", AlignContent::Center, JustifyContent::Center),
        (
            "space-between",
            AlignContent::SpaceBetween,
            JustifyContent::SpaceBetween,
        ),
        (
            "space-around",
            AlignContent::SpaceAround,
            JustifyContent::SpaceAround,
        ),
        (
            "space-evenly",
            AlignContent::SpaceEvenly,
            JustifyContent::SpaceEvenly,
        ),
        ("stretch", AlignContent::Stretch, JustifyContent::Stretch),
    ];
    let mut markup = String::new();
    let mut css = String::from("html, body { margin: 0; }\n");
    for (index, (keyword, _, _)) in single_cases.iter().enumerate() {
        let id = format!("single-{index}");
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!("#{id} {{ place-content: {keyword}; }}\n"));
    }
    markup.push_str(
        "<div id=\"case-one\"></div>\n\
         <div id=\"case-two\"></div>\n\
         <div id=\"inline\" style=\"place-content: center right\"></div>\n",
    );
    css.push_str(
        "#case-one { place-content: CENTER; }\n\
         #case-two { place-content: SpAcE-BeTwEeN FlEx-EnD; }\n",
    );
    let compilation = compile_html(&markup, &css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported place-content must not report unsupported_property"
    );
    for (index, (keyword, align, justify)) in single_cases.iter().enumerate() {
        let id = format!("single-{index}");
        assert_align_content(&compilation, &id, *align);
        assert_justify(&compilation, &id, *justify);
        assert_eq!(
            layout_box(&compilation, &id).content.width,
            400.0,
            "{keyword} block width"
        );
    }
    assert_align_content(&compilation, "case-one", AlignContent::Center);
    assert_justify(&compilation, "case-one", JustifyContent::Center);
    assert_align_content(&compilation, "case-two", AlignContent::SpaceBetween);
    assert_justify(&compilation, "case-two", JustifyContent::FlexEnd);
    assert_align_content(&compilation, "inline", AlignContent::Center);
    assert_justify(&compilation, "inline", JustifyContent::FlexEnd);

    let serialized =
        serde_json::to_value(style(&compilation, "case-two")).expect("serialize style");
    assert_eq!(
        serialized.get("justify_content"),
        Some(&serde_json::json!("flex-end"))
    );
    assert_eq!(
        serialized.get("align_content"),
        Some(&serde_json::json!("space-between"))
    );
    assert!(
        serialized.get("place_content").is_none(),
        "place-content is shorthand-only and must not add a computed style field"
    );
    let restored: ComputedStyle =
        serde_json::from_value(serialized).expect("deserialize style");
    assert_eq!(restored.align_content, AlignContent::SpaceBetween);
    assert_eq!(restored.justify_content, JustifyContent::FlexEnd);

    let inherited = ComputedStyle::inherited_from(style(&compilation, "case-two"));
    assert_eq!(inherited.align_content, AlignContent::FlexStart);
    assert_eq!(inherited.justify_content, JustifyContent::FlexStart);

    let align_keywords = [
        ("normal", AlignContent::FlexStart),
        ("flex-start", AlignContent::FlexStart),
        ("start", AlignContent::FlexStart),
        ("flex-end", AlignContent::FlexEnd),
        ("end", AlignContent::FlexEnd),
        ("center", AlignContent::Center),
        ("space-between", AlignContent::SpaceBetween),
        ("space-around", AlignContent::SpaceAround),
        ("space-evenly", AlignContent::SpaceEvenly),
        ("stretch", AlignContent::Stretch),
    ];
    let justify_keywords = [
        ("normal", JustifyContent::FlexStart),
        ("flex-start", JustifyContent::FlexStart),
        ("start", JustifyContent::FlexStart),
        ("left", JustifyContent::FlexStart),
        ("flex-end", JustifyContent::FlexEnd),
        ("end", JustifyContent::FlexEnd),
        ("right", JustifyContent::FlexEnd),
        ("center", JustifyContent::Center),
        ("space-between", JustifyContent::SpaceBetween),
        ("space-around", JustifyContent::SpaceAround),
        ("space-evenly", JustifyContent::SpaceEvenly),
        ("stretch", JustifyContent::Stretch),
    ];
    let mut pair_markup = String::new();
    let mut pair_css = String::from("html, body { margin: 0; }\n");
    let mut pairs = Vec::new();
    for (align_index, (align_keyword, align)) in align_keywords.iter().enumerate() {
        for (justify_index, (justify_keyword, justify)) in justify_keywords.iter().enumerate() {
            let id = format!("pair-{align_index}-{justify_index}");
            pair_markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
            pair_css.push_str(&format!(
                "#{id} {{ place-content: {align_keyword} {justify_keyword}; }}\n"
            ));
            pairs.push((id, *align, *justify));
        }
    }
    let pairs_compilation = compile_html(&pair_markup, &pair_css);
    assert!(
        pairs_compilation.diagnostics.is_empty(),
        "unexpected pair diagnostics: {:?}",
        pairs_compilation.diagnostics.as_slice()
    );
    assert!(
        !pairs_compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported place-content pairs must not report unsupported_property"
    );
    for (id, align, justify) in pairs {
        assert_align_content(&pairs_compilation, &id, align);
        assert_justify(&pairs_compilation, &id, justify);
    }
}

#[test]
fn place_content_reports_typed_diagnostics_and_falls_back_without_partial_application() {
    let cases = [
        (
            "empty",
            "",
            DiagnosticCode::InvalidValue,
            "expected one or two keywords",
        ),
        (
            "inv-three",
            "start center end",
            DiagnosticCode::InvalidValue,
            "expected one or two keywords",
        ),
        (
            "inv-three-valid",
            "flex-end space-between center",
            DiagnosticCode::InvalidValue,
            "expected one or two keywords",
        ),
        (
            "inv-comma-space",
            "start, end",
            DiagnosticCode::InvalidValue,
            "expected a place-content keyword",
        ),
        (
            "inv-comma",
            "start,end",
            DiagnosticCode::InvalidValue,
            "expected a place-content keyword",
        ),
        (
            "inv-length",
            "10px",
            DiagnosticCode::InvalidValue,
            "expected a place-content keyword",
        ),
        (
            "inv-calc",
            "calc(1px + 2px)",
            DiagnosticCode::InvalidValue,
            "expected a place-content keyword",
        ),
        (
            "inv-function",
            "foo()",
            DiagnosticCode::InvalidValue,
            "expected a place-content keyword",
        ),
        (
            "uns-left",
            "left",
            DiagnosticCode::UnsupportedValue,
            "place-content: left",
        ),
        (
            "uns-right",
            "right",
            DiagnosticCode::UnsupportedValue,
            "place-content: right",
        ),
        (
            "uns-inherit",
            "inherit",
            DiagnosticCode::UnsupportedValue,
            "place-content: inherit",
        ),
        (
            "uns-initial",
            "initial",
            DiagnosticCode::UnsupportedValue,
            "place-content: initial",
        ),
        (
            "uns-unset",
            "unset",
            DiagnosticCode::UnsupportedValue,
            "place-content: unset",
        ),
        (
            "uns-revert",
            "revert",
            DiagnosticCode::UnsupportedValue,
            "place-content: revert",
        ),
        (
            "uns-revert-layer",
            "revert-layer",
            DiagnosticCode::UnsupportedValue,
            "place-content: revert-layer",
        ),
        (
            "uns-foo",
            "foo",
            DiagnosticCode::UnsupportedValue,
            "place-content: foo",
        ),
        (
            "uns-auto",
            "auto",
            DiagnosticCode::UnsupportedValue,
            "place-content: auto",
        ),
        (
            "uns-baseline",
            "baseline",
            DiagnosticCode::UnsupportedValue,
            "place-content: baseline",
        ),
        (
            "uns-align-left",
            "left center",
            DiagnosticCode::UnsupportedValue,
            "place-content: left",
        ),
        (
            "uns-justify-foo",
            "start foo",
            DiagnosticCode::UnsupportedValue,
            "place-content: foo",
        ),
        (
            "uns-justify-baseline",
            "center baseline",
            DiagnosticCode::UnsupportedValue,
            "place-content: baseline",
        ),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"align-content: center; justify-content: flex-end; place-content: start foo\"></div>\n\
         <div id=\"initial-fallback\"></div>\n\
         <div id=\"var-missing\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _, _) in cases {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ align-content: center; justify-content: flex-end; place-content: {value}; }}\n"
        ));
    }
    css.push_str(
        "#initial-fallback { place-content: center end foo; }\n\
         #var-missing { align-content: center; justify-content: flex-end; place-content: var(--missing); }\n",
    );
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "supported place-content must not report unsupported_property: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, code, message_part) in cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, code, "{selector}: {diagnostic:?}");
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{selector}: {diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{selector}: {diagnostic:?}");
        assert_align_content(&compilation, id, AlignContent::Center);
        assert_justify(&compilation, id, JustifyContent::FlexEnd);
    }

    let initial = diagnostic_for(&compilation, "#initial-fallback");
    assert_eq!(
        initial.code,
        DiagnosticCode::InvalidValue,
        "{initial:?}"
    );
    assert!(
        initial.message.contains("expected one or two keywords"),
        "{initial:?}"
    );
    assert_align_content(&compilation, "initial-fallback", AlignContent::FlexStart);
    assert_justify(&compilation, "initial-fallback", JustifyContent::FlexStart);

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::UnsupportedValue, "{inline:?}");
    assert!(
        inline.message.contains("place-content: foo"),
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
    assert_align_content(&compilation, "inline-bad", AlignContent::Center);
    assert_justify(&compilation, "inline-bad", JustifyContent::FlexEnd);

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
    assert_align_content(&compilation, "var-missing", AlignContent::Center);
    assert_justify(&compilation, "var-missing", JustifyContent::FlexEnd);
}

#[test]
fn place_content_cascade_is_not_inherited_and_uses_forced_states() {
    let html = r#"
        <div id="root"></div>
        <div id="parent"><div id="child"><div id="grand"></div></div></div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="important-late"></div>
        <div id="important-longhand"></div>
        <div id="specificity"></div>
        <div id="var-value"></div>
        <div id="var-pair"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="place-content: center right"></div>
        <div id="sh-override"></div>
        <div id="sh-later"></div>
        <div id="sh-one-then-longhand"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { place-content: flex-end space-evenly; }
        #duplicate { place-content: center; place-content: space-between space-around; }
        #important { place-content: center space-between !important; }
        #important { align-content: flex-end; justify-content: flex-start; }
        #important-late { place-content: flex-end space-around; }
        #important-late { justify-content: center !important; }
        #important-longhand { place-content: space-around center !important; align-content: flex-end !important; }
        #specificity { place-content: flex-end center; }
        div#specificity { place-content: space-evenly flex-start; }
        #var-value { --a: space-between; --j: flex-end; place-content: var(--a) var(--j); }
        #var-pair { --pair: center space-evenly; place-content: var(--pair); }
        #var-fallback { place-content: var(--missing, start left); }
        #inline { place-content: flex-start flex-end; }
        #sh-override { place-content: center space-between; align-content: flex-end; justify-content: flex-start; }
        #sh-later { align-content: flex-end; justify-content: flex-start; place-content: space-around center; }
        #sh-one-then-longhand { place-content: center; align-content: flex-end; }
        #state { place-content: flex-start; }
        #state:hover { place-content: center space-evenly; }
        #state:focus { place-content: flex-end flex-start; }
        #state:active { place-content: stretch space-between; }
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
        "supported place-content must not report unsupported_property"
    );

    assert_align_content(&compilation, "root", AlignContent::FlexStart);
    assert_justify(&compilation, "root", JustifyContent::FlexStart);
    assert_align_content(&compilation, "parent", AlignContent::FlexEnd);
    assert_justify(&compilation, "parent", JustifyContent::SpaceEvenly);
    for id in ["child", "grand", "state-child"] {
        assert_align_content(&compilation, id, AlignContent::FlexStart);
        assert_justify(&compilation, id, JustifyContent::FlexStart);
    }
    assert_align_content(&compilation, "duplicate", AlignContent::SpaceBetween);
    assert_justify(&compilation, "duplicate", JustifyContent::SpaceAround);
    assert_align_content(&compilation, "important", AlignContent::Center);
    assert_justify(&compilation, "important", JustifyContent::SpaceBetween);
    assert_align_content(&compilation, "important-late", AlignContent::FlexEnd);
    assert_justify(&compilation, "important-late", JustifyContent::Center);
    assert_align_content(&compilation, "important-longhand", AlignContent::FlexEnd);
    assert_justify(&compilation, "important-longhand", JustifyContent::Center);
    assert_align_content(&compilation, "specificity", AlignContent::SpaceEvenly);
    assert_justify(&compilation, "specificity", JustifyContent::FlexStart);
    assert_align_content(&compilation, "var-value", AlignContent::SpaceBetween);
    assert_justify(&compilation, "var-value", JustifyContent::FlexEnd);
    assert_align_content(&compilation, "var-pair", AlignContent::Center);
    assert_justify(&compilation, "var-pair", JustifyContent::SpaceEvenly);
    assert_align_content(&compilation, "var-fallback", AlignContent::FlexStart);
    assert_justify(&compilation, "var-fallback", JustifyContent::FlexStart);
    // Inline style wins over the #inline rule: center right.
    assert_align_content(&compilation, "inline", AlignContent::Center);
    assert_justify(&compilation, "inline", JustifyContent::FlexEnd);
    assert_align_content(&compilation, "sh-override", AlignContent::FlexEnd);
    assert_justify(&compilation, "sh-override", JustifyContent::FlexStart);
    assert_align_content(&compilation, "sh-later", AlignContent::SpaceAround);
    assert_justify(&compilation, "sh-later", JustifyContent::Center);
    assert_align_content(&compilation, "sh-one-then-longhand", AlignContent::FlexEnd);
    assert_justify(&compilation, "sh-one-then-longhand", JustifyContent::Center);
    assert_align_content(&compilation, "state", AlignContent::FlexStart);
    assert_justify(&compilation, "state", JustifyContent::FlexStart);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.align_content, AlignContent::FlexStart);
    assert_eq!(inherited.justify_content, JustifyContent::FlexStart);

    for (state, align_content, justify) in [
        (
            InteractionState::Hover,
            AlignContent::Center,
            JustifyContent::SpaceEvenly,
        ),
        (
            InteractionState::Focus,
            AlignContent::FlexEnd,
            JustifyContent::FlexStart,
        ),
        (
            InteractionState::Active,
            AlignContent::Stretch,
            JustifyContent::SpaceBetween,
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
        assert_align_content(&forced_compilation, "state", align_content);
        assert_justify(&forced_compilation, "state", justify);
        assert_align_content(
            &forced_compilation,
            "state-child",
            AlignContent::FlexStart,
        );
        assert_justify(&forced_compilation, "state-child", JustifyContent::FlexStart);
    }
}

#[test]
fn place_content_aligns_grid_tracks_on_both_axes() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let cases = [
        ("flex-start", 0.0, 0.0, 50.0, 0.0, 0.0, 30.0),
        ("normal", 0.0, 0.0, 50.0, 0.0, 0.0, 30.0),
        ("start", 0.0, 0.0, 50.0, 0.0, 0.0, 30.0),
        ("stretch", 0.0, 0.0, 50.0, 0.0, 0.0, 30.0),
        ("center", 55.0, 25.0, 105.0, 25.0, 55.0, 55.0),
        ("flex-end", 110.0, 50.0, 160.0, 50.0, 110.0, 80.0),
        ("end", 110.0, 50.0, 160.0, 50.0, 110.0, 80.0),
        ("space-between", 0.0, 0.0, 160.0, 0.0, 0.0, 80.0),
        (
            "space-around",
            27.5,
            12.5,
            132.5,
            12.5,
            27.5,
            67.5,
        ),
        (
            "space-evenly",
            36.6667,
            16.6667,
            123.3334,
            16.6667,
            36.6667,
            63.3334,
        ),
        ("flex-end flex-start", 0.0, 50.0, 50.0, 50.0, 0.0, 80.0),
        ("center space-between", 0.0, 25.0, 160.0, 25.0, 0.0, 55.0),
        ("start left", 0.0, 0.0, 50.0, 0.0, 0.0, 30.0),
        ("center right", 110.0, 25.0, 160.0, 25.0, 110.0, 55.0),
        (
            "space-around space-evenly",
            36.6667,
            12.5,
            123.3334,
            12.5,
            36.6667,
            67.5,
        ),
    ];
    for (value, ax, ay, bx, by, cx, cy) in cases {
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            #grid {{ display: grid; width: 200px; height: 100px; grid-template-columns: 40px 40px; grid-template-rows: 20px 20px; column-gap: 10px; row-gap: 10px; place-content: {value}; }}
            .item {{ width: 10px; height: 10px; }}
            "#
        );
        let compilation = compile_html(markup, &css);
        assert!(
            compilation.diagnostics.is_empty(),
            "{value}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_position(&compilation, "a", ax, ay);
        assert_position(&compilation, "b", bx, by);
        assert_position(&compilation, "c", cx, cy);
        assert_size(&compilation, "a", 10.0, 10.0);
        assert_near(
            layout_box(&compilation, "grid").content.height,
            100.0,
            &format!("{value} grid height"),
        );
    }

    let stretch_markup = r#"
        <div id="grid"><div id="a"></div><div id="b"></div></div>
    "#;
    let stretch_height = compile_html(
        stretch_markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 150px; grid-template-columns: 100px; grid-template-rows: auto auto; row-gap: 10px; place-content: stretch; }
        #a { height: 20px; }
        #b { height: 30px; }
        "#,
    );
    assert!(
        stretch_height.diagnostics.is_empty(),
        "{:?}",
        stretch_height.diagnostics.as_slice()
    );
    assert_position(&stretch_height, "a", 0.0, 0.0);
    assert_position(&stretch_height, "b", 0.0, 75.0);
    assert_near(
        layout_box(&stretch_height, "grid").content.height,
        150.0,
        "definite stretch grid",
    );

    let stretch_fixed = compile_html(
        stretch_markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 150px; grid-template-rows: 20px 30px; row-gap: 10px; place-content: stretch; }
        #a, #b { width: 20px; height: 10px; }
        "#,
    );
    assert!(
        stretch_fixed.diagnostics.is_empty(),
        "{:?}",
        stretch_fixed.diagnostics.as_slice()
    );
    assert_position(&stretch_fixed, "a", 0.0, 0.0);
    assert_position(&stretch_fixed, "b", 0.0, 30.0);

    let auto_height = compile_html(
        markup,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 40px 40px; column-gap: 10px; place-content: center; }
        .item { width: 10px; height: 10px; }
        "#,
    );
    assert!(
        auto_height.diagnostics.is_empty(),
        "{:?}",
        auto_height.diagnostics.as_slice()
    );
    // Columns center (free 110 -> offset 55); auto height keeps align-content a no-op.
    assert_position(&auto_height, "a", 55.0, 0.0);
    assert_position(&auto_height, "b", 105.0, 0.0);
    assert_position(&auto_height, "c", 55.0, 10.0);
    assert_near(
        layout_box(&auto_height, "grid").content.height,
        20.0,
        "auto-height grid",
    );

    let column_flow = compile_html(
        r#"
        <div id="grid"><div id="a"></div><div id="b"></div></div>
        "#,
        r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 20px; grid-template-rows: 20px; grid-template-columns: 40px; grid-auto-columns: 30px; column-gap: 10px; place-content: center; }
        #a, #b { width: 10px; height: 10px; }
        "#,
    );
    assert!(
        column_flow.diagnostics.is_empty(),
        "{:?}",
        column_flow.diagnostics.as_slice()
    );
    // Used columns = 40 + 30 + 10 = 80; free = 120; center offset = 60.
    assert_position(&column_flow, "a", 60.0, 0.0);
    assert_position(&column_flow, "b", 110.0, 0.0);
}

#[test]
fn place_content_default_output_stays_layout_identical() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
        <div id="flex">
            <div id="f" class="flex-item"></div>
            <div id="g" class="flex-item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 60px 60px; column-gap: 10px; }
        .item { height: 20px; }
        #flex { display: flex; width: 120px; }
        .flex-item { width: 40px; height: 20px; }
    "#;
    let default = compile_html(markup, base);
    let normal = compile_html(
        markup,
        &format!("{base}\n#grid {{ place-content: normal; }} #flex {{ place-content: normal; }}"),
    );
    let flex_start = compile_html(
        markup,
        &format!(
            "{base}\n#grid {{ place-content: flex-start flex-start; }} #flex {{ place-content: flex-start; }}"
        ),
    );
    let explicit = compile_html(
        markup,
        &format!(
            "{base}\n#grid {{ align-content: flex-start; justify-content: flex-start; }} #flex {{ align-content: flex-start; justify-content: flex-start; }}"
        ),
    );
    for compilation in [&default, &normal, &flex_start, &explicit] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
    }
    let expected = layout_signature(&default);
    assert_eq!(layout_signature(&normal), expected);
    assert_eq!(layout_signature(&flex_start), expected);
    assert_eq!(layout_signature(&explicit), expected);
    assert_position(&default, "a", 0.0, 0.0);
    assert_position(&default, "b", 70.0, 0.0);
    assert_position(&default, "c", 0.0, 20.0);
    assert_position(&default, "f", 0.0, 40.0);
    assert_position(&default, "g", 40.0, 40.0);
}

#[test]
fn place_content_flex_multi_line_behavior_and_non_flex_grid_noop() {
    let flex_markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let flex_css = |value: &str| {
        format!(
            r#"
            html, body {{ margin: 0; }}
            #flex {{ display: flex; flex-wrap: wrap; width: 120px; height: 100px; column-gap: 10px; row-gap: 5px; place-content: {value}; }}
            .item {{ width: 40px; height: 20px; }}
            "#
        )
    };
    let centered = compile_html(flex_markup, &flex_css("center space-between"));
    assert!(
        centered.diagnostics.is_empty(),
        "{:?}",
        centered.diagnostics.as_slice()
    );
    // Line 0 holds a+b (free 30 -> space-between), line 1 holds c at start.
    // Two lines total 45px in 100px height; align-content center starts at 27.5.
    assert_position(&centered, "a", 0.0, 27.5);
    assert_position(&centered, "b", 80.0, 27.5);
    assert_position(&centered, "c", 0.0, 52.5);

    let around = compile_html(flex_markup, &flex_css("flex-end space-around"));
    assert!(
        around.diagnostics.is_empty(),
        "{:?}",
        around.diagnostics.as_slice()
    );
    // flex-end starts lines at 55; space-around gives a 7.5 offset on line 0 and 40 on line 1.
    assert_position(&around, "a", 7.5, 55.0);
    assert_position(&around, "b", 72.5, 55.0);
    assert_position(&around, "c", 40.0, 80.0);

    let single_line = compile_html(
        r#"
        <div id="single"><div id="a" class="item"></div><div id="b" class="item"></div></div>
        "#,
        r#"
        html, body { margin: 0; }
        #single { display: flex; width: 120px; height: 100px; place-content: center; }
        .item { width: 40px; height: 20px; }
        "#,
    );
    assert!(
        single_line.diagnostics.is_empty(),
        "{:?}",
        single_line.diagnostics.as_slice()
    );
    // Single-line flex ignores align-content; free 120 - 80 - 10 gap = 30,
    // so center offsets by 15 and the gap sits between the 40px items.
    assert_position(&single_line, "a", 15.0, 0.0);
    assert_position(&single_line, "b", 65.0, 0.0);

    let block = compile_html(
        r#"
        <div id="block"><div id="child"></div></div>
        "#,
        r#"
        html, body { margin: 0; }
        #block { display: block; width: 200px; height: 100px; place-content: center space-between; }
        #child { width: 20px; height: 10px; }
        "#,
    );
    assert!(
        block.diagnostics.is_empty(),
        "{:?}",
        block.diagnostics.as_slice()
    );
    assert_align_content(&block, "block", AlignContent::Center);
    assert_justify(&block, "block", JustifyContent::SpaceBetween);
    assert_position(&block, "child", 0.0, 0.0);
    assert_near(layout_box(&block, "block").content.height, 100.0, "block height");
}
