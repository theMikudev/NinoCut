//! M40 CSS grid-auto-flow v1: parsing of row/column plus dense plus row
//! dense plus column dense keywords, typed diagnostics and fallback,
//! cascade/inheritance/!important/var()/forced states, row sparse baseline
//! preservation, row dense hole filling, column sparse/dense implicit tracks,
//! partially definite axis placement, explicit overlap fallback, order-modified
//! sequencing across all flows, fixed/fr/auto sizing with spans and gaps,
//! nested grids, track/placement limits, ignored float/clear and out-of-flow
//! children, and non-grid no-op.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    GridAutoFlow, InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size,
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

fn assert_flow(compilation: &Compilation, id: &str, expected: GridAutoFlow) {
    let actual = style(compilation, id).grid_auto_flow;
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
fn grid_auto_flow_parses_keywords_and_serializes_computed_values() {
    assert!(is_supported_property("grid-auto-flow"));
    assert_eq!(
        PropertyId::from_name("grid-auto-flow"),
        Some(PropertyId::GridAutoFlow)
    );
    assert_eq!(PropertyId::GridAutoFlow.as_str(), "grid-auto-flow");
    assert_eq!(GridAutoFlow::default(), GridAutoFlow::Row);
    assert_eq!(ComputedStyle::default().grid_auto_flow, GridAutoFlow::Row);
    assert_eq!(ComputedStyle::initial().grid_auto_flow, GridAutoFlow::Row);

    let context = ValueContext::default();
    for (input, expected) in [
        ("row", GridAutoFlow::Row),
        ("ROW", GridAutoFlow::Row),
        ("column", GridAutoFlow::Column),
        ("Column", GridAutoFlow::Column),
        ("dense", GridAutoFlow::RowDense),
        ("DENSE", GridAutoFlow::RowDense),
        ("row dense", GridAutoFlow::RowDense),
        ("dense row", GridAutoFlow::RowDense),
        ("column dense", GridAutoFlow::ColumnDense),
        ("column\t\n dense", GridAutoFlow::ColumnDense),
        ("DENSE COLUMN", GridAutoFlow::ColumnDense),
        ("  row  ", GridAutoFlow::Row),
    ] {
        match parse_declared_value(PropertyId::GridAutoFlow, input, context) {
            Ok(PropertyValue::GridAutoFlow(flow)) => assert_eq!(flow, expected, "{input:?}"),
            Ok(other) => panic!("expected grid-auto-flow for {input:?}, got {other:?}"),
            Err(error) => panic!("expected valid grid-auto-flow {input:?}, got {error}"),
        }
    }

    for (flow, css, serialized, column, dense) in [
        (GridAutoFlow::Row, "row", "row", false, false),
        (GridAutoFlow::Column, "column", "column", true, false),
        (GridAutoFlow::RowDense, "row dense", "row-dense", false, true),
        (
            GridAutoFlow::ColumnDense,
            "column dense",
            "column-dense",
            true,
            true,
        ),
    ] {
        assert_eq!(flow.as_str(), css);
        assert_eq!(flow.is_column(), column);
        assert_eq!(flow.is_dense(), dense);
        assert_eq!(
            serde_json::to_string(&flow).unwrap(),
            format!("\"{serialized}\"")
        );
        assert_eq!(
            serde_json::from_str::<GridAutoFlow>(&format!("\"{serialized}\"")).unwrap(),
            flow
        );
    }
}

#[test]
fn grid_auto_flow_reports_typed_diagnostics_and_falls_back() {
    let context = ValueContext::default();
    for input in [
        "",
        "   ",
        "row column",
        "column row",
        "row row",
        "column column",
        "dense dense",
        "row dense dense",
        "column dense row",
        "row column dense",
        "1",
        "1.5",
        "12px",
        "50%",
        "row 1",
        "row 2px",
    ] {
        let error = parse_declared_value(PropertyId::GridAutoFlow, input, context)
            .expect_err(&format!("expected invalid grid-auto-flow {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "grid-auto-flow", "{input:?}");
    }
    for input in ["row column", "column row", "row row", "column column"] {
        let error = parse_declared_value(PropertyId::GridAutoFlow, input, context)
            .expect_err(&format!("expected invalid duplicate direction {input:?}"));
        assert!(
            error.message.contains("at most one direction"),
            "{input:?}: {:?}",
            error.message
        );
    }
    let error = parse_declared_value(PropertyId::GridAutoFlow, "dense dense", context)
        .expect_err("duplicate dense");
    assert!(
        error.message.contains("dense at most once"),
        "{:?}",
        error.message
    );
    let error = parse_declared_value(PropertyId::GridAutoFlow, "row dense dense", context)
        .expect_err("too many tokens");
    assert!(
        error.message.contains("at most two keywords"),
        "{:?}",
        error.message
    );

    for (input, message_part) in [
        ("inherit", "CSS-wide keyword is outside the supported subset"),
        ("initial", "CSS-wide keyword is outside the supported subset"),
        ("unset", "CSS-wide keyword is outside the supported subset"),
        ("revert", "CSS-wide keyword is outside the supported subset"),
        (
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        ("INHERIT", "CSS-wide keyword is outside the supported subset"),
        ("calc(1)", "grid-auto-flow: calc() is outside the supported subset"),
        ("min(1, 2)", "grid-auto-flow: min() is outside the supported subset"),
        ("var(--flow)", "grid-auto-flow: var() is outside the supported subset"),
        ("foo", "grid-auto-flow: foo is outside the supported subset"),
        ("auto", "grid-auto-flow: auto is outside the supported subset"),
        ("row foo", "grid-auto-flow: foo is outside the supported subset"),
        ("foo row", "grid-auto-flow: foo is outside the supported subset"),
        ("dense auto", "grid-auto-flow: auto is outside the supported subset"),
        ("start", "grid-auto-flow: start is outside the supported subset"),
    ] {
        let error = parse_declared_value(PropertyId::GridAutoFlow, input, context)
            .expect_err(&format!("expected unsupported grid-auto-flow {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "grid-auto-flow", "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }

    let invalid_cases = [
        ("invalid-row-column", "row column", "at most one direction"),
        ("invalid-column-row", "column row", "at most one direction"),
        ("invalid-row-row", "row row", "at most one direction"),
        ("invalid-dense-dense", "dense dense", "dense at most once"),
        (
            "invalid-three-tokens",
            "row dense dense",
            "at most two keywords",
        ),
        ("invalid-number", "1", "expected grid-auto-flow keywords"),
        ("invalid-dimension", "12px", "expected grid-auto-flow keywords"),
        ("invalid-percent", "50%", "expected grid-auto-flow keywords"),
    ];
    let unsupported_cases = [
        (
            "unsupported-inherit",
            "inherit",
            "grid-auto-flow: inherit CSS-wide keyword is outside the supported subset",
        ),
        ("unsupported-initial", "initial", "CSS-wide keyword"),
        ("unsupported-unset", "unset", "CSS-wide keyword"),
        ("unsupported-revert", "revert", "CSS-wide keyword"),
        ("unsupported-revert-layer", "revert-layer", "CSS-wide keyword"),
        (
            "unsupported-calc",
            "calc(1)",
            "grid-auto-flow: calc() is outside the supported subset",
        ),
        (
            "unsupported-unknown",
            "foo",
            "grid-auto-flow: foo is outside the supported subset",
        ),
        (
            "unsupported-auto",
            "auto",
            "grid-auto-flow: auto is outside the supported subset",
        ),
    ];

    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"grid-auto-flow: column; grid-auto-flow: row column\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ grid-auto-flow: column dense; grid-auto-flow: {value}; }}\n"
        ));
    }
    markup.push_str(
        "<div id=\"initial-bad\"></div>\n<div id=\"initial-unsupported\"></div>\n<div id=\"fallthrough\"></div>\n<div id=\"supported-row\"></div>\n<div id=\"supported-column\"></div>\n<div id=\"supported-row-dense\"></div>\n<div id=\"supported-column-dense\"></div>\n",
    );
    css.push_str(
        "#initial-bad { grid-auto-flow: row column; }\n#initial-unsupported { grid-auto-flow: inherit; }\n#fallthrough { grid-auto-flow: row; grid-auto-flow: calc(1); grid-auto-flow: column dense; }\n#supported-row { grid-auto-flow: row; }\n#supported-column { grid-auto-flow: column; }\n#supported-row-dense { grid-auto-flow: dense; }\n#supported-column-dense { grid-auto-flow: column dense; }\n",
    );
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "grid-auto-flow must be recognized as supported: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert_eq!(
        compilation.diagnostics.len(),
        invalid_cases.len() + unsupported_cases.len() + 6,
        "supported values must not diagnose: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message_part) in invalid_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, DiagnosticCode::InvalidValue, "{diagnostic:?}");
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_flow(&compilation, id, GridAutoFlow::ColumnDense);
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
        assert_flow(&compilation, id, GridAutoFlow::ColumnDense);
    }

    let var_diagnostics = diagnostics_for(&compilation, "#unsupported-var");
    assert_eq!(var_diagnostics.len(), 2, "{var_diagnostics:?}");
    assert!(
        var_diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UndefinedCustomProperty
                && diagnostic.message.contains("--flow")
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
    assert_flow(&compilation, "unsupported-var", GridAutoFlow::ColumnDense);

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(inline.message.contains("at most one direction"), "{inline:?}");
    assert!(inline.location.is_some(), "{inline:?}");
    assert_flow(&compilation, "inline-bad", GridAutoFlow::Column);

    let initial_bad = diagnostic_for(&compilation, "#initial-bad");
    assert_eq!(
        initial_bad.code,
        DiagnosticCode::InvalidValue,
        "{initial_bad:?}"
    );
    assert_flow(&compilation, "initial-bad", GridAutoFlow::Row);

    let initial_unsupported = diagnostic_for(&compilation, "#initial-unsupported");
    assert_eq!(
        initial_unsupported.code,
        DiagnosticCode::UnsupportedValue,
        "{initial_unsupported:?}"
    );
    assert_flow(&compilation, "initial-unsupported", GridAutoFlow::Row);

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_flow(&compilation, "fallthrough", GridAutoFlow::ColumnDense);

    assert_flow(&compilation, "supported-row", GridAutoFlow::Row);
    assert_flow(&compilation, "supported-column", GridAutoFlow::Column);
    assert_flow(&compilation, "supported-row-dense", GridAutoFlow::RowDense);
    assert_flow(&compilation, "supported-column-dense", GridAutoFlow::ColumnDense);
}

#[test]
fn grid_auto_flow_cascades_is_not_inherited_and_uses_forced_states() {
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
        <div id="inline" style="grid-auto-flow: dense column"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { grid-auto-flow: column dense; }
        #duplicate { grid-auto-flow: column; grid-auto-flow: row dense; }
        #important { grid-auto-flow: column dense !important; }
        #important { grid-auto-flow: row; }
        #important-late { grid-auto-flow: row; }
        #important-late { grid-auto-flow: column !important; }
        #specificity { grid-auto-flow: row dense; }
        div#specificity { grid-auto-flow: column; }
        #var-value { --flow: column dense; grid-auto-flow: var(--flow); }
        #var-fallback { grid-auto-flow: var(--missing, row dense); }
        #var-single { --flow: column; grid-auto-flow: var(--flow); }
        #inline { grid-auto-flow: row; }
        #state { grid-auto-flow: row; }
        #state:hover { grid-auto-flow: column; }
        #state:focus { grid-auto-flow: row dense; }
        #state:active { grid-auto-flow: column dense; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_flow(&compilation, "root", GridAutoFlow::Row);
    assert_flow(&compilation, "parent", GridAutoFlow::ColumnDense);
    assert_flow(&compilation, "child", GridAutoFlow::Row);
    assert_flow(&compilation, "grand", GridAutoFlow::Row);
    assert_flow(&compilation, "duplicate", GridAutoFlow::RowDense);
    assert_flow(&compilation, "important", GridAutoFlow::ColumnDense);
    assert_flow(&compilation, "important-late", GridAutoFlow::Column);
    assert_flow(&compilation, "specificity", GridAutoFlow::Column);
    assert_flow(&compilation, "var-value", GridAutoFlow::ColumnDense);
    assert_flow(&compilation, "var-fallback", GridAutoFlow::RowDense);
    assert_flow(&compilation, "var-single", GridAutoFlow::Column);
    assert_flow(&compilation, "inline", GridAutoFlow::ColumnDense);
    assert_flow(&compilation, "state", GridAutoFlow::Row);
    assert_flow(&compilation, "state-child", GridAutoFlow::Row);

    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert_eq!(inherited.grid_auto_flow, GridAutoFlow::Row);

    for (state, expected) in [
        (InteractionState::Hover, GridAutoFlow::Column),
        (InteractionState::Focus, GridAutoFlow::RowDense),
        (InteractionState::Active, GridAutoFlow::ColumnDense),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_flow(&forced_compilation, "state", expected);
        assert_flow(&forced_compilation, "state-child", GridAutoFlow::Row);
    }
}

#[test]
fn row_sparse_is_default_and_preserves_layout() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
            <div id="e" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 320px; grid-template-columns: 100px 100px 100px; grid-template-rows: 50px 50px; column-gap: 10px; row-gap: 5px; }
        .item { width: 100px; height: 50px; }
    "#;
    let css_default = format!("{base}");
    let css_row = format!("{base}\n#grid {{ grid-auto-flow: row; }}");
    let default = compile_html(markup, &css_default);
    let explicit = compile_html(markup, &css_row);
    assert!(default.diagnostics.is_empty(), "{:?}", default.diagnostics.as_slice());
    assert!(explicit.diagnostics.is_empty(), "{:?}", explicit.diagnostics.as_slice());
    assert_eq!(layout_signature(&default), layout_signature(&explicit));
    assert_flow(&default, "grid", GridAutoFlow::Row);
    assert_flow(&explicit, "grid", GridAutoFlow::Row);
    assert_position(&default, "a", 0.0, 0.0);
    assert_position(&default, "b", 110.0, 0.0);
    assert_position(&default, "c", 220.0, 0.0);
    assert_position(&default, "d", 0.0, 55.0);
    assert_position(&default, "e", 110.0, 55.0);
}

#[test]
fn row_dense_fills_earliest_hole_and_sparse_leaves_it() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="wide" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 50px; }
        #wide { grid-column: span 2; }
    "#;
    let sparse_css = format!("{base}\n#grid {{ grid-auto-flow: row; }}");
    let dense_css = format!("{base}\n#grid {{ grid-auto-flow: row dense; }}");
    let dense_keyword_css = format!("{base}\n#grid {{ grid-auto-flow: dense; }}");
    let sparse = compile_html(markup, &sparse_css);
    let dense = compile_html(markup, &dense_css);
    let dense_keyword = compile_html(markup, &dense_keyword_css);
    assert!(sparse.diagnostics.is_empty(), "{:?}", sparse.diagnostics.as_slice());
    assert!(dense.diagnostics.is_empty(), "{:?}", dense.diagnostics.as_slice());
    assert!(dense_keyword.diagnostics.is_empty(), "{:?}", dense_keyword.diagnostics.as_slice());

    assert_flow(&sparse, "grid", GridAutoFlow::Row);
    assert_flow(&dense, "grid", GridAutoFlow::RowDense);
    assert_flow(&dense_keyword, "grid", GridAutoFlow::RowDense);
    assert_eq!(layout_signature(&dense), layout_signature(&dense_keyword));

    // Sparse: a(row1 col1), wide(row2 cols1-2), c(row3 col1); the row1
    // col2 hole is never revisited and the implicit third row adds height.
    assert_position(&sparse, "a", 0.0, 0.0);
    assert_position(&sparse, "wide", 0.0, 50.0);
    assert_position(&sparse, "c", 0.0, 100.0);
    assert_near(layout_box(&sparse, "grid").content.height, 150.0, "sparse grid height");

    // Dense: wide still starts at row2 col1, then c fills the earlier row1
    // col2 hole; only two implicit rows are needed.
    assert_position(&dense, "a", 0.0, 0.0);
    assert_position(&dense, "wide", 0.0, 50.0);
    assert_position(&dense, "c", 100.0, 0.0);
    assert_near(layout_box(&dense, "grid").content.height, 100.0, "dense grid height");
}

