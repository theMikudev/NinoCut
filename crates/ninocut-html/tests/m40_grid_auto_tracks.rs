//! M40 CSS `grid-auto-rows`/`grid-auto-columns` v1: parsing, typed
//! diagnostics and fallback, serde defaults, cascade/inheritance/!important/
//! var()/forced states, cyclic implicit tracks, fixed/percent/fr/auto sizing,
//! spans and gaps, dense/order placement, template-less grids, nested
//! grids/flex, limits, ignored out-of-flow children, and non-grid no-op.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, Dimension,
    ForcedStates, GridAutoFlow, InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue,
    Size, TrackSize, ValueContext, ValueErrorKind,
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

fn fixed_px(value: f32) -> TrackSize {
    TrackSize::Fixed(Dimension::Px(value))
}

fn fixed_percent(fraction: f32) -> TrackSize {
    TrackSize::Fixed(Dimension::Percent(fraction))
}

#[test]
fn grid_auto_tracks_parse_and_serialize_defaults() {
    for (name, id) in [
        ("grid-auto-rows", PropertyId::GridAutoRows),
        ("grid-auto-columns", PropertyId::GridAutoColumns),
    ] {
        assert!(is_supported_property(name), "{name}");
        assert_eq!(PropertyId::from_name(name), Some(id), "{name}");
        assert_eq!(id.as_str(), name);
    }
    assert_eq!(
        ComputedStyle::default().grid_auto_rows,
        vec![TrackSize::Auto]
    );
    assert_eq!(
        ComputedStyle::default().grid_auto_columns,
        vec![TrackSize::Auto]
    );
    assert_eq!(
        ComputedStyle::initial().grid_auto_rows,
        vec![TrackSize::Auto]
    );
    assert_eq!(
        ComputedStyle::initial().grid_auto_columns,
        vec![TrackSize::Auto]
    );

    let mut legacy = serde_json::to_value(ComputedStyle::default()).expect("serialize style");
    let object = legacy.as_object_mut().expect("style object");
    object.remove("grid_auto_rows");
    object.remove("grid_auto_columns");
    let restored: ComputedStyle = serde_json::from_value(legacy).expect("deserialize legacy style");
    assert_eq!(restored.grid_auto_rows, vec![TrackSize::Auto]);
    assert_eq!(restored.grid_auto_columns, vec![TrackSize::Auto]);

    let context = ValueContext::default();
    for property in [PropertyId::GridAutoRows, PropertyId::GridAutoColumns] {
        let cases: Vec<(&str, Vec<TrackSize>)> = vec![
            ("auto", vec![TrackSize::Auto]),
            ("AUTO", vec![TrackSize::Auto]),
            ("auto auto", vec![TrackSize::Auto, TrackSize::Auto]),
            (
                "min-content max-content",
                vec![TrackSize::Auto, TrackSize::Auto],
            ),
            ("1fr", vec![TrackSize::Fraction(1.0)]),
            (
                "0.5fr 2fr",
                vec![TrackSize::Fraction(0.5), TrackSize::Fraction(2.0)],
            ),
            ("0fr", vec![TrackSize::Fraction(0.0)]),
            (
                "100px 200px",
                vec![fixed_px(100.0), fixed_px(200.0)],
            ),
            ("0", vec![fixed_px(0.0)]),
            (
                "50% 0",
                vec![fixed_percent(0.5), fixed_px(0.0)],
            ),
            (
                "100px 1fr auto 50%",
                vec![
                    fixed_px(100.0),
                    TrackSize::Fraction(1.0),
                    TrackSize::Auto,
                    fixed_percent(0.5),
                ],
            ),
        ];
        for (input, expected) in cases {
            match parse_declared_value(property, input, context) {
                Ok(PropertyValue::TrackList(tracks)) => {
                    assert_eq!(tracks, expected, "{property:?} {input:?}");
                }
                Ok(other) => panic!("expected track list for {input:?}, got {other:?}"),
                Err(error) => panic!("expected valid {property:?} {input:?}, got {error}"),
            }
        }
        match parse_declared_value(property, "calc(100px + 10%)", context) {
            Ok(PropertyValue::TrackList(tracks)) => match tracks.as_slice() {
                [TrackSize::Fixed(Dimension::Calc { px, percent })] => {
                    assert!((px - 100.0).abs() < 0.01, "{px}");
                    assert!((percent - 0.1).abs() < 0.001, "{percent}");
                }
                other => panic!("unexpected calc tracks for {property:?}: {other:?}"),
            },
            other => panic!("unexpected calc parse result for {property:?}: {other:?}"),
        }
        match parse_declared_value(property, "min(50%, 100px)", context) {
            Ok(PropertyValue::TrackList(tracks)) => {
                assert_eq!(tracks.len(), 1, "{property:?}");
                assert!(matches!(
                    tracks[0],
                    TrackSize::Fixed(Dimension::Math(_))
                ));
            }
            other => panic!("unexpected math parse result for {property:?}: {other:?}"),
        }
    }

    // CSS-wide keyword behavior matches grid-template track parsing exactly.
    let context = ValueContext::default();
    for input in [
        "inherit",
        "initial",
        "unset",
        "revert",
        "revert-layer",
        "INHERIT",
    ] {
        let template = parse_declared_value(PropertyId::GridTemplateRows, input, context)
            .expect_err("grid-template CSS-wide keyword must be rejected");
        for property in [PropertyId::GridAutoRows, PropertyId::GridAutoColumns] {
            let error = parse_declared_value(property, input, context)
                .expect_err("grid-auto CSS-wide keyword must be rejected");
            assert_eq!(error.kind, ValueErrorKind::Invalid, "{property:?} {input:?}");
            assert_eq!(error.kind, template.kind, "{input:?}");
            assert_eq!(error.message, template.message, "{input:?}");
            assert_eq!(error.property, property.as_str());
        }
        assert_eq!(template.kind, ValueErrorKind::Invalid);
    }

    for (input, message_part) in [
        ("", "expected a track size"),
        ("   ", "expected a track size"),
        ("1fr -2fr", "fr values must not be negative"),
        ("100px, 200px", "expected one track size"),
        ("100px + 50px", "expected a track size"),
        ("none", "expected a track size"),
        ("repeat(2, 1fr)", "expected a track size"),
        ("minmax(0, 1fr)", "expected a track size"),
        ("foo", "expected a track size"),
    ] {
        let error = parse_declared_value(PropertyId::GridAutoRows, input, context)
            .expect_err(&format!("expected invalid grid-auto-rows {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "grid-auto-rows");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
    for (input, message_part) in [
        ("10vw", "unsupported track size"),
        ("1", "unsupported track size"),
        ("calc(10ch)", "not supported"),
        ("calc(foo(1px))", "not supported"),
    ] {
        let error = parse_declared_value(PropertyId::GridAutoColumns, input, context)
            .expect_err(&format!("expected unsupported grid-auto-columns {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "grid-auto-columns");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }

    let accepted = std::iter::repeat_n("1px", 10_000)
        .collect::<Vec<_>>()
        .join(" ");
    match parse_declared_value(PropertyId::GridAutoRows, &accepted, context) {
        Ok(PropertyValue::TrackList(tracks)) => assert_eq!(tracks.len(), 10_000),
        other => panic!("expected 10000 accepted tracks: {other:?}"),
    }
    let oversized = std::iter::repeat_n("1px", 10_001)
        .collect::<Vec<_>>()
        .join(" ");
    let error = parse_declared_value(PropertyId::GridAutoColumns, &oversized, context)
        .expect_err("oversized pattern");
    assert_eq!(error.kind, ValueErrorKind::Invalid);
    assert!(
        error.message.contains("accepts at most 10000 track sizes"),
        "{:?}",
        error.message
    );
}

#[test]
fn grid_auto_tracks_report_typed_diagnostics_and_fall_back() {
    let valid = vec![fixed_px(30.0), fixed_px(40.0)];
    let invalid_cases = [
        ("invalid-negative-fr", "1fr -2fr", "fr values must not be negative"),
        (
            "invalid-comma",
            "100px, 200px",
            "expected one track size",
        ),
        (
            "invalid-repeat",
            "repeat(2, 1fr)",
            "expected a track size",
        ),
        ("invalid-none", "none", "expected a track size"),
        ("invalid-inherit", "inherit", "expected a track size"),
        (
            "invalid-revert-layer",
            "revert-layer",
            "expected a track size",
        ),
        (
            "invalid-minmax",
            "minmax(0, 1fr)",
            "expected a track size",
        ),
        ("invalid-unknown", "foo", "expected a track size"),
    ];
    let unsupported_cases = [
        ("unsupported-unit", "10vw", "unsupported track size"),
        ("unsupported-calc-unit", "calc(10ch)", "not supported"),
        (
            "unsupported-calc-function",
            "calc(foo(1px))",
            "not supported",
        ),
    ];

    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"grid-auto-rows: 30px 40px; grid-auto-rows: 1fr -2fr\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ grid-auto-rows: 30px 40px; grid-auto-rows: {value}; }}\n"
        ));
    }
    markup.push_str(
        "<div id=\"initial-invalid\"></div>\n<div id=\"initial-unsupported\"></div>\n<div id=\"supported-complex\"></div>\n<div id=\"oversized\"></div>\n",
    );
    css.push_str(
        "#initial-invalid { grid-auto-columns: repeat(2, 1fr); }\n#initial-unsupported { grid-auto-columns: 10vw; }\n#supported-complex { grid-auto-rows: 0 50% 1fr auto calc(10px + 5%); grid-auto-columns: AUTO 2fr 100px; }\n",
    );
    let oversized = std::iter::repeat_n("1px", 10_001)
        .collect::<Vec<_>>()
        .join(" ");
    css.push_str(&format!(
        "#oversized {{ grid-auto-rows: 30px; grid-auto-rows: {oversized}; }}\n"
    ));
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "grid-auto properties must be recognized: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert_eq!(
        compilation.diagnostics.len(),
        invalid_cases.len() + unsupported_cases.len() + 4,
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message_part) in invalid_cases {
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
        assert_eq!(style(&compilation, id).grid_auto_rows, valid, "{id}");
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
            "{selector}: expected {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_eq!(style(&compilation, id).grid_auto_rows, valid, "{id}");
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(inline.message.contains("fr values must not be negative"), "{inline:?}");
    assert!(inline.location.is_some(), "{inline:?}");
    assert_eq!(style(&compilation, "inline-bad").grid_auto_rows, valid);

    let initial_invalid = diagnostic_for(&compilation, "#initial-invalid");
    assert_eq!(
        initial_invalid.code,
        DiagnosticCode::InvalidValue,
        "{initial_invalid:?}"
    );
    assert_eq!(
        style(&compilation, "initial-invalid").grid_auto_columns,
        vec![TrackSize::Auto]
    );

    let initial_unsupported = diagnostic_for(&compilation, "#initial-unsupported");
    assert_eq!(
        initial_unsupported.code,
        DiagnosticCode::UnsupportedValue,
        "{initial_unsupported:?}"
    );
    assert_eq!(
        style(&compilation, "initial-unsupported").grid_auto_columns,
        vec![TrackSize::Auto]
    );

    let supported = style(&compilation, "supported-complex");
    assert_eq!(supported.grid_auto_rows.len(), 5);
    assert_eq!(supported.grid_auto_rows[0], fixed_px(0.0));
    assert_eq!(supported.grid_auto_rows[1], fixed_percent(0.5));
    assert_eq!(supported.grid_auto_rows[2], TrackSize::Fraction(1.0));
    assert_eq!(supported.grid_auto_rows[3], TrackSize::Auto);
    match &supported.grid_auto_rows[4] {
        TrackSize::Fixed(Dimension::Calc { px, percent }) => {
            assert_near(*px, 10.0, "supported calc px");
            assert!((*percent - 0.05).abs() < 0.0005, "{percent}");
        }
        other => panic!("expected fixed calc track size, got {other:?}"),
    }
    assert_eq!(
        supported.grid_auto_columns,
        vec![TrackSize::Auto, TrackSize::Fraction(2.0), fixed_px(100.0)]
    );

    let oversized_diagnostic = diagnostic_for(&compilation, "#oversized");
    assert_eq!(
        oversized_diagnostic.code,
        DiagnosticCode::InvalidValue,
        "{oversized_diagnostic:?}"
    );
    assert!(
        oversized_diagnostic
            .message
            .contains("accepts at most 10000 track sizes"),
        "{:?}",
        oversized_diagnostic.message
    );
    assert_eq!(
        style(&compilation, "oversized").grid_auto_rows,
        vec![fixed_px(30.0)]
    );
}

#[test]
fn grid_auto_tracks_cascade_are_not_inherited_and_use_forced_states() {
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
        <div id="var-single"></div>
        <div id="inline" style="grid-auto-flow: column; grid-auto-rows: 40px 80px; grid-auto-columns: 5px"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { grid-auto-columns: 10px 20px; grid-auto-rows: 30px 60px; }
        #duplicate { grid-auto-rows: 10px; grid-auto-rows: 20px 30px; grid-auto-columns: 15px; grid-auto-columns: 25px; }
        #important { grid-auto-rows: 20px 30px !important; }
        #important { grid-auto-rows: 50px; }
        #important-late { grid-auto-rows: 50px; }
        #important-late { grid-auto-columns: 30px !important; }
        #specificity { grid-auto-rows: 10px; }
        div#specificity { grid-auto-rows: 20px 40px; }
        #var-value { --rows: 25px 1fr; --cols: 35px 45px; grid-auto-rows: var(--rows); grid-auto-columns: var(--cols); }
        #var-fallback { grid-auto-rows: var(--missing, 45px 55px); grid-auto-columns: var(--missing, 5px); }
        #var-single { --row: 75px; grid-auto-rows: var(--row); }
        #inline { grid-auto-rows: 10px; grid-auto-columns: 10px; }
        #state { grid-auto-rows: 10px; grid-auto-columns: 20px; }
        #state:hover { grid-auto-rows: 30px 40px; }
        #state:focus { grid-auto-columns: 50px 60px; }
        #state:active { grid-auto-rows: 70px; grid-auto-columns: 80px 90px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );
    let auto = vec![TrackSize::Auto];
    assert_eq!(style(&compilation, "root").grid_auto_rows, auto);
    assert_eq!(style(&compilation, "root").grid_auto_columns, auto);
    assert_eq!(
        style(&compilation, "parent").grid_auto_rows,
        vec![fixed_px(30.0), fixed_px(60.0)]
    );
    assert_eq!(
        style(&compilation, "parent").grid_auto_columns,
        vec![fixed_px(10.0), fixed_px(20.0)]
    );
    for id in ["child", "grand"] {
        assert_eq!(style(&compilation, id).grid_auto_rows, auto, "{id}");
        assert_eq!(style(&compilation, id).grid_auto_columns, auto, "{id}");
    }
    assert_eq!(
        style(&compilation, "duplicate").grid_auto_rows,
        vec![fixed_px(20.0), fixed_px(30.0)]
    );
    assert_eq!(
        style(&compilation, "duplicate").grid_auto_columns,
        vec![fixed_px(25.0)]
    );
    assert_eq!(
        style(&compilation, "important").grid_auto_rows,
        vec![fixed_px(20.0), fixed_px(30.0)]
    );
    assert_eq!(style(&compilation, "important").grid_auto_columns, auto);
    assert_eq!(
        style(&compilation, "important-late").grid_auto_rows,
        vec![fixed_px(50.0)]
    );
    assert_eq!(
        style(&compilation, "important-late").grid_auto_columns,
        vec![fixed_px(30.0)]
    );
    assert_eq!(
        style(&compilation, "specificity").grid_auto_rows,
        vec![fixed_px(20.0), fixed_px(40.0)]
    );
    assert_eq!(
        style(&compilation, "var-value").grid_auto_rows,
        vec![fixed_px(25.0), TrackSize::Fraction(1.0)]
    );
    assert_eq!(
        style(&compilation, "var-value").grid_auto_columns,
        vec![fixed_px(35.0), fixed_px(45.0)]
    );
    assert_eq!(
        style(&compilation, "var-fallback").grid_auto_rows,
        vec![fixed_px(45.0), fixed_px(55.0)]
    );
    assert_eq!(
        style(&compilation, "var-fallback").grid_auto_columns,
        vec![fixed_px(5.0)]
    );
    assert_eq!(
        style(&compilation, "var-single").grid_auto_rows,
        vec![fixed_px(75.0)]
    );
    assert_eq!(style(&compilation, "var-single").grid_auto_columns, auto);
    assert_eq!(
        style(&compilation, "inline").grid_auto_flow,
        GridAutoFlow::Column
    );
    assert_eq!(
        style(&compilation, "inline").grid_auto_rows,
        vec![fixed_px(40.0), fixed_px(80.0)]
    );
    assert_eq!(
        style(&compilation, "inline").grid_auto_columns,
        vec![fixed_px(5.0)]
    );
    assert_eq!(style(&compilation, "state").grid_auto_rows, vec![fixed_px(10.0)]);
    assert_eq!(
        style(&compilation, "state").grid_auto_columns,
        vec![fixed_px(20.0)]
    );
    assert_eq!(style(&compilation, "state-child").grid_auto_rows, auto);
    assert_eq!(style(&compilation, "state-child").grid_auto_columns, auto);
    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.grid_auto_rows, auto);
    assert_eq!(inherited.grid_auto_columns, auto);

    for (state, rows, columns) in [
        (
            InteractionState::Hover,
            vec![fixed_px(30.0), fixed_px(40.0)],
            vec![fixed_px(20.0)],
        ),
        (
            InteractionState::Focus,
            vec![fixed_px(10.0)],
            vec![fixed_px(50.0), fixed_px(60.0)],
        ),
        (
            InteractionState::Active,
            vec![fixed_px(70.0)],
            vec![fixed_px(80.0), fixed_px(90.0)],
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
        assert_eq!(style(&forced_compilation, "state").grid_auto_rows, rows, "{state:?}");
        assert_eq!(
            style(&forced_compilation, "state").grid_auto_columns,
            columns,
            "{state:?}"
        );
        assert_eq!(style(&forced_compilation, "state-child").grid_auto_rows, auto);
        assert_eq!(style(&forced_compilation, "state-child").grid_auto_columns, auto);
    }
}

#[test]
fn grid_auto_tracks_default_behavior_stays_pixel_identical() {
    let row_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let row_base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; }
        .item { height: 30px; }
    "#;
    let row_explicit = format!(
        "{row_base}\n#grid {{ grid-auto-rows: auto; grid-auto-columns: auto; }}"
    );
    let row_base_compiled = compile_html(row_markup, row_base);
    let row_explicit_compiled = compile_html(row_markup, &row_explicit);
    assert!(row_base_compiled.diagnostics.is_empty(), "{:?}", row_base_compiled.diagnostics.as_slice());
    assert!(row_explicit_compiled.diagnostics.is_empty(), "{:?}", row_explicit_compiled.diagnostics.as_slice());
    assert_eq!(
        layout_signature(&row_base_compiled),
        layout_signature(&row_explicit_compiled)
    );
    assert_position(&row_base_compiled, "a", 0.0, 0.0);
    assert_position(&row_base_compiled, "b", 100.0, 0.0);
    assert_position(&row_base_compiled, "c", 0.0, 30.0);

    let col_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let col_base = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; }
        .item { width: 30px; height: 20px; }
    "#;
    let col_explicit = format!(
        "{col_base}\n#grid {{ grid-auto-rows: auto; grid-auto-columns: auto; }}"
    );
    let col_base_compiled = compile_html(col_markup, col_base);
    let col_explicit_compiled = compile_html(col_markup, &col_explicit);
    assert!(col_base_compiled.diagnostics.is_empty(), "{:?}", col_base_compiled.diagnostics.as_slice());
    assert!(col_explicit_compiled.diagnostics.is_empty(), "{:?}", col_explicit_compiled.diagnostics.as_slice());
    assert_eq!(
        layout_signature(&col_base_compiled),
        layout_signature(&col_explicit_compiled)
    );
    assert_position(&col_base_compiled, "a", 0.0, 0.0);
    assert_position(&col_base_compiled, "b", 30.0, 0.0);
    assert_position(&col_base_compiled, "c", 60.0, 0.0);
}

#[test]
fn row_flow_auto_rows_support_template_plus_cyclic_fixed_percent_fr_and_auto() {
    // Explicit template row first; implicit rows cycle 20px, 40px, 1fr.
    let fixed_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div><div id="b" class="item"></div>
            <div id="c" class="item"></div><div id="d" class="item"></div>
            <div id="e" class="item"></div><div id="f" class="item"></div>
            <div id="g" class="item"></div><div id="h" class="item"></div>
        </div>
    "#;
    let fixed_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; height: 200px; grid-template-columns: 100px 100px; grid-template-rows: 30px; grid-auto-rows: 20px 40px 1fr; column-gap: 10px; row-gap: 5px; }
        .item { width: 100px; height: 10px; }
    "#;
    let fixed = compile_html(fixed_markup, fixed_css);
    assert!(fixed.diagnostics.is_empty(), "{:?}", fixed.diagnostics.as_slice());
    assert_position(&fixed, "a", 0.0, 0.0);
    assert_position(&fixed, "b", 110.0, 0.0);
    assert_position(&fixed, "c", 0.0, 35.0);
    assert_position(&fixed, "d", 110.0, 35.0);
    assert_position(&fixed, "e", 0.0, 60.0);
    assert_position(&fixed, "f", 110.0, 60.0);
    assert_position(&fixed, "g", 0.0, 105.0);
    assert_position(&fixed, "h", 110.0, 105.0);
    assert_near(layout_box(&fixed, "grid").content.height, 200.0, "row grid height");

    // Template-less rows cycle percentages against the definite height.
    let percent_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let percent_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 200px; grid-template-columns: 100px; grid-auto-rows: 50% 25%; row-gap: 10px; }
        .item { width: 100px; height: 10px; }
    "#;
    let percent = compile_html(percent_markup, percent_css);
    assert!(percent.diagnostics.is_empty(), "{:?}", percent.diagnostics.as_slice());
    assert_position(&percent, "a", 0.0, 0.0);
    assert_position(&percent, "b", 0.0, 110.0);
    assert_near(layout_box(&percent, "grid").content.height, 200.0, "percent grid height");

    // Factions distribute across explicit plus implicit fr tracks.
    let fr_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 300px; grid-template-columns: 100px 100px; grid-template-rows: 60px; grid-auto-rows: 1fr 2fr; }
        .item { width: 100px; height: 10px; }
    "#;
    let fr_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div><div id="b" class="item"></div>
            <div id="c" class="item"></div><div id="d" class="item"></div>
            <div id="e" class="item"></div><div id="f" class="item"></div>
        </div>
    "#;
    let fr = compile_html(fr_markup, fr_css);
    assert!(fr.diagnostics.is_empty(), "{:?}", fr.diagnostics.as_slice());
    assert_position(&fr, "a", 0.0, 0.0);
    assert_position(&fr, "c", 0.0, 60.0);
    assert_position(&fr, "e", 0.0, 140.0);
    assert_near(layout_box(&fr, "grid").content.height, 300.0, "fr grid height");
}

