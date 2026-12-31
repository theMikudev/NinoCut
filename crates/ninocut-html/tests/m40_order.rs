//! M40 CSS `order` v1: non-inherited signed i32 parsing, strict typed
//! diagnostics and fallback, cascade/specificity/!important/var()/forced
//! states, default behavior, flex layout sorting/reversal/wrapping/alignment,
//! grid order-modified placement with explicit areas, and non-flex/grid no-op.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size, ValueContext,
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
        (content.x - x).abs() < 0.01 && (content.y - y).abs() < 0.01,
        "html:{id}: expected position ({x}, {y}), got {:?}",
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

fn assert_order(compilation: &Compilation, id: &str, expected: i32) {
    let actual = style(compilation, id).order;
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
            format!(
                "{label}|{kind}|content={:?}|fragments={:?}",
                layout_box.content, layout_box.fragments
            )
        })
        .collect()
}

#[test]
fn order_parses_integers_and_reports_typed_diagnostics() {
    assert!(is_supported_property("order"));
    assert_eq!(PropertyId::from_name("order"), Some(PropertyId::Order));
    assert_eq!(PropertyId::Order.as_str(), "order");
    assert_eq!(ComputedStyle::default().order, 0);
    assert_eq!(ComputedStyle::initial().order, 0);

    let default = ValueContext::default();
    for (input, expected) in [
        ("0", 0),
        ("+0", 0),
        ("+2", 2),
        ("-1", -1),
        ("007", 7),
        ("2147483647", i32::MAX),
        ("-2147483648", i32::MIN),
        ("  -42  ", -42),
    ] {
        match parse_declared_value(PropertyId::Order, input, default) {
            Ok(PropertyValue::Order(value)) => assert_eq!(value, expected, "{input:?}"),
            Ok(other) => panic!("expected order for {input:?}, got {other:?}"),
            Err(error) => panic!("expected valid order {input:?}, got {error}"),
        }
    }

    for input in [
        "",
        "   ",
        "1.0",
        "1.5",
        "1e2",
        "12px",
        "50%",
        "1 2",
        "1 2 3",
        "1, 2",
        "2147483648",
        "-2147483649",
        "1 !important",
    ] {
        let error = parse_declared_value(PropertyId::Order, input, default)
            .expect_err(&format!("expected invalid order {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "order", "{input:?}");
    }
    for input in ["1.0", "1.5", "1e2", "2147483648", "-2147483649"] {
        let error = parse_declared_value(PropertyId::Order, input, default)
            .expect_err(&format!("expected invalid integer order {input:?}"));
        assert!(
            error
                .message
                .contains("requires a signed integer within the i32 range"),
            "{input:?}: {:?}",
            error.message
        );
    }
    for input in ["12px", "50%"] {
        let error = parse_declared_value(PropertyId::Order, input, default)
            .expect_err(&format!("expected invalid unit order {input:?}"));
        assert!(
            error.message.contains("does not accept percentages or units"),
            "{input:?}: {:?}",
            error.message
        );
    }
    for input in ["1 2", "1 2 3"] {
        let error = parse_declared_value(PropertyId::Order, input, default)
            .expect_err(&format!("expected invalid multi-token order {input:?}"));
        assert!(
            error.message.contains("accepts a single signed integer"),
            "{input:?}: {:?}",
            error.message
        );
    }

    for (input, message_part) in [
        ("inherit", "CSS-wide keyword is outside the supported subset"),
        ("initial", "CSS-wide keyword is outside the supported subset"),
        ("unset", "CSS-wide keyword is outside the supported subset"),
        ("revert", "CSS-wide keyword is outside the supported subset"),
        ("revert-layer", "CSS-wide keyword is outside the supported subset"),
        ("calc(1)", "order: calc() is outside the supported subset"),
        ("min(1, 2)", "order: min() is outside the supported subset"),
        ("var(--o)", "order: var() is outside the supported subset"),
        ("foo", "order: foo is outside the supported subset"),
        ("auto", "order: auto is outside the supported subset"),
    ] {
        let error = parse_declared_value(PropertyId::Order, input, default)
            .expect_err(&format!("expected unsupported order {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "order", "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn order_diagnostics_are_typed_and_fall_back_to_prior_values() {
    let invalid_cases = [
        (
            "invalid-float",
            "1.5",
            "order requires a signed integer within the i32 range",
        ),
        (
            "invalid-float-whole",
            "1.0",
            "order requires a signed integer within the i32 range",
        ),
        (
            "invalid-exponent",
            "1e2",
            "order requires a signed integer within the i32 range",
        ),
        (
            "invalid-unit",
            "12px",
            "order does not accept percentages or units",
        ),
        (
            "invalid-percent",
            "50%",
            "order does not accept percentages or units",
        ),
        (
            "invalid-multi",
            "1 2",
            "order accepts a single signed integer",
        ),
        (
            "invalid-overflow",
            "2147483648",
            "order requires a signed integer within the i32 range",
        ),
    ];
    let unsupported_cases = [
        (
            "unsupported-inherit",
            "inherit",
            "order: inherit CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-initial",
            "initial",
            "outside the supported subset",
        ),
        ("unsupported-unset", "unset", "outside the supported subset"),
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
            "order: calc() is outside the supported subset",
        ),
        (
            "unsupported-unknown",
            "foo",
            "order: foo is outside the supported subset",
        ),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"order: 4; order: 1.5\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!("#{id} {{ order: 7; order: {value}; }}\n"));
    }
    markup.push_str("<div id=\"initial-bad\"></div>\n<div id=\"initial-unsupported\"></div>\n<div id=\"fallthrough\"></div>\n");
    css.push_str(
        "#initial-bad { order: 1.5; }\n#initial-unsupported { order: inherit; }\n#fallthrough { order: 3; order: calc(1); order: -2; }\n",
    );
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "order must be recognized as supported: {:?}",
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
        assert_order(&compilation, id, 7);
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
        assert_order(&compilation, id, 7);
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline
            .message
            .contains("order requires a signed integer within the i32 range"),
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
    assert_order(&compilation, "inline-bad", 4);

    let initial_bad = diagnostic_for(&compilation, "#initial-bad");
    assert_eq!(
        initial_bad.code,
        DiagnosticCode::InvalidValue,
        "{initial_bad:?}"
    );
    assert_order(&compilation, "initial-bad", 0);

    let initial_unsupported = diagnostic_for(&compilation, "#initial-unsupported");
    assert_eq!(
        initial_unsupported.code,
        DiagnosticCode::UnsupportedValue,
        "{initial_unsupported:?}"
    );
    assert_order(&compilation, "initial-unsupported", 0);

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_order(&compilation, "fallthrough", -2);
}

#[test]
fn order_cascades_is_not_inherited_and_uses_forced_states() {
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
        <div id="inline" style="order: 10"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { order: 7; }
        #duplicate { order: 4; order: -2; }
        #important { order: 5 !important; }
        #important { order: 7; }
        #important-late { order: 2; }
        #important-late { order: -6 !important; }
        #specificity { order: 8; }
        div#specificity { order: -3; }
        #var-value { --o: 6; order: var(--o); }
        #var-fallback { order: var(--missing, -4); }
        #inline { order: 2; }
        #state { order: 1; }
        #state:hover { order: -1; }
        #state:focus { order: 2; }
        #state:active { order: 3; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_order(&compilation, "root", 0);
    assert_order(&compilation, "parent", 7);
    assert_order(&compilation, "child", 0);
    assert_order(&compilation, "grand", 0);
    assert_order(&compilation, "duplicate", -2);
    assert_order(&compilation, "important", 5);
    assert_order(&compilation, "important-late", -6);
    assert_order(&compilation, "specificity", -3);
    assert_order(&compilation, "var-value", 6);
    assert_order(&compilation, "var-fallback", -4);
    assert_order(&compilation, "inline", 10);
    assert_order(&compilation, "state", 1);
    assert_order(&compilation, "state-child", 0);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.order, 0);

    for (state, expected) in [
        (InteractionState::Hover, -1),
        (InteractionState::Focus, 2),
        (InteractionState::Active, 3),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_order(&forced_compilation, "state", expected);
        assert_order(&forced_compilation, "state-child", 0);
    }
}

#[test]
fn flex_order_sorts_stably_with_gap_and_reverses() {
    let markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        .item { width: 50px; height: 50px; }
        #a { order: 2; }
        #b { order: -1; }
        #c { order: 0; }
        #d { order: -1; }
    "#;
    let css = format!(
        "{base}\n#flex {{ display: flex; width: 400px; height: 50px; column-gap: 10px; }}"
    );
    let compilation = compile_html(markup, &css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    // Stable order-modified sequence: b(-1,index1), d(-1,index3), c(0,index2), a(2,index0).
    assert_position(&compilation, "b", 0.0, 0.0);
    assert_position(&compilation, "d", 60.0, 0.0);
    assert_position(&compilation, "c", 120.0, 0.0);
    assert_position(&compilation, "a", 180.0, 0.0);

    let reverse_css = format!(
        "{base}\n#flex {{ display: flex; flex-direction: row-reverse; width: 400px; height: 50px; column-gap: 10px; }}"
    );
    let reversed = compile_html(markup, &reverse_css);
    assert!(reversed.diagnostics.is_empty(), "{:?}", reversed.diagnostics.as_slice());
    // row-reverse reverses the order-modified sequence: a, c, d, b.
    assert_position(&reversed, "a", 0.0, 0.0);
    assert_position(&reversed, "c", 60.0, 0.0);
    assert_position(&reversed, "d", 120.0, 0.0);
    assert_position(&reversed, "b", 180.0, 0.0);

    let column_css = format!(
        "{base}\n#flex {{ display: flex; flex-direction: column; width: 100px; height: 400px; row-gap: 5px; }}"
    );
    let column = compile_html(markup, &column_css);
    assert!(column.diagnostics.is_empty(), "{:?}", column.diagnostics.as_slice());
    assert_position(&column, "b", 0.0, 0.0);
    assert_position(&column, "d", 0.0, 55.0);
    assert_position(&column, "c", 0.0, 110.0);
    assert_position(&column, "a", 0.0, 165.0);

    let column_reverse_css = format!(
        "{base}\n#flex {{ display: flex; flex-direction: column-reverse; width: 100px; height: 400px; row-gap: 5px; }}"
    );
    let column_reverse = compile_html(markup, &column_reverse_css);
    assert!(column_reverse.diagnostics.is_empty(), "{:?}", column_reverse.diagnostics.as_slice());
    assert_position(&column_reverse, "a", 0.0, 0.0);
    assert_position(&column_reverse, "c", 0.0, 55.0);
    assert_position(&column_reverse, "d", 0.0, 110.0);
    assert_position(&column_reverse, "b", 0.0, 165.0);
}

#[test]
fn flex_order_controls_wrapping_wrap_reverse_and_container_height() {
    let markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        .item { width: 50px; height: 20px; }
        #a { order: 2; }
        #b { order: -1; }
        #c { order: 0; }
        #d { order: -1; }
    "#;
    let css = format!(
        "{base}\n#flex {{ display: flex; flex-wrap: wrap; width: 120px; column-gap: 10px; row-gap: 5px; }}"
    );
    let compilation = compile_html(markup, &css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    // Sorted b,d,c,a; lines [b,d] and [c,a].
    assert_position(&compilation, "b", 0.0, 0.0);
    assert_position(&compilation, "d", 60.0, 0.0);
    assert_position(&compilation, "c", 0.0, 25.0);
    assert_position(&compilation, "a", 60.0, 25.0);
    let flex = layout_box(&compilation, "flex").content;
    assert!((flex.height - 45.0).abs() < 0.01, "unexpected flex height {flex:?}");

    let wrap_reverse_css = format!(
        "{base}\n#flex {{ display: flex; flex-wrap: wrap-reverse; width: 120px; column-gap: 10px; row-gap: 5px; }}"
    );
    let wrap_reverse = compile_html(markup, &wrap_reverse_css);
    assert!(wrap_reverse.diagnostics.is_empty(), "{:?}", wrap_reverse.diagnostics.as_slice());
    // wrap-reverse reverses line order: [c,a] above [b,d].
    assert_position(&wrap_reverse, "c", 0.0, 0.0);
    assert_position(&wrap_reverse, "a", 60.0, 0.0);
    assert_position(&wrap_reverse, "b", 0.0, 25.0);
    assert_position(&wrap_reverse, "d", 60.0, 25.0);

    let intrinsic_markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let intrinsic_css = r#"
        html, body { margin: 0; }
        #flex { display: flex; flex-wrap: wrap; width: 120px; }
        .item { height: 20px; }
        #a { width: 70px; order: 0; }
        #b { width: 40px; order: -1; }
        #c { width: 70px; order: 2; }
        #d { width: 40px; order: 1; }
    "#;
    let intrinsic = compile_html(intrinsic_markup, intrinsic_css);
    assert!(intrinsic.diagnostics.is_empty(), "{:?}", intrinsic.diagnostics.as_slice());
    // Sorted b(40,-1),a(70,0),d(40,1),c(70,2) wraps into two lines instead of
    // the unmodified document order a,b,c,d which would wrap into three.
    assert_position(&intrinsic, "b", 0.0, 0.0);
    assert_position(&intrinsic, "a", 40.0, 0.0);
    assert_position(&intrinsic, "d", 0.0, 20.0);
    assert_position(&intrinsic, "c", 40.0, 20.0);
    let intrinsic_flex = layout_box(&intrinsic, "flex").content;
    assert!(
        (intrinsic_flex.height - 40.0).abs() < 0.01,
        "order-modified wrap height should be 40, got {intrinsic_flex:?}"
    );
}

#[test]
fn flex_order_composes_with_justify_align_items_and_align_content() {
    let single_markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let single_css = r#"
        html, body { margin: 0; }
        #flex { display: flex; width: 300px; height: 60px; justify-content: flex-end; align-items: flex-end; }
        .item { width: 50px; }
        #a { height: 20px; order: 1; }
        #b { height: 40px; order: -1; }
    "#;
    let single = compile_html(single_markup, single_css);
    assert!(single.diagnostics.is_empty(), "{:?}", single.diagnostics.as_slice());
    // Sorted b,a; justify flex-end leaves 200px before the line, align-items
    // flex-end places the 20px item at the bottom of the 40px line.
    assert_position(&single, "b", 200.0, 0.0);
    assert_position(&single, "a", 250.0, 20.0);

    let multi_markup = r#"
        <div id="flex">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let multi_css = r#"
        html, body { margin: 0; }
        #flex { display: flex; flex-wrap: wrap; width: 120px; height: 100px; align-content: flex-end; column-gap: 10px; row-gap: 5px; }
        .item { width: 50px; height: 20px; }
        #a { order: 2; }
        #b { order: -1; }
        #c { order: 0; }
        #d { order: -1; }
    "#;
    let multi = compile_html(multi_markup, multi_css);
    assert!(multi.diagnostics.is_empty(), "{:?}", multi.diagnostics.as_slice());
    // Two lines total 45px in a 100px container; align-content flex-end starts at 55px.
    assert_position(&multi, "b", 0.0, 55.0);
    assert_position(&multi, "d", 60.0, 55.0);
    assert_position(&multi, "c", 0.0, 80.0);
    assert_position(&multi, "a", 60.0, 80.0);
}

#[test]
fn grid_order_controls_auto_placement_gaps_and_explicit_areas() {
    let auto_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let auto_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 320px; grid-template-columns: 100px 100px 100px; grid-template-rows: 50px 50px; column-gap: 10px; row-gap: 5px; }
        .item { width: 100px; height: 50px; }
        #a { order: 1; }
        #b { order: -2; }
        #c { order: 0; }
        #d { order: -2; }
    "#;
    let auto = compile_html(auto_markup, auto_css);
    assert!(auto.diagnostics.is_empty(), "{:?}", auto.diagnostics.as_slice());
    // Stable sorted sequence b(-2,index1), d(-2,index3), c(0,index2), a(1,index0).
    assert_position(&auto, "b", 0.0, 0.0);
    assert_position(&auto, "d", 110.0, 0.0);
    assert_position(&auto, "c", 220.0, 0.0);
    assert_position(&auto, "a", 0.0, 55.0);

    let explicit_markup = r#"
        <div id="grid">
            <div id="explicit" class="item"></div>
            <div id="late" class="item"></div>
            <div id="mid" class="item"></div>
            <div id="early" class="item"></div>
        </div>
    "#;
    let explicit_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 320px; grid-template-columns: 100px 100px 100px; grid-template-rows: 50px 50px; column-gap: 10px; row-gap: 5px; }
        .item { width: 100px; height: 50px; }
        #explicit { order: 9; grid-column: 2 / 3; grid-row: 1 / 2; }
        #early { order: -1; }
        #mid { order: 0; }
        #late { order: 5; }
    "#;
    let explicit = compile_html(explicit_markup, explicit_css);
    assert!(explicit.diagnostics.is_empty(), "{:?}", explicit.diagnostics.as_slice());
    assert_position(&explicit, "early", 0.0, 0.0);
    assert_position(&explicit, "explicit", 110.0, 0.0);
    assert_position(&explicit, "mid", 220.0, 0.0);
    assert_position(&explicit, "late", 0.0, 55.0);
}

#[test]
fn nested_flex_and_grid_containers_order_independently() {
    let css = r#"
        html, body { margin: 0; }
        #outer { display: flex; width: 300px; height: 40px; }
        #inner { display: flex; width: 100px; height: 40px; order: -2; }
        #sib { width: 100px; height: 40px; order: -1; }
        #x { width: 50px; height: 40px; order: 2; }
        #y { width: 50px; height: 40px; order: -1; }
        #grid { display: grid; width: 100px; height: 40px; grid-template-columns: 50px 50px; order: 1; }
        #grid-a { width: 50px; height: 40px; order: 3; }
        #grid-b { width: 50px; height: 40px; order: -3; }
    "#;
    let markup = r#"
        <div id="outer">
            <div id="sib"></div>
            <div id="inner"><div id="x"></div><div id="y"></div></div>
            <div id="grid"><div id="grid-a"></div><div id="grid-b"></div></div>
        </div>
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    // Outer sorted: inner(-2), sib(-1), grid(1).
    assert_position(&compilation, "inner", 0.0, 0.0);
    assert_position(&compilation, "sib", 100.0, 0.0);
    assert_position(&compilation, "grid", 200.0, 0.0);
    // Inner sorted: y(-1), x(2).
    assert_position(&compilation, "y", 0.0, 0.0);
    assert_position(&compilation, "x", 50.0, 0.0);
    // Grid explicit cells are independent; auto placement sorted grid-b(-3), grid-a(3).
    assert_position(&compilation, "grid-b", 200.0, 0.0);
    assert_position(&compilation, "grid-a", 250.0, 0.0);
}

#[test]
fn order_is_a_noop_for_non_flex_grid_containers_and_out_of_flow_children() {
    let markup = r#"
        <div id="block">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
        <div id="flex">
            <div id="c" class="item"></div>
            <div id="abs" class="abs"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #block { width: 200px; }
        .item { width: 50px; height: 20px; }
        #a { order: 5; }
        #b { order: -5; }
        #flex { display: flex; width: 200px; height: 60px; }
        #c { order: 1; }
        #d { order: -1; }
        #abs { position: absolute; left: 10px; top: 10px; width: 20px; height: 20px; order: -99; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    // Block flow ignores order.
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 0.0, 20.0);
    // Flex ignores the out-of-flow child and sorts only in-flow items d then c.
    // The block container above occupies y 0..40, so the flex container starts at y 40.
    assert_position(&compilation, "d", 0.0, 40.0);
    assert_position(&compilation, "c", 50.0, 40.0);
    assert_position(&compilation, "abs", 10.0, 10.0);
    assert_eq!(style(&compilation, "abs").order, -99);

    let baseline_markup = r#"
        <div id="block">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
        <div id="flex">
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let baseline_css = r#"
        html, body { margin: 0; }
        #block { width: 200px; }
        .item { width: 50px; height: 20px; }
        #flex { display: flex; width: 200px; height: 60px; }
    "#;
    let baseline = compile_html(baseline_markup, baseline_css);
    let ordered = compile_html(
        baseline_markup,
        r#"
        html, body { margin: 0; }
        #block { width: 200px; }
        .item { width: 50px; height: 20px; order: 0; }
        #flex { display: flex; width: 200px; height: 60px; }
        "#,
    );
    assert_eq!(
        layout_signature(&baseline),
        layout_signature(&ordered),
        "explicit order:0 must keep layout geometry identical"
    );
}