#[test]
fn column_sparse_and_dense_grow_implicit_columns_and_rows() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
    "#;
    let column = compile_html(markup, css);
    assert!(
        column.diagnostics.is_empty(),
        "grid-auto-flow: column must not warn or fall back: {:?}",
        column.diagnostics.as_slice()
    );
    assert_flow(&column, "grid", GridAutoFlow::Column);
    assert_position(&column, "a", 0.0, 0.0);
    assert_position(&column, "b", 0.0, 50.0);
    assert_position(&column, "c", 100.0, 0.0);
    assert_position(&column, "d", 100.0, 50.0);
    assert_near(layout_box(&column, "grid").content.height, 100.0, "column grid height");

    let hole_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="wide" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; grid-template-rows: 50px 50px; grid-template-columns: 100px; }
        .item { width: 100px; height: 50px; }
        #wide { grid-row: span 2; }
    "#;
    let sparse_css = format!("{base}\n#grid {{ grid-auto-flow: column; }}");
    let dense_css = format!("{base}\n#grid {{ grid-auto-flow: column dense; }}");
    let sparse = compile_html(hole_markup, &sparse_css);
    let dense = compile_html(hole_markup, &dense_css);
    assert!(sparse.diagnostics.is_empty(), "{:?}", sparse.diagnostics.as_slice());
    assert!(dense.diagnostics.is_empty(), "{:?}", dense.diagnostics.as_slice());
    assert_flow(&sparse, "grid", GridAutoFlow::Column);
    assert_flow(&dense, "grid", GridAutoFlow::ColumnDense);

    // Sparse column flow fills col1 rows 1-2, then wide spans rows 1-2 in
    // implicit col2, then c advances to implicit col3 row1; col1 row2 stays hole.
    assert_position(&sparse, "a", 0.0, 0.0);
    assert_position(&sparse, "wide", 100.0, 0.0);
    assert_position(&sparse, "c", 200.0, 0.0);

    // Dense fills the earlier col1 row2 hole with c instead of growing col3.
    assert_position(&dense, "a", 0.0, 0.0);
    assert_position(&dense, "wide", 100.0, 0.0);
    assert_position(&dense, "c", 0.0, 50.0);
}