#[test]
fn row_flow_auto_rows_auto_intrinsic_sizes_spans_pattern_wrap_and_gaps() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
            <div id="wide" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 220px; grid-template-columns: 100px 100px; grid-auto-rows: auto 30px; column-gap: 20px; row-gap: 5px; }
        .item { width: 100px; }
        #a { height: 25px; }
        #b { height: 12px; }
        #c, #d { height: 10px; }
        #wide { grid-column: span 2; grid-row: span 2; width: 220px; height: 70px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 120.0, 0.0);
    assert_position(&compilation, "c", 0.0, 30.0);
    assert_position(&compilation, "d", 120.0, 30.0);
    assert_position(&compilation, "wide", 0.0, 65.0);
    assert_near(layout_box(&compilation, "wide").content.width, 220.0, "wide column span width");
    assert_near(layout_box(&compilation, "wide").content.height, 70.0, "wide row span height");
    assert_near(layout_box(&compilation, "grid").content.height, 135.0, "auto row grid height");
}

#[test]
fn column_flow_auto_columns_support_template_plus_cyclic_fixed_percent_fr_auto_and_spans() {
    // Explicit template column first; implicit columns cycle 30px, 70px, 30px.
    let fixed_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div><div id="b" class="item"></div>
            <div id="c" class="item"></div><div id="d" class="item"></div>
            <div id="e" class="item"></div><div id="f" class="item"></div>
            <div id="g" class="item"></div><div id="h" class="item"></div>
        </div>
    "#;
    let fixed_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 400px; height: 100px; grid-template-rows: 40px 40px; grid-template-columns: 50px; grid-auto-columns: 30px 70px; column-gap: 10px; row-gap: 5px; }
        .item { width: 10px; height: 20px; }
    "#;
    let fixed = compile_html(fixed_markup, fixed_css);
    assert!(fixed.diagnostics.is_empty(), "{:?}", fixed.diagnostics.as_slice());
    assert_position(&fixed, "a", 0.0, 0.0);
    assert_position(&fixed, "b", 0.0, 45.0);
    assert_position(&fixed, "c", 60.0, 0.0);
    assert_position(&fixed, "d", 60.0, 45.0);
    assert_position(&fixed, "e", 100.0, 0.0);
    assert_position(&fixed, "f", 100.0, 45.0);
    assert_position(&fixed, "g", 180.0, 0.0);
    assert_position(&fixed, "h", 180.0, 45.0);
    assert_near(layout_box(&fixed, "grid").content.height, 100.0, "column grid height");

    let percent_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; height: 50px; grid-template-rows: 50px; grid-template-columns: 100px; grid-auto-columns: 50% 25%; column-gap: 10px; }
        .item { width: 10px; height: 20px; }
    "#;
    let percent_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let percent = compile_html(percent_markup, percent_css);
    assert!(percent.diagnostics.is_empty(), "{:?}", percent.diagnostics.as_slice());
    assert_position(&percent, "a", 0.0, 0.0);
    assert_position(&percent, "b", 110.0, 0.0);
    assert_position(&percent, "c", 270.0, 0.0);
    assert_near(layout_box(&percent, "grid").content.height, 50.0, "percent column grid height");

    let fr_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; height: 40px; grid-template-rows: 40px; grid-template-columns: 60px; grid-auto-columns: 1fr 2fr; }
        .item { width: 10px; height: 20px; }
    "#;
    let fr_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let fr = compile_html(fr_markup, fr_css);
    assert!(fr.diagnostics.is_empty(), "{:?}", fr.diagnostics.as_slice());
    assert_position(&fr, "a", 0.0, 0.0);
    assert_position(&fr, "b", 60.0, 0.0);
    assert_position(&fr, "c", 140.0, 0.0);
    assert_near(layout_box(&fr, "grid").content.height, 40.0, "fr column grid height");

    // Auto implicit columns size to content; a two-column span distributes
    // its deficit across implicit Auto tracks and includes the column gap.
    let auto_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="wide" class="item"></div>
        </div>
    "#;
    let auto_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 400px; height: 40px; grid-template-rows: 40px; grid-template-columns: none; grid-auto-columns: auto 30px; column-gap: 10px; }
        .item { height: 20px; }
        #a { width: 50px; }
        #b { width: 20px; }
        #wide { grid-column: span 2; width: 180px; }
    "#;
    let auto = compile_html(auto_markup, auto_css);
    assert!(auto.diagnostics.is_empty(), "{:?}", auto.diagnostics.as_slice());
    assert_position(&auto, "a", 0.0, 0.0);
    assert_position(&auto, "b", 60.0, 0.0);
    assert_position(&auto, "wide", 100.0, 0.0);
    assert_near(layout_box(&auto, "wide").content.width, 180.0, "wide auto column span width");
}