#[test]
fn column_flow_default_row_and_implicit_auto_tracks() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; }
        #a { width: 80px; height: 30px; }
        #b { width: 50px; height: 20px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 80.0, 0.0);
    assert_near(layout_box(&compilation, "grid").content.height, 30.0, "default auto row height");
    assert_near(layout_box(&compilation, "a").content.width, 80.0, "a width");
    assert_near(layout_box(&compilation, "b").content.width, 50.0, "b width");
}

#[test]
fn partial_definite_rows_and_columns_respect_axes_in_both_flows() {
    let row_markup = r#"
        <div id="grid">
            <div id="explicit" class="item"></div>
            <div id="row-only" class="item"></div>
            <div id="col-only" class="item"></div>
            <div id="auto1" class="item"></div>
            <div id="auto2" class="item"></div>
        </div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px 50px; }
        .item { width: 100px; height: 50px; }
        #explicit { grid-column: 2 / 3; grid-row: 1 / 2; }
        #row-only { grid-row: 2 / 3; }
        #col-only { grid-column: 2 / 3; }
    "#;
    let row = compile_html(row_markup, row_css);
    assert!(row.diagnostics.is_empty(), "{:?}", row.diagnostics.as_slice());
    assert_position(&row, "explicit", 100.0, 0.0);
    assert_position(&row, "row-only", 0.0, 50.0);
    assert_position(&row, "col-only", 100.0, 50.0);
    assert_position(&row, "auto1", 0.0, 0.0);
    assert_position(&row, "auto2", 0.0, 100.0);

    let col_markup = r#"
        <div id="grid">
            <div id="explicit" class="item"></div>
            <div id="col-only" class="item"></div>
            <div id="row-only" class="item"></div>
            <div id="auto1" class="item"></div>
            <div id="auto2" class="item"></div>
        </div>
    "#;
    let col_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 150px; grid-template-rows: 50px 50px 50px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 50px; }
        #explicit { grid-row: 2 / 3; grid-column: 1 / 2; }
        #col-only { grid-column: 2 / 3; }
        #row-only { grid-row: 2 / 3; }
    "#;
    let col = compile_html(col_markup, col_css);
    assert!(col.diagnostics.is_empty(), "{:?}", col.diagnostics.as_slice());
    assert_position(&col, "explicit", 0.0, 50.0);
    assert_position(&col, "col-only", 100.0, 0.0);
    assert_position(&col, "row-only", 100.0, 50.0);
    assert_position(&col, "auto1", 0.0, 0.0);
    // Sparse column cursor advances monotonically in column-major order and
    // stays on the placed start, so auto2 takes row 3 of column 1 rather than
    // revisiting the already occupied row 1 / row 2 and moving to column 3.
    assert_position(&col, "auto2", 0.0, 100.0);
}

#[test]
fn explicit_grid_overlap_warns_and_falls_back_in_both_flows() {
    let row_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
        #a, #b { grid-column: 1 / 2; grid-row: 1 / 2; }
    "#;
    let row = compile_html(row_markup, row_css);
    let warnings: Vec<&Diagnostic> = row
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.message == "explicit grid placement overlaps; the item is auto-placed"
        })
        .collect();
    assert_eq!(warnings.len(), 1, "{:?}", row.diagnostics.as_slice());
    assert_eq!(warnings[0].code, DiagnosticCode::LayoutFallback);
    assert!(warnings[0].element.is_some());
    assert_position(&row, "a", 0.0, 0.0);
    assert_position(&row, "b", 100.0, 0.0);

    let col_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let col_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 200px; height: 100px; grid-template-rows: 50px 50px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 50px; }
        #a, #b { grid-column: 1 / 2; grid-row: 1 / 2; }
    "#;
    let col = compile_html(col_markup, col_css);
    let col_warnings: Vec<&Diagnostic> = col
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.message == "explicit grid placement overlaps; the item is auto-placed"
        })
        .collect();
    assert_eq!(col_warnings.len(), 1, "{:?}", col.diagnostics.as_slice());
    assert_eq!(col_warnings[0].code, DiagnosticCode::LayoutFallback);
    assert_position(&col, "a", 0.0, 0.0);
    assert_position(&col, "b", 0.0, 50.0);
}