#[test]
fn template_less_and_explicit_track_axes_use_auto_patterns_only_for_implicit_tracks() {
    // Empty template columns in row flow use grid-auto-columns[0] for the
    // single implicit column; extra pattern entries do not create columns.
    let row_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
        <div id="grid2"><div id="x" class="item"></div></div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; grid-template-columns: none; grid-auto-columns: 100px 150px; grid-auto-rows: 20px; row-gap: 5px; }
        .item { height: 10px; }
        #grid2 { display: grid; width: 200px; grid-template-columns: 80px; grid-auto-columns: 150px; grid-auto-rows: 30px; }
        #x { height: 10px; }
    "#;
    let row = compile_html(row_markup, row_css);
    assert!(row.diagnostics.is_empty(), "{:?}", row.diagnostics.as_slice());
    assert_position(&row, "a", 0.0, 0.0);
    assert_position(&row, "b", 0.0, 25.0);
    assert_position(&row, "c", 0.0, 50.0);
    assert_near(layout_box(&row, "a").content.width, 100.0, "implicit auto column width");
    assert_near(layout_box(&row, "grid").content.height, 70.0, "template-less row grid height");
    assert_position(&row, "x", 0.0, 0.0);
    assert_near(layout_box(&row, "x").content.width, 80.0, "template column keeps template size");

    // Empty template rows in column flow use grid-auto-rows[0] for the single
    // implicit row; explicit template rows keep template sizes.
    let col_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
        <div id="grid2"><div id="x" class="item"></div></div>
    "#;
    let col_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; grid-template-rows: none; grid-auto-rows: 45px 80px; grid-auto-columns: 60px; column-gap: 10px; }
        .item { width: 60px; height: 10px; }
        #grid2 { display: grid; grid-auto-flow: column; width: 200px; grid-template-rows: 25px; grid-auto-rows: 100px; grid-auto-columns: 60px; }
        #x { width: 10px; height: 10px; }
    "#;
    let col = compile_html(col_markup, col_css);
    assert!(col.diagnostics.is_empty(), "{:?}", col.diagnostics.as_slice());
    assert_position(&col, "a", 0.0, 0.0);
    assert_position(&col, "b", 70.0, 0.0);
    assert_near(layout_box(&col, "grid").content.height, 45.0, "implicit auto row height");
    assert_near(layout_box(&col, "grid2").content.height, 25.0, "template row keeps template size");
}