#[test]
fn grid_order_sorts_across_all_flows() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; height: 100px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
        #a { order: 2; }
        #b { order: -1; }
        #c { order: 0; }
        #d { order: -1; }
    "#;
    let row = compile_html(markup, &format!("{base}\n#grid {{ grid-auto-flow: row; }}"));
    let row_dense = compile_html(markup, &format!("{base}\n#grid {{ grid-auto-flow: row dense; }}"));
    let column = compile_html(markup, &format!("{base}\n#grid {{ grid-auto-flow: column; }}"));
    let column_dense = compile_html(
        markup,
        &format!("{base}\n#grid {{ grid-auto-flow: column dense; }}"),
    );
    for (label, compilation, order) in [
        ("row", &row, GridAutoFlow::Row),
        ("row dense", &row_dense, GridAutoFlow::RowDense),
        ("column", &column, GridAutoFlow::Column),
        ("column dense", &column_dense, GridAutoFlow::ColumnDense),
    ] {
        assert!(compilation.diagnostics.is_empty(), "{label}: {:?}", compilation.diagnostics.as_slice());
        assert_flow(compilation, "grid", order);
    }
    // Stable sorted sequence b(-1,index1), d(-1,index3), c(0,index2), a(2,index0).
    for compilation in [&row, &row_dense] {
        assert_position(compilation, "b", 0.0, 0.0);
        assert_position(compilation, "d", 100.0, 0.0);
        assert_position(compilation, "c", 0.0, 50.0);
        assert_position(compilation, "a", 100.0, 50.0);
    }
    for compilation in [&column, &column_dense] {
        assert_position(compilation, "b", 0.0, 0.0);
        assert_position(compilation, "d", 0.0, 50.0);
        assert_position(compilation, "c", 100.0, 0.0);
        assert_position(compilation, "a", 100.0, 50.0);
    }
}