#[test]
fn dense_and_sparse_flows_cycle_implicit_tracks_and_order_modified_placement() {
    let row_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="wide" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let row_base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 30px 70px; }
        .item { width: 100px; height: 10px; }
        #wide { grid-column: span 2; width: 200px; }
    "#;
    let row_dense = compile_html(
        row_markup,
        &format!("{row_base}\n#grid {{ grid-auto-flow: row dense; }}"),
    );
    let row_sparse = compile_html(
        row_markup,
        &format!("{row_base}\n#grid {{ grid-auto-flow: row; }}"),
    );
    assert!(row_dense.diagnostics.is_empty(), "{:?}", row_dense.diagnostics.as_slice());
    assert!(row_sparse.diagnostics.is_empty(), "{:?}", row_sparse.diagnostics.as_slice());
    assert_position(&row_dense, "a", 0.0, 0.0);
    assert_position(&row_dense, "c", 100.0, 0.0);
    assert_position(&row_dense, "wide", 0.0, 30.0);
    assert_near(layout_box(&row_dense, "grid").content.height, 100.0, "row dense grid height");
    assert_position(&row_sparse, "a", 0.0, 0.0);
    assert_position(&row_sparse, "wide", 0.0, 30.0);
    assert_position(&row_sparse, "c", 0.0, 100.0);
    assert_near(layout_box(&row_sparse, "grid").content.height, 130.0, "row sparse grid height");

    let col_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="wide" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let col_base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; height: 105px; grid-template-rows: 50px 50px; grid-template-columns: 100px; grid-auto-columns: 40px 80px; column-gap: 10px; row-gap: 5px; }
        .item { width: 10px; height: 50px; }
        #wide { grid-row: span 2; }
    "#;
    let col_dense = compile_html(
        col_markup,
        &format!("{col_base}\n#grid {{ grid-auto-flow: column dense; }}"),
    );
    let col_sparse = compile_html(
        col_markup,
        &format!("{col_base}\n#grid {{ grid-auto-flow: column; }}"),
    );
    assert!(col_dense.diagnostics.is_empty(), "{:?}", col_dense.diagnostics.as_slice());
    assert!(col_sparse.diagnostics.is_empty(), "{:?}", col_sparse.diagnostics.as_slice());
    assert_position(&col_dense, "a", 0.0, 0.0);
    assert_position(&col_dense, "wide", 110.0, 0.0);
    assert_position(&col_dense, "c", 0.0, 55.0);
    assert_position(&col_sparse, "a", 0.0, 0.0);
    assert_position(&col_sparse, "wide", 110.0, 0.0);
    assert_position(&col_sparse, "c", 160.0, 0.0);

    let order_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let order_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 25px 55px; }
        .item { width: 100px; height: 10px; }
        #a { order: 2; }
        #b { order: -1; }
        #c { order: 1; }
    "#;
    let order = compile_html(order_markup, order_css);
    assert!(order.diagnostics.is_empty(), "{:?}", order.diagnostics.as_slice());
    assert_position(&order, "b", 0.0, 0.0);
    assert_position(&order, "c", 100.0, 0.0);
    assert_position(&order, "a", 0.0, 25.0);
    assert_near(layout_box(&order, "grid").content.height, 80.0, "order grid height");
}

#[test]
fn nested_grids_and_flex_containers_keep_independent_auto_tracks() {
    let markup = r#"
        <div id="outer">
            <div id="inner">
                <div id="i1" class="inner-item"></div>
                <div id="i2" class="inner-item"></div>
                <div id="i3" class="inner-item"></div>
                <div id="i4" class="inner-item"></div>
            </div>
            <div id="o2" class="outer-item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #outer { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: auto; }
        #inner { display: grid; width: 100px; height: 85px; grid-template-columns: 40px 40px; grid-auto-rows: 30px 50px; column-gap: 5px; row-gap: 5px; }
        .inner-item { width: 40px; height: 10px; }
        .outer-item { width: 100px; height: 85px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_position(&compilation, "inner", 0.0, 0.0);
    assert_position(&compilation, "o2", 100.0, 0.0);
    assert_position(&compilation, "i1", 0.0, 0.0);
    assert_position(&compilation, "i2", 45.0, 0.0);
    assert_position(&compilation, "i3", 0.0, 35.0);
    assert_position(&compilation, "i4", 45.0, 35.0);
    assert_near(layout_box(&compilation, "outer").content.height, 85.0, "outer auto row height");

    let flex_markup = r#"
        <div id="flex">
            <div id="fgrid">
                <div id="fa" class="fitem"></div>
                <div id="fb" class="fitem"></div>
            </div>
            <div id="after"></div>
        </div>
    "#;
    let flex_css = r#"
        html, body { margin: 0; }
        #flex { display: flex; width: 300px; height: 60px; }
        #fgrid { display: grid; grid-auto-flow: column; width: 180px; height: 60px; grid-template-rows: none; grid-auto-rows: 25px 40px; grid-auto-columns: 60px; column-gap: 10px; }
        .fitem { width: 60px; height: 10px; }
        #after { width: 50px; height: 40px; }
    "#;
    let flex = compile_html(flex_markup, flex_css);
    assert!(flex.diagnostics.is_empty(), "{:?}", flex.diagnostics.as_slice());
    assert_position(&flex, "fgrid", 0.0, 0.0);
    assert_position(&flex, "fa", 0.0, 0.0);
    assert_position(&flex, "fb", 70.0, 0.0);
    assert_position(&flex, "after", 180.0, 0.0);
}

#[test]
fn grid_auto_tracks_limits_warn_clamp_and_avoid_oversized_growth() {
    let row_markup = r#"
        <div id="grid">
            <div id="fill"></div>
            <div id="over"></div>
            <div id="abort"></div>
        </div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-template-rows: 1px; grid-auto-rows: 1px 2px; }
        #fill { grid-column: 1 / 2; grid-row: 1 / span 10000; }
        #over, #abort { width: 100px; height: 10px; }
    "#;
    let row = compile_html(row_markup, row_css);
    assert!(row.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 rows; limiting to 10000"
    }), "{:?}", row.diagnostics.as_slice());
    assert!(row.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid auto-placement aborted after 10000 rows"
    }), "{:?}", row.diagnostics.as_slice());

    let column_markup = r#"
        <div id="grid">
            <div id="fill"></div>
            <div id="over"></div>
            <div id="abort"></div>
        </div>
    "#;
    let column_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 100px; height: 100px; grid-template-rows: 1px; grid-auto-columns: 1px 2px; }
        #fill { grid-column: 1 / span 10000; grid-row: 1 / 2; }
        #over, #abort { width: 10px; height: 10px; }
    "#;
    let column = compile_html(column_markup, column_css);
    assert!(column.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 columns; limiting to 10000"
    }), "{:?}", column.diagnostics.as_slice());
    assert!(column.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid auto-placement aborted after 10000 columns"
    }), "{:?}", column.diagnostics.as_slice());
}