#[test]
fn grid_track_sizing_fixed_fr_auto_gaps_and_spans_both_axes() {
    let row_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
            <div id="e" class="item"></div>
            <div id="f" class="item"></div>
            <div id="g" class="item"></div>
        </div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row; width: 300px; height: 200px; grid-template-columns: 50px 1fr 2fr; grid-template-rows: 30px 1fr auto; column-gap: 10px; row-gap: 10px; }
        .item { height: 20px; }
        #g { height: 25px; }
    "#;
    let row = compile_html(row_markup, row_css);
    assert!(row.diagnostics.is_empty(), "{:?}", row.diagnostics.as_slice());
    let col1 = 60.0;
    let col2 = 60.0 + 230.0 / 3.0 + 10.0;
    assert_position(&row, "a", 0.0, 0.0);
    assert_position(&row, "b", col1, 0.0);
    assert_position(&row, "c", col2, 0.0);
    assert_position(&row, "d", 0.0, 40.0);
    assert_position(&row, "e", col1, 40.0);
    assert_position(&row, "f", col2, 40.0);
    assert_position(&row, "g", 0.0, 175.0);
    assert_near(layout_box(&row, "grid").content.height, 200.0, "row flow grid height");

    let col_markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
            <div id="d" class="item"></div>
            <div id="e" class="item"></div>
            <div id="f" class="item"></div>
            <div id="g" class="item"></div>
        </div>
    "#;
    let col_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 300px; height: 200px; grid-template-rows: 30px 1fr auto; grid-template-columns: 50px 1fr 2fr; column-gap: 10px; row-gap: 10px; }
        .item { height: 20px; }
        #c, #f { height: 25px; }
    "#;
    let col = compile_html(col_markup, col_css);
    assert!(col.diagnostics.is_empty(), "{:?}", col.diagnostics.as_slice());
    assert_position(&col, "a", 0.0, 0.0);
    assert_position(&col, "b", 0.0, 40.0);
    assert_position(&col, "c", 0.0, 175.0);
    assert_position(&col, "d", col1, 0.0);
    assert_position(&col, "e", col1, 40.0);
    assert_position(&col, "f", col1, 175.0);
    assert_position(&col, "g", col2, 0.0);
    assert_near(layout_box(&col, "grid").content.height, 200.0, "column flow grid height");

    let span_col_markup = r#"
        <div id="grid">
            <div id="span" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let span_col_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 300px; grid-template-columns: auto auto; column-gap: 10px; }
        .item { height: 20px; }
        #span { grid-column: span 2; width: 120px; }
        #b { width: 30px; }
        #c { width: 20px; }
    "#;
    let span_col = compile_html(span_col_markup, span_col_css);
    assert!(span_col.diagnostics.is_empty(), "{:?}", span_col.diagnostics.as_slice());
    assert_position(&span_col, "span", 0.0, 0.0);
    assert_position(&span_col, "b", 0.0, 20.0);
    assert_position(&span_col, "c", 70.0, 20.0);
    assert_near(layout_box(&span_col, "span").content.width, 120.0, "span column cell width");

    let span_row_markup = r#"
        <div id="grid">
            <div id="span" class="item"></div>
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let span_row_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; row-gap: 10px; }
        .item { width: 100px; }
        #span { grid-column: 2 / 3; grid-row: span 2; height: 120px; }
        #a { height: 30px; }
        #b { height: 20px; }
    "#;
    let span_row = compile_html(span_row_markup, span_row_css);
    assert!(span_row.diagnostics.is_empty(), "{:?}", span_row.diagnostics.as_slice());
    assert_position(&span_row, "span", 100.0, 0.0);
    assert_position(&span_row, "a", 0.0, 0.0);
    assert_position(&span_row, "b", 0.0, 70.0);
    assert_near(layout_box(&span_row, "grid").content.height, 120.0, "span row grid height");
}