#[test]
fn grid_auto_tracks_ignore_float_clear_out_of_flow_and_are_noop_outside_grid() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="abs" class="abs"></div>
            <div id="b" class="item"></div>
        </div>
        <div id="block">
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-auto-rows: 20px 40px; column-gap: 5px; row-gap: 5px; }
        .item { width: 100px; height: 20px; }
        #a { float: left; clear: both; }
        .abs { position: absolute; left: 10px; top: 10px; width: 20px; height: 20px; }
        #block { width: 200px; }
        #c { grid-auto-rows: 50px; grid-auto-columns: 30px; }
        #d { order: -1; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    assert!(compilation.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "float: left inside a grid container is ignored"
    }), "{:?}", compilation.diagnostics.as_slice());
    assert!(compilation.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "clear: both inside a grid container is ignored"
    }), "{:?}", compilation.diagnostics.as_slice());
    assert!(
        !compilation
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("grid-auto")),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 105.0, 0.0);
    assert_position(&compilation, "abs", 10.0, 10.0);
    assert_position(&compilation, "c", 0.0, 20.0);
    assert_position(&compilation, "d", 0.0, 40.0);

    let block_markup = r#"
        <div id="block">
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let block_base = r#"
        html, body { margin: 0; }
        .item { width: 100px; height: 20px; }
        #block { width: 200px; }
        #d { order: -1; }
    "#;
    let block_with_props = format!(
        "{block_base}\n#c {{ grid-auto-rows: 50px; grid-auto-columns: 30px; }}"
    );
    let block_base_compiled = compile_html(block_markup, block_base);
    let block_props_compiled = compile_html(block_markup, &block_with_props);
    assert!(block_base_compiled.diagnostics.is_empty(), "{:?}", block_base_compiled.diagnostics.as_slice());
    assert!(block_props_compiled.diagnostics.is_empty(), "{:?}", block_props_compiled.diagnostics.as_slice());
    assert_eq!(
        layout_signature(&block_base_compiled),
        layout_signature(&block_props_compiled)
    );
}

#[test]
fn forced_state_grid_auto_tracks_change_layout() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 80px 80px; grid-auto-rows: 20px; }
        .item { width: 10px; height: 10px; }
        #grid:hover { grid-auto-rows: 50px; }
        #grid:focus { grid-auto-flow: column; grid-template-columns: none; grid-template-rows: 30px; grid-auto-columns: 60px; }
        #grid:active { grid-auto-rows: 35px; }
    "#;
    let normal = compile_html(markup, css);
    assert!(normal.diagnostics.is_empty(), "{:?}", normal.diagnostics.as_slice());
    assert_position(&normal, "a", 0.0, 0.0);
    assert_position(&normal, "b", 80.0, 0.0);
    assert_position(&normal, "c", 0.0, 20.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = compile_html_states(markup, css, &hover);
    assert!(hovered.diagnostics.is_empty(), "{:?}", hovered.diagnostics.as_slice());
    assert_position(&hovered, "a", 0.0, 0.0);
    assert_position(&hovered, "b", 80.0, 0.0);
    assert_position(&hovered, "c", 0.0, 50.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("grid", InteractionState::Focus);
    let focused = compile_html_states(markup, css, &focus);
    assert!(focused.diagnostics.is_empty(), "{:?}", focused.diagnostics.as_slice());
    assert_eq!(
        style(&focused, "grid").grid_auto_flow,
        GridAutoFlow::Column
    );
    assert_position(&focused, "a", 0.0, 0.0);
    assert_position(&focused, "b", 60.0, 0.0);
    assert_position(&focused, "c", 120.0, 0.0);

    let mut active = ForcedStates::new();
    active.insert_state("grid", InteractionState::Active);
    let active_comp = compile_html_states(markup, css, &active);
    assert!(active_comp.diagnostics.is_empty(), "{:?}", active_comp.diagnostics.as_slice());
    assert_position(&active_comp, "c", 0.0, 35.0);
}