#[test]
fn nested_grids_layout_independently_with_flows() {
    let markup = r#"
        <div id="outer">
            <div id="o1" class="outer-item"></div>
            <div id="inner">
                <div id="i1" class="inner-item"></div>
                <div id="i2" class="inner-item"></div>
                <div id="i3" class="inner-item"></div>
            </div>
            <div id="o2" class="outer-item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #outer { display: grid; grid-auto-flow: column; width: 300px; height: 80px; grid-template-rows: 80px; grid-template-columns: 100px; column-gap: 10px; }
        .outer-item { width: 100px; height: 80px; }
        #inner { display: grid; grid-auto-flow: row dense; width: 100px; height: 80px; grid-template-columns: 40px 40px; grid-template-rows: 30px 30px; column-gap: 5px; row-gap: 5px; }
        .inner-item { width: 40px; height: 30px; }
        #i2 { grid-column: span 2; width: 80px; height: 30px; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_position(&compilation, "o1", 0.0, 0.0);
    assert_position(&compilation, "inner", 110.0, 0.0);
    assert_position(&compilation, "o2", 220.0, 0.0);
    assert_position(&compilation, "i1", 110.0, 0.0);
    assert_position(&compilation, "i2", 110.0, 35.0);
    assert_position(&compilation, "i3", 155.0, 0.0);
}

#[test]
fn grid_auto_flow_limits_warn_and_clamp_for_both_axes() {
    let row_limit_markup = r#"
        <div id="grid">
            <div id="fill"></div>
            <div id="over"></div>
            <div id="abort"></div>
        </div>
    "#;
    let row_limit_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 100px; grid-template-columns: 100px; grid-template-rows: 1px; }
        #fill { grid-column: 1 / 2; grid-row: 1 / span 10000; }
        #over, #abort { width: 100px; height: 10px; }
    "#;
    let row_limit = compile_html(row_limit_markup, row_limit_css);
    assert!(row_limit.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 rows; limiting to 10000"
    }), "{:?}", row_limit.diagnostics.as_slice());
    assert!(row_limit.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid auto-placement aborted after 10000 rows"
    }), "{:?}", row_limit.diagnostics.as_slice());

    let column_limit_markup = r#"
        <div id="grid">
            <div id="fill"></div>
            <div id="over"></div>
            <div id="abort"></div>
        </div>
    "#;
    let column_limit_css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: column; width: 100px; height: 100px; grid-template-rows: 1px; }
        #fill { grid-column: 1 / span 10000; grid-row: 1 / 2; }
        #over, #abort { width: 10px; height: 10px; }
    "#;
    let column_limit = compile_html(column_limit_markup, column_limit_css);
    assert!(column_limit.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 columns; limiting to 10000"
    }), "{:?}", column_limit.diagnostics.as_slice());
    assert!(column_limit.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid auto-placement aborted after 10000 columns"
    }), "{:?}", column_limit.diagnostics.as_slice());

    let tracks = format!("{} 1px", vec!["repeat(1000, 1px)"; 10].join(" "));
    let template_cols = format!(
        "html, body {{ margin: 0; }} #grid {{ display: grid; width: 100px; grid-template-columns: {tracks}; }}"
    );
    let template_cols_compilation =
        compile_html("<div id=\"grid\"></div>", &template_cols);
    assert!(template_cols_compilation.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 columns; limiting to 10000"
    }), "{:?}", template_cols_compilation.diagnostics.as_slice());

    let template_rows = format!(
        "html, body {{ margin: 0; }} #grid {{ display: grid; grid-auto-flow: column; width: 100px; height: 100px; grid-template-rows: {tracks}; }}"
    );
    let template_rows_compilation =
        compile_html("<div id=\"grid\"></div>", &template_rows);
    assert!(template_rows_compilation.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == DiagnosticCode::LayoutFallback
            && diagnostic.message == "grid has 10001 rows; limiting to 10000"
    }), "{:?}", template_rows_compilation.diagnostics.as_slice());
}

#[test]
fn grid_flow_ignores_float_clear_queues_absolute_and_is_noop_outside_grid() {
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
        #grid { display: grid; grid-auto-flow: row dense; width: 200px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 20px; }
        #a { float: left; clear: both; }
        .abs { position: absolute; left: 10px; top: 10px; width: 20px; height: 20px; }
        #block { width: 200px; }
        #c { grid-auto-flow: column; }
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
            .any(|diagnostic| diagnostic.message.contains("grid-auto-flow")),
        "supported grid-auto-flow must not diagnose: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 100.0, 0.0);
    assert_position(&compilation, "abs", 10.0, 10.0);
    assert_position(&compilation, "c", 0.0, 20.0);
    assert_position(&compilation, "d", 0.0, 40.0);
    assert_flow(&compilation, "grid", GridAutoFlow::RowDense);
    assert_flow(&compilation, "block", GridAutoFlow::Row);
}

#[test]
fn forced_state_grid_auto_flow_changes_layout() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid { display: grid; grid-auto-flow: row; width: 200px; grid-template-columns: 100px 100px; grid-template-rows: 50px 50px; }
        .item { width: 100px; height: 50px; }
        #grid:hover { grid-auto-flow: column; }
        #grid:focus { grid-auto-flow: column dense; }
    "#;
    let normal = compile_html(markup, css);
    assert!(normal.diagnostics.is_empty(), "{:?}", normal.diagnostics.as_slice());
    assert_position(&normal, "a", 0.0, 0.0);
    assert_position(&normal, "b", 100.0, 0.0);
    assert_position(&normal, "c", 0.0, 50.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("grid", InteractionState::Hover);
    let hovered = compile_html_states(markup, css, &hover);
    assert!(hovered.diagnostics.is_empty(), "{:?}", hovered.diagnostics.as_slice());
    assert_flow(&hovered, "grid", GridAutoFlow::Column);
    assert_position(&hovered, "a", 0.0, 0.0);
    assert_position(&hovered, "b", 0.0, 50.0);
    assert_position(&hovered, "c", 100.0, 0.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("grid", InteractionState::Focus);
    let focused = compile_html_states(markup, css, &focus);
    assert!(focused.diagnostics.is_empty(), "{:?}", focused.diagnostics.as_slice());
    assert_flow(&focused, "grid", GridAutoFlow::ColumnDense);
    assert_position(&focused, "a", 0.0, 0.0);
    assert_position(&focused, "b", 0.0, 50.0);
    assert_position(&focused, "c", 100.0, 0.0);
}
