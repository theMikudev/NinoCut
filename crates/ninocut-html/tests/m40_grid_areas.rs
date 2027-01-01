//! M40 CSS grid-template-areas and grid-area v1: parsing, limits, typed
//! diagnostics and fallback, shorthand expansion/omission rules, serde
//! defaults, cascade/inheritance/!important/var()/forced states, named area
//! layout across row/column flows, dense/sparse, order, spans, gaps,
//! area-only and implicit auto tracks, alignment, nested grids/flex, overlap
//! fallback, non-grid no-op, and default layout identity.

use ninocut_html::style::{
    BackgroundEdge, BackgroundPosition, BackgroundPositionComponent, Dimension,
};
use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates, GridArea,
    GridLine, GridPlacement, GridTemplateAreas, InteractionState, LayoutBox, NodeId, PropertyId,
    PropertyValue, Size, ValueContext, ValueErrorKind,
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

fn parse_areas(input: &str) -> GridTemplateAreas {
    match parse_declared_value(PropertyId::GridTemplateAreas, input, ValueContext::default()) {
        Ok(PropertyValue::GridTemplateAreas(areas)) => areas,
        Ok(other) => panic!("expected grid-template-areas for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid grid-template-areas {input:?}, got {error}"),
    }
}

fn parse_placement(property: PropertyId, input: &str) -> GridPlacement {
    match parse_declared_value(property, input, ValueContext::default()) {
        Ok(PropertyValue::GridPlacement(placement)) => placement,
        Ok(other) => panic!("expected placement for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid placement {input:?}, got {error}"),
    }
}

fn assert_value_error(
    property: PropertyId,
    input: &str,
    kind: ValueErrorKind,
    message: &str,
) {
    let error = parse_declared_value(property, input, ValueContext::default())
        .expect_err("expected value error");
    assert_eq!(error.kind, kind, "{property:?} {input:?}: {error:?}");
    assert_eq!(error.message, message, "{property:?} {input:?}");
    assert_eq!(error.property, property.as_str(), "{input:?}");
}

fn area_bounds(template: &GridTemplateAreas, name: &str) -> (usize, usize, usize, usize) {
    let area = template
        .area(name)
        .unwrap_or_else(|| panic!("missing area {name}"));
    (
        area.row_start,
        area.column_start,
        area.row_end,
        area.column_end,
    )
}

fn assert_area(
    compilation: &Compilation,
    id: &str,
    row_start: GridPlacement,
    column_start: GridPlacement,
    row_end: GridPlacement,
    column_end: GridPlacement,
) {
    let computed = style(compilation, id);
    assert_eq!(computed.grid_row.start, row_start, "html:{id} row-start");
    assert_eq!(
        computed.grid_column.start, column_start,
        "html:{id} column-start"
    );
    assert_eq!(computed.grid_row.end, row_end, "html:{id} row-end");
    assert_eq!(
        computed.grid_column.end, column_end,
        "html:{id} column-end"
    );
}

#[test]
fn grid_template_areas_parses_and_serializes() {
    assert!(is_supported_property("grid-template-areas"));
    assert_eq!(
        PropertyId::from_name("grid-template-areas"),
        Some(PropertyId::GridTemplateAreas)
    );
    assert_eq!(
        PropertyId::GridTemplateAreas.as_str(),
        "grid-template-areas"
    );
    assert!(ComputedStyle::default().grid_template_areas.is_none());
    assert!(ComputedStyle::initial().grid_template_areas.is_none());
    assert_eq!(
        ComputedStyle::default().grid_template_areas,
        GridTemplateAreas::default()
    );
    assert_eq!(GridLine::default(), GridLine { start: GridPlacement::Auto, end: GridPlacement::Auto });

    assert!(parse_areas("none").is_none());
    assert!(parse_areas("NONE").is_none());
    let empty = parse_areas("none");
    assert_eq!(empty.row_count(), 0);
    assert_eq!(empty.column_count(), 0);
    assert!(empty.area("a").is_none());

    let single = parse_areas(r#""a""#);
    assert_eq!(single.row_count(), 1);
    assert_eq!(single.column_count(), 1);
    assert!(!single.is_none());
    assert_eq!(area_bounds(&single, "a"), (0, 0, 1, 1));

    let two = parse_areas(r#""a b" "c b""#);
    assert_eq!(two.row_count(), 2);
    assert_eq!(two.column_count(), 2);
    assert_eq!(area_bounds(&two, "a"), (0, 0, 1, 1));
    assert_eq!(area_bounds(&two, "b"), (0, 1, 2, 2));
    assert_eq!(area_bounds(&two, "c"), (1, 0, 2, 1));
    let b = *two.area("b").expect("area b");
    assert_eq!(b.row_span(), 2);
    assert_eq!(b.column_span(), 1);

    let dots = parse_areas(r#""header header" "main .""#);
    assert_eq!(dots.row_count(), 2);
    assert_eq!(dots.column_count(), 2);
    assert_eq!(area_bounds(&dots, "header"), (0, 0, 1, 2));
    assert_eq!(area_bounds(&dots, "main"), (1, 0, 2, 1));

    let multi_dots = parse_areas(r#""a ... . b""#);
    assert_eq!(multi_dots.row_count(), 1);
    assert_eq!(multi_dots.column_count(), 4);
    assert_eq!(area_bounds(&multi_dots, "a"), (0, 0, 1, 1));
    assert_eq!(area_bounds(&multi_dots, "b"), (0, 3, 1, 4));

    let tabbed = parse_areas("\"a\tb\"");
    assert_eq!(tabbed.row_count(), 1);
    assert_eq!(tabbed.column_count(), 2);
    assert_eq!(area_bounds(&tabbed, "a"), (0, 0, 1, 1));
    assert_eq!(area_bounds(&tabbed, "b"), (0, 1, 1, 2));

    let cases = parse_areas(r#""Main main""#);
    assert_eq!(cases.row_count(), 1);
    assert_eq!(cases.column_count(), 2);
    assert_eq!(area_bounds(&cases, "Main"), (0, 0, 1, 1));
    assert_eq!(area_bounds(&cases, "main"), (0, 1, 1, 2));

    let idents = parse_areas(r#""a-b _c é --x -x""#);
    assert_eq!(idents.row_count(), 1);
    assert_eq!(idents.column_count(), 5);
    for (index, name) in ["a-b", "_c", "é", "--x", "-x"].iter().enumerate() {
        assert_eq!(
            area_bounds(&idents, name),
            (0, index, 1, index + 1),
            "{name}"
        );
    }

    let dots_only = parse_areas(r#""...""#);
    assert_eq!(dots_only.row_count(), 1);
    assert_eq!(dots_only.column_count(), 1);
    assert!(dots_only.areas.is_empty());
    assert!(!dots_only.is_none());

    let compiled = compile_html(
        r#"<div id="styled"></div>"#,
        r#"html, body { margin: 0; } #styled { grid-template-areas: "a b" "c d"; grid-area: b / 2 / 3 / 4; }"#,
    );
    assert!(compiled.diagnostics.is_empty(), "{:?}", compiled.diagnostics.as_slice());
    let computed = style(&compiled, "styled");
    assert_eq!(computed.grid_template_areas.row_count(), 2);
    assert_eq!(area_bounds(&computed.grid_template_areas, "d"), (1, 1, 2, 2));
    assert_area(
        &compiled,
        "styled",
        GridPlacement::NamedArea("b".into()),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );

    let mut roundtrip_style = computed.clone();
    roundtrip_style.background_position = BackgroundPosition {
        x: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Left,
            offset: Dimension::Px(0.0),
        },
        y: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Top,
            offset: Dimension::Px(0.0),
        },
    };
    let mut serialized =
        serde_json::to_value(&roundtrip_style).expect("serialize computed style");
    assert!(serialized
        .as_object_mut()
        .expect("style object")
        .remove("grid_template_areas")
        .is_some());
    let restored: ComputedStyle =
        serde_json::from_value(serialized).expect("deserialize computed style");
    assert!(restored.grid_template_areas.is_none());

    let template_json = serde_json::to_value(&two).expect("serialize template");
    assert_eq!(template_json["row_count"].as_u64(), Some(2));
    assert_eq!(template_json["column_count"].as_u64(), Some(2));
    assert_eq!(template_json["areas"]["b"]["row_start"].as_u64(), Some(0));
    assert_eq!(template_json["areas"]["b"]["row_end"].as_u64(), Some(2));
    let mut partial = template_json.as_object().expect("template object").clone();
    partial.remove("areas");
    partial.remove("row_count");
    partial.remove("column_count");
    let restored_template: GridTemplateAreas =
        serde_json::from_value(serde_json::Value::Object(partial)).expect("default template");
    assert_eq!(restored_template, GridTemplateAreas::default());

    let named = GridPlacement::NamedArea("main".into());
    let placement_json = serde_json::to_value(&named).expect("serialize placement");
    assert_eq!(placement_json["kind"], "named_area");
    assert_eq!(placement_json["value"], "main");
    let restored_named: GridPlacement =
        serde_json::from_value(placement_json).expect("deserialize placement");
    assert_eq!(restored_named, named);

    let area = GridArea {
        row_start: 1,
        column_start: 2,
        row_end: 3,
        column_end: 5,
    };
    assert_eq!(area.row_span(), 2);
    assert_eq!(area.column_span(), 3);
    let area_json = serde_json::to_value(area).expect("serialize area");
    let restored_area: GridArea = serde_json::from_value(area_json).expect("deserialize area");
    assert_eq!(restored_area, area);
}

#[test]
fn grid_template_areas_diagnostics_compile_and_fallback() {
    let keep = parse_areas(r#""keep""#);
    let invalid_cases = [
        ("empty", "", "expected none or one or more quoted strings"),
        ("spaces", "   ", "expected none or one or more quoted strings"),
        ("ident", "foo", "expected none or one or more quoted strings"),
        ("unquoted", "a b", "expected none or one or more quoted strings"),
        ("adjacent", "\"a\"\"b\"", "expected none or one or more quoted strings"),
        ("comma", "\"a\", \"b\"", "expected none or one or more quoted strings"),
        (
            "row2-token",
            "\"a\" \"b*\"",
            "grid-template-areas row 2 contains an invalid cell token",
        ),
        (
            "row1-token",
            "\"a:b\"",
            "grid-template-areas row 1 contains an invalid cell token",
        ),
        (
            "digit-ident",
            "\"1st\"",
            "grid-template-areas cell \"1st\" is not a valid CSS identifier",
        ),
        (
            "dash-ident",
            "\"-\"",
            "grid-template-areas cell \"-\" is not a valid CSS identifier",
        ),
        (
            "empty-row",
            "\"\"",
            "grid-template-areas rows must contain at least one cell",
        ),
        (
            "blank-row",
            "\"   \"",
            "grid-template-areas rows must contain at least one cell",
        ),
        (
            "ragged",
            "\"a\" \"a b\"",
            "grid-template-areas rows must have the same number of cells",
        ),
        (
            "l-shape",
            "\"a a\" \"a b\"",
            "grid-template-areas area \"a\" is not a single filled rectangle",
        ),
        (
            "disconnected",
            "\"a .\" \". a\"",
            "grid-template-areas area \"a\" is not a single filled rectangle",
        ),
    ];
    let unsupported_cases = [
        (
            "inherit",
            "inherit",
            "grid-template-areas: inherit CSS-wide keyword is outside the supported subset",
        ),
        (
            "initial",
            "initial",
            "grid-template-areas: initial CSS-wide keyword is outside the supported subset",
        ),
        (
            "unset",
            "unset",
            "grid-template-areas: unset CSS-wide keyword is outside the supported subset",
        ),
        (
            "revert",
            "revert",
            "grid-template-areas: revert CSS-wide keyword is outside the supported subset",
        ),
        (
            "revert-layer",
            "revert-layer",
            "grid-template-areas: revert-layer CSS-wide keyword is outside the supported subset",
        ),
        (
            "mixed-inherit",
            "\"a\" INHERIT",
            "grid-template-areas: INHERIT CSS-wide keyword is outside the supported subset",
        ),
        (
            "calc",
            "calc(1)",
            "grid-template-areas: calc() is outside the supported subset",
        ),
        (
            "minmax",
            "\"a\" minmax(1px, 2px)",
            "grid-template-areas: minmax() is outside the supported subset",
        ),
    ];

    for (id, value, message) in &invalid_cases {
        assert_value_error(
            PropertyId::GridTemplateAreas,
            value,
            ValueErrorKind::Invalid,
            message,
        );
        let _ = id;
    }
    for (_, value, message) in &unsupported_cases {
        assert_value_error(
            PropertyId::GridTemplateAreas,
            value,
            ValueErrorKind::Unsupported,
            message,
        );
    }
    let compile_invalid: Vec<_> = invalid_cases
        .iter()
        .filter(|(id, _, _)| *id != "empty" && *id != "spaces")
        .collect();
    let mut markup = String::from(
        "<div id=\"inline-bad\" style='grid-template-areas: \"keep\"; grid-template-areas: \"1st\";'></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in compile_invalid
        .iter()
        .copied()
        .chain(unsupported_cases.iter())
    {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ grid-template-areas: \"keep\"; grid-template-areas: {value}; }}\n"
        ));
    }
    markup.push_str(
        "<div id=\"initial-invalid\"></div>\n<div id=\"initial-unsupported\"></div>\n<div id=\"supported-none\"></div>\n<div id=\"supported-reset\"></div>\n",
    );
    css.push_str(
        "#initial-invalid { grid-template-areas: \"1st\"; }\n#initial-unsupported { grid-template-areas: inherit; }\n#supported-none { grid-template-areas: none; }\n#supported-reset { grid-template-areas: \"keep\"; grid-template-areas: NONE; }\n",
    );
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "grid-template-areas must be supported: {:?}",
        compilation.diagnostics.as_slice()
    );
    assert_eq!(
        compilation.diagnostics.len(),
        compile_invalid.len() + unsupported_cases.len() + 3,
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message) in &compile_invalid {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, DiagnosticCode::InvalidValue, "{diagnostic:?}");
        assert_eq!(diagnostic.message.as_str(), *message, "{selector}");
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_eq!(style(&compilation, id).grid_template_areas, keep, "{id}");
    }
    for (id, _, message) in &unsupported_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::UnsupportedValue,
            "{diagnostic:?}"
        );
        assert_eq!(diagnostic.message.as_str(), *message, "{selector}");
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_eq!(style(&compilation, id).grid_template_areas, keep, "{id}");
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(inline.message.contains("1st"), "{inline:?}");
    assert!(inline.location.is_some(), "{inline:?}");
    assert!(inline.message.contains("not a valid CSS identifier"), "{inline:?}");
    assert_eq!(
        style(&compilation, "inline-bad").grid_template_areas,
        keep
    );
    let initial_invalid = diagnostic_for(&compilation, "#initial-invalid");
    assert_eq!(
        initial_invalid.code,
        DiagnosticCode::InvalidValue,
        "{initial_invalid:?}"
    );
    assert!(style(&compilation, "initial-invalid")
        .grid_template_areas
        .is_none());
    let initial_unsupported = diagnostic_for(&compilation, "#initial-unsupported");
    assert_eq!(
        initial_unsupported.code,
        DiagnosticCode::UnsupportedValue,
        "{initial_unsupported:?}"
    );
    assert!(style(&compilation, "initial-unsupported")
        .grid_template_areas
        .is_none());
    assert!(style(&compilation, "supported-none")
        .grid_template_areas
        .is_none());
    assert!(style(&compilation, "supported-reset")
        .grid_template_areas
        .is_none());
}

#[test]
fn grid_template_areas_enforces_limits() {
    let rows = (0..1001)
        .map(|_| "\"a\"".to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert_value_error(
        PropertyId::GridTemplateAreas,
        &rows,
        ValueErrorKind::Invalid,
        "grid-template-areas accepts at most 1000 rows",
    );
    let columns = (0..1001)
        .map(|_| ".".to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let columns = format!("\"{columns}\"");
    assert_value_error(
        PropertyId::GridTemplateAreas,
        &columns,
        ValueErrorKind::Invalid,
        "grid-template-areas accepts at most 1000 columns",
    );
    let row1 = (0..501)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join(" ");
    let row2 = (501..1002)
        .map(|index| format!("n{index}"))
        .collect::<Vec<_>>()
        .join(" ");
    let names = format!("\"{row1}\" \"{row2}\"");
    assert_value_error(
        PropertyId::GridTemplateAreas,
        &names,
        ValueErrorKind::Invalid,
        "grid-template-areas accepts at most 1000 named areas",
    );
    let max_name = "a".repeat(128);
    let parsed = parse_areas(&format!("\"{max_name}\""));
    assert_eq!(area_bounds(&parsed, &max_name), (0, 0, 1, 1));
    let too_long = "a".repeat(129);
    assert_value_error(
        PropertyId::GridTemplateAreas,
        &format!("\"{too_long}\""),
        ValueErrorKind::Invalid,
        "grid-template-areas area names must be at most 128 characters",
    );
}

#[test]
fn grid_area_and_named_longhands_parse_placements() {
    assert!(is_supported_property("grid-area"));
    assert_eq!(PropertyId::from_name("grid-area"), None);
    let context = ValueContext::default();
    for property in [
        PropertyId::GridRowStart,
        PropertyId::GridColumnStart,
        PropertyId::GridRowEnd,
        PropertyId::GridColumnEnd,
    ] {
        assert!(is_supported_property(property.as_str()));
    }
    for (property, input, expected) in [
        (
            PropertyId::GridRowStart,
            "main",
            GridPlacement::NamedArea("main".into()),
        ),
        (
            PropertyId::GridColumnStart,
            "Main",
            GridPlacement::NamedArea("Main".into()),
        ),
        (
            PropertyId::GridRowEnd,
            "-foo",
            GridPlacement::NamedArea("-foo".into()),
        ),
        (
            PropertyId::GridColumnEnd,
            "none",
            GridPlacement::NamedArea("none".into()),
        ),
        (PropertyId::GridRowStart, "auto", GridPlacement::Auto),
        (PropertyId::GridRowStart, "AUTO", GridPlacement::Auto),
        (PropertyId::GridRowStart, "2", GridPlacement::Line(2)),
        (PropertyId::GridColumnEnd, "span 3", GridPlacement::Span(3)),
    ] {
        assert_eq!(parse_placement(property, input), expected, "{property:?} {input:?}");
        match parse_declared_value(property, input, context) {
            Ok(PropertyValue::GridPlacement(value)) => assert_eq!(value, expected),
            other => panic!("unexpected parse result for {input:?}: {other:?}"),
        }
    }

    for property in [
        PropertyId::GridRowStart,
        PropertyId::GridColumnStart,
        PropertyId::GridRowEnd,
        PropertyId::GridColumnEnd,
    ] {
        assert_value_error(
            property,
            "0",
            ValueErrorKind::Invalid,
            "grid lines are one-based",
        );
        assert_value_error(
            property,
            "-1",
            ValueErrorKind::Unsupported,
            "negative grid lines are not supported",
        );
        assert_value_error(
            property,
            "span",
            ValueErrorKind::Unsupported,
            "supported grid placements are auto, <line>, span <count> and <custom-ident>",
        );
        assert_value_error(
            property,
            "2px",
            ValueErrorKind::Unsupported,
            "supported grid placements are auto, <line>, span <count> and <custom-ident>",
        );
        assert_value_error(
            property,
            "calc(1)",
            ValueErrorKind::Unsupported,
            "supported grid placements are auto, <line>, span <count> and <custom-ident>",
        );
        assert_value_error(
            property,
            "span 0",
            ValueErrorKind::Invalid,
            "expected a grid placement",
        );
        assert_value_error(
            property,
            "span foo",
            ValueErrorKind::Invalid,
            "expected a grid placement",
        );
        assert_value_error(
            property,
            "main side",
            ValueErrorKind::Invalid,
            "expected a grid placement",
        );
        let keyword = format!(
            "{}: inherit CSS-wide keyword is outside the supported subset",
            property.as_str()
        );
        assert_value_error(
            property,
            "inherit",
            ValueErrorKind::Unsupported,
            &keyword,
        );
        let keyword = format!(
            "{}: revert-layer CSS-wide keyword is outside the supported subset",
            property.as_str()
        );
        assert_value_error(
            property,
            "revert-layer",
            ValueErrorKind::Unsupported,
            &keyword,
        );
    }
}

#[test]
fn grid_area_shorthand_and_grid_row_column_expand_named_lines() {
    let markup = r#"
        <div id="area-single-name"></div>
        <div id="area-single-auto"></div>
        <div id="area-single-line"></div>
        <div id="area-single-span"></div>
        <div id="area-two-names"></div>
        <div id="area-two-lines"></div>
        <div id="area-three-names"></div>
        <div id="area-three-lines"></div>
        <div id="area-four-mixed"></div>
        <div id="area-four-lines"></div>
        <div id="area-spans"></div>
        <div id="area-line-named"></div>
        <div id="area-case"></div>
        <div id="area-whitespace"></div>
        <div id="row-single-name"></div>
        <div id="column-single-name"></div>
        <div id="row-two"></div>
        <div id="column-two"></div>
        <div id="row-line"></div>
        <div id="column-span"></div>
        <div id="row-mixed"></div>
        <div id="longhands-named"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #area-single-name { grid-area: main; }
        #area-single-auto { grid-area: auto; }
        #area-single-line { grid-area: 2; }
        #area-single-span { grid-area: span 2; }
        #area-two-names { grid-area: main / side; }
        #area-two-lines { grid-area: 1 / 2; }
        #area-three-names { grid-area: main / side / end; }
        #area-three-lines { grid-area: 1 / 2 / 3; }
        #area-four-mixed { grid-area: main / 2 / 3 / 4; }
        #area-four-lines { grid-area: 2 / 3 / 4 / 5; }
        #area-spans { grid-area: span 2 / span 3; }
        #area-line-named { grid-area: 2 / main; }
        #area-case { grid-area: Main; }
        #area-whitespace { grid-area: main/2/3/4; }
        #row-single-name { grid-row: main; }
        #column-single-name { grid-column: main; }
        #row-two { grid-row: main / side; }
        #column-two { grid-column: main / 2; }
        #row-line { grid-row: 2; }
        #column-span { grid-column: span 2 / 4; }
        #row-mixed { grid-row: 2 / span 3; }
        #longhands-named { grid-row-start: main; grid-column-start: side; grid-row-end: end; grid-column-end: fin; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty)
    );

    let named = |name: &str| GridPlacement::NamedArea(name.to_string());
    assert_area(
        &compilation,
        "area-single-name",
        named("main"),
        named("main"),
        named("main"),
        named("main"),
    );
    assert_area(
        &compilation,
        "area-single-auto",
        GridPlacement::Auto,
        GridPlacement::Auto,
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-single-line",
        GridPlacement::Line(2),
        GridPlacement::Auto,
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-single-span",
        GridPlacement::Span(2),
        GridPlacement::Auto,
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-two-names",
        named("main"),
        named("side"),
        named("main"),
        named("side"),
    );
    assert_area(
        &compilation,
        "area-two-lines",
        GridPlacement::Line(1),
        GridPlacement::Line(2),
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-three-names",
        named("main"),
        named("side"),
        named("end"),
        named("side"),
    );
    assert_area(
        &compilation,
        "area-three-lines",
        GridPlacement::Line(1),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-four-mixed",
        named("main"),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );
    assert_area(
        &compilation,
        "area-four-lines",
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
        GridPlacement::Line(5),
    );
    assert_area(
        &compilation,
        "area-spans",
        GridPlacement::Span(2),
        GridPlacement::Span(3),
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "area-line-named",
        GridPlacement::Line(2),
        named("main"),
        GridPlacement::Auto,
        named("main"),
    );
    assert_area(
        &compilation,
        "area-case",
        named("Main"),
        named("Main"),
        named("Main"),
        named("Main"),
    );
    assert_area(
        &compilation,
        "area-whitespace",
        named("main"),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );
    assert_area(
        &compilation,
        "row-single-name",
        named("main"),
        GridPlacement::Auto,
        named("main"),
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "column-single-name",
        GridPlacement::Auto,
        named("main"),
        GridPlacement::Auto,
        named("main"),
    );
    assert_area(
        &compilation,
        "row-two",
        named("main"),
        GridPlacement::Auto,
        named("side"),
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "column-two",
        GridPlacement::Auto,
        named("main"),
        GridPlacement::Auto,
        GridPlacement::Line(2),
    );
    assert_area(
        &compilation,
        "row-line",
        GridPlacement::Line(2),
        GridPlacement::Auto,
        GridPlacement::Auto,
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "column-span",
        GridPlacement::Auto,
        GridPlacement::Span(2),
        GridPlacement::Auto,
        GridPlacement::Line(4),
    );
    assert_area(
        &compilation,
        "row-mixed",
        GridPlacement::Line(2),
        GridPlacement::Auto,
        GridPlacement::Span(3),
        GridPlacement::Auto,
    );
    assert_area(
        &compilation,
        "longhands-named",
        named("main"),
        named("side"),
        named("end"),
        named("fin"),
    );
}

#[test]
fn grid_area_shorthand_errors_apply_no_partial_longhands() {
    let invalid_cases = [
        ("too-many", "1 / 2 / 3 / 4 / 5", "expected one to four grid lines separated by /"),
        ("leading-slash", "/ 2", "expected one to four grid lines separated by /"),
        ("trailing-slash", "1 /", "expected one to four grid lines separated by /"),
        ("double-slash", "1 // 2", "expected one to four grid lines separated by /"),
        ("zero", "0", "grid lines are one-based"),
        ("second-zero", "1 / 0 / 3 / 4", "grid lines are one-based"),
        ("span-zero", "span 0", "expected a grid placement"),
        ("span-word", "span foo", "expected a grid placement"),
        ("multi-word", "1 2", "expected a grid placement"),
    ];
    let unsupported_cases = [
        ("negative", "-1", "negative grid lines are not supported"),
        ("second-negative", "1 / -2", "negative grid lines are not supported"),
        ("span-alone", "span", "supported grid placements are auto, <line>, span <count> and <custom-ident>"),
        ("dimension", "2px", "supported grid placements are auto, <line>, span <count> and <custom-ident>"),
        ("calc", "calc(1)", "supported grid placements are auto, <line>, span <count> and <custom-ident>"),
        ("inherit", "inherit", "grid-area: inherit CSS-wide keyword is outside the supported subset"),
        ("initial", "initial", "grid-area: initial CSS-wide keyword is outside the supported subset"),
        ("unset", "unset", "grid-area: unset CSS-wide keyword is outside the supported subset"),
        ("revert", "revert", "grid-area: revert CSS-wide keyword is outside the supported subset"),
        ("revert-layer", "revert-layer", "grid-area: revert-layer CSS-wide keyword is outside the supported subset"),
    ];

    let mut markup = String::from(
        "<div id=\"inline-bad\" style='grid-area: 1 / 2 / 3 / 4; grid-area: inherit;'></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ grid-area: 1 / 2 / 3 / 4; grid-area: {value}; }}\n"
        ));
    }
    markup.push_str(
        "<div id=\"row-bad\"></div>\n<div id=\"column-bad\"></div>\n<div id=\"row-initial\"></div>\n<div id=\"column-good\"></div>\n",
    );
    css.push_str(
        "#row-bad { grid-row: main / side; grid-row: 1 / 2 / 3; }\n#column-bad { grid-column: main / side; grid-column: 0; }\n#row-initial { grid-row: inherit; }\n#column-good { grid-column: main; }\n",
    );

    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty)
    );
    assert_eq!(
        compilation.diagnostics.len(),
        invalid_cases.len() + unsupported_cases.len() + 4,
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message) in &invalid_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(diagnostic.code, DiagnosticCode::InvalidValue, "{diagnostic:?}");
        assert_eq!(diagnostic.message.as_str(), *message, "{selector}");
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_area(
            &compilation,
            id,
            GridPlacement::Line(1),
            GridPlacement::Line(2),
            GridPlacement::Line(3),
            GridPlacement::Line(4),
        );
    }
    for (id, _, message) in &unsupported_cases {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::UnsupportedValue,
            "{diagnostic:?}"
        );
        assert_eq!(diagnostic.message.as_str(), *message, "{selector}");
        assert_area(
            &compilation,
            id,
            GridPlacement::Line(1),
            GridPlacement::Line(2),
            GridPlacement::Line(3),
            GridPlacement::Line(4),
        );
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::UnsupportedValue, "{inline:?}");
    assert_eq!(
        inline.message,
        "grid-area: inherit CSS-wide keyword is outside the supported subset"
    );
    assert_area(
        &compilation,
        "inline-bad",
        GridPlacement::Line(1),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );

    let row_bad = diagnostic_for(&compilation, "#row-bad");
    assert_eq!(row_bad.code, DiagnosticCode::InvalidValue, "{row_bad:?}");
    assert_eq!(row_bad.message, "expected a grid placement");
    assert_eq!(
        style(&compilation, "row-bad").grid_row.start,
        GridPlacement::NamedArea("main".into())
    );
    assert_eq!(
        style(&compilation, "row-bad").grid_row.end,
        GridPlacement::NamedArea("side".into())
    );

    let column_bad = diagnostic_for(&compilation, "#column-bad");
    assert_eq!(column_bad.code, DiagnosticCode::InvalidValue, "{column_bad:?}");
    assert_eq!(column_bad.message, "grid lines are one-based");
    assert_eq!(
        style(&compilation, "column-bad").grid_column.start,
        GridPlacement::NamedArea("main".into())
    );
    assert_eq!(
        style(&compilation, "column-bad").grid_column.end,
        GridPlacement::NamedArea("side".into())
    );

    let row_initial = diagnostic_for(&compilation, "#row-initial");
    assert_eq!(
        row_initial.code,
        DiagnosticCode::UnsupportedValue,
        "{row_initial:?}"
    );
    assert_eq!(
        row_initial.message,
        "grid-row: inherit CSS-wide keyword is outside the supported subset"
    );
    assert_eq!(style(&compilation, "row-initial").grid_row, GridLine::default());
    assert_area(
        &compilation,
        "column-good",
        GridPlacement::Auto,
        GridPlacement::NamedArea("main".into()),
        GridPlacement::Auto,
        GridPlacement::NamedArea("main".into()),
    );
}

#[test]
fn grid_areas_cascade_var_inline_and_forced_states() {
    let html = r#"
        <div id="root"></div>
        <div id="parent">
            <div id="child"><div id="grand"></div></div>
        </div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="important-late"></div>
        <div id="specificity"></div>
        <div id="var-template"></div>
        <div id="var-fallback"></div>
        <div id="var-area"></div>
        <div id="var-area-fallback"></div>
        <div id="inline" style='grid-template-areas: "i1 i2"; grid-area: i2;'></div>
        <div id="longhand-after-shorthand"></div>
        <div id="shorthand-after-longhand"></div>
        <div id="reset"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { grid-template-areas: "p"; grid-area: p; }
        #duplicate { grid-template-areas: "first"; grid-template-areas: "second"; grid-area: copied; grid-area: 1 / 2 / 3 / 4; }
        #important { grid-template-areas: "imp" !important; grid-area: imp !important; }
        #important { grid-template-areas: "late"; grid-area: late; }
        #important-late { grid-template-areas: "low"; grid-area: low; }
        #important-late { grid-template-areas: "late" !important; grid-area: late !important; }
        #specificity { grid-template-areas: "low"; grid-area: low; }
        div#specificity { grid-template-areas: "high"; grid-area: high; }
        #var-template { --t: "a b" "c d"; grid-template-areas: var(--t); }
        #var-fallback { grid-template-areas: var(--missing, "x y"); }
        #var-area { --a: main / 2 / 3 / 4; grid-area: var(--a); }
        #var-area-fallback { grid-area: var(--missing, main); }
        #inline { grid-template-areas: "low"; grid-area: low; }
        #longhand-after-shorthand { grid-area: a; grid-row-start: 2; }
        #shorthand-after-longhand { grid-row-start: 2; grid-area: b; }
        #reset { grid-template-areas: "a"; grid-template-areas: none; grid-area: a; grid-area: auto; }
        #state { grid-template-areas: "s1 s2"; }
        #state:hover { grid-template-areas: "h1 h2 h3"; grid-area: h2; }
        #state:focus { grid-area: f1 / 2 / 3 / 4; }
        #state:active { grid-template-areas: "a1" "a2"; }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());

    assert!(style(&compilation, "root").grid_template_areas.is_none());
    assert_eq!(style(&compilation, "root").grid_row, GridLine::default());
    assert_eq!(
        area_bounds(&style(&compilation, "parent").grid_template_areas, "p"),
        (0, 0, 1, 1)
    );
    assert_area(
        &compilation,
        "parent",
        GridPlacement::NamedArea("p".into()),
        GridPlacement::NamedArea("p".into()),
        GridPlacement::NamedArea("p".into()),
        GridPlacement::NamedArea("p".into()),
    );
    for id in ["child", "grand"] {
        assert!(style(&compilation, id).grid_template_areas.is_none(), "{id}");
        assert_eq!(style(&compilation, id).grid_row, GridLine::default(), "{id}");
        assert_eq!(style(&compilation, id).grid_column, GridLine::default(), "{id}");
    }
    let parent = style(&compilation, "parent");
    let inherited = ComputedStyle::inherited_from(parent);
    assert!(inherited.grid_template_areas.is_none());
    assert_eq!(inherited.grid_row, GridLine::default());
    assert_eq!(inherited.grid_column, GridLine::default());

    assert_eq!(
        area_bounds(&style(&compilation, "duplicate").grid_template_areas, "second"),
        (0, 0, 1, 1)
    );
    assert_area(
        &compilation,
        "duplicate",
        GridPlacement::Line(1),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );
    assert_eq!(
        area_bounds(&style(&compilation, "important").grid_template_areas, "imp"),
        (0, 0, 1, 1)
    );
    assert_area(
        &compilation,
        "important",
        GridPlacement::NamedArea("imp".into()),
        GridPlacement::NamedArea("imp".into()),
        GridPlacement::NamedArea("imp".into()),
        GridPlacement::NamedArea("imp".into()),
    );
    assert_eq!(
        area_bounds(
            &style(&compilation, "important-late").grid_template_areas,
            "late"
        ),
        (0, 0, 1, 1)
    );
    assert_area(
        &compilation,
        "important-late",
        GridPlacement::NamedArea("late".into()),
        GridPlacement::NamedArea("late".into()),
        GridPlacement::NamedArea("late".into()),
        GridPlacement::NamedArea("late".into()),
    );
    assert_eq!(
        area_bounds(
            &style(&compilation, "specificity").grid_template_areas,
            "high"
        ),
        (0, 0, 1, 1)
    );
    assert_area(
        &compilation,
        "specificity",
        GridPlacement::NamedArea("high".into()),
        GridPlacement::NamedArea("high".into()),
        GridPlacement::NamedArea("high".into()),
        GridPlacement::NamedArea("high".into()),
    );
    let var_template = &style(&compilation, "var-template").grid_template_areas;
    assert_eq!(var_template.row_count(), 2);
    assert_eq!(var_template.column_count(), 2);
    assert_eq!(area_bounds(var_template, "d"), (1, 1, 2, 2));
    let fallback_template = &style(&compilation, "var-fallback").grid_template_areas;
    assert_eq!(fallback_template.row_count(), 1);
    assert_eq!(fallback_template.column_count(), 2);
    assert_eq!(area_bounds(fallback_template, "y"), (0, 1, 1, 2));
    assert_area(
        &compilation,
        "var-area",
        GridPlacement::NamedArea("main".into()),
        GridPlacement::Line(2),
        GridPlacement::Line(3),
        GridPlacement::Line(4),
    );
    assert_area(
        &compilation,
        "var-area-fallback",
        GridPlacement::NamedArea("main".into()),
        GridPlacement::NamedArea("main".into()),
        GridPlacement::NamedArea("main".into()),
        GridPlacement::NamedArea("main".into()),
    );
    assert_eq!(
        area_bounds(&style(&compilation, "inline").grid_template_areas, "i2"),
        (0, 1, 1, 2)
    );
    assert_area(
        &compilation,
        "inline",
        GridPlacement::NamedArea("i2".into()),
        GridPlacement::NamedArea("i2".into()),
        GridPlacement::NamedArea("i2".into()),
        GridPlacement::NamedArea("i2".into()),
    );
    assert_area(
        &compilation,
        "longhand-after-shorthand",
        GridPlacement::Line(2),
        GridPlacement::NamedArea("a".into()),
        GridPlacement::NamedArea("a".into()),
        GridPlacement::NamedArea("a".into()),
    );
    assert_area(
        &compilation,
        "shorthand-after-longhand",
        GridPlacement::NamedArea("b".into()),
        GridPlacement::NamedArea("b".into()),
        GridPlacement::NamedArea("b".into()),
        GridPlacement::NamedArea("b".into()),
    );
    assert!(style(&compilation, "reset").grid_template_areas.is_none());
    assert_eq!(style(&compilation, "reset").grid_row, GridLine::default());
    assert_eq!(style(&compilation, "reset").grid_column, GridLine::default());

    for (state, expected_rows, expected_cols, placement) in [
        (
            InteractionState::Hover,
            1,
            3,
            (
                GridPlacement::NamedArea("h2".into()),
                GridPlacement::NamedArea("h2".into()),
                GridPlacement::NamedArea("h2".into()),
                GridPlacement::NamedArea("h2".into()),
            ),
        ),
        (
            InteractionState::Focus,
            1,
            2,
            (
                GridPlacement::NamedArea("f1".into()),
                GridPlacement::Line(2),
                GridPlacement::Line(3),
                GridPlacement::Line(4),
            ),
        ),
        (
            InteractionState::Active,
            2,
            1,
            (
                GridPlacement::Auto,
                GridPlacement::Auto,
                GridPlacement::Auto,
                GridPlacement::Auto,
            ),
        ),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let compilation = compile_html_states(html, css, &forced);
        assert!(
            compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            compilation.diagnostics.as_slice()
        );
        let template = &style(&compilation, "state").grid_template_areas;
        assert_eq!(template.row_count(), expected_rows, "{state:?}");
        assert_eq!(template.column_count(), expected_cols, "{state:?}");
        let (rs, cs, re, ce) = placement;
        assert_area(&compilation, "state", rs, cs, re, ce);
        assert!(style(&compilation, "state-child").grid_template_areas.is_none());
        assert_eq!(
            style(&compilation, "state-child").grid_row,
            GridLine::default()
        );
    }
}

#[test]
fn named_areas_place_items_and_span_tracks() {
    let markup = r#"
        <div id="grid">
            <div id="header"></div>
            <div id="nav"></div>
            <div id="main"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 210px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            grid-template-areas: "header header" "nav main";
            column-gap: 10px;
            row-gap: 10px;
        }
        #header { grid-area: header; }
        #nav { grid-area: nav; }
        #main { grid-area: main; }
    "#;
    let compilation = compile_html(markup, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    assert_position(&compilation, "header", 0.0, 0.0);
    assert_size(&compilation, "header", 210.0, 50.0);
    assert_position(&compilation, "nav", 0.0, 60.0);
    assert_size(&compilation, "nav", 100.0, 50.0);
    assert_position(&compilation, "main", 110.0, 60.0);
    assert_size(&compilation, "main", 100.0, 50.0);
    assert_near(
        layout_box(&compilation, "grid").content.height,
        110.0,
        "grid content height",
    );
}

#[test]
fn area_only_tracks_use_auto_patterns_in_row_and_column_flow() {
    let row_markup = r#"
        <div id="grid">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
            <div id="e"></div>
            <div id="f"></div>
            <div id="extra"></div>
        </div>
    "#;
    let row_css = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 300px;
            grid-template-columns: 60px;
            grid-template-rows: 10px;
            grid-auto-columns: 30px 50px;
            grid-auto-rows: 20px 40px;
            grid-template-areas: "a b" "c d" "e f";
        }
        #a { grid-area: a; }
        #b { grid-area: b; }
        #c { grid-area: c; }
        #d { grid-area: d; }
        #e { grid-area: e; }
        #f { grid-area: f; }
    "#;
    let row = compile_html(row_markup, row_css);
    assert!(row.diagnostics.is_empty(), "{:?}", row.diagnostics.as_slice());
    assert_position(&row, "a", 0.0, 0.0);
    assert_size(&row, "a", 60.0, 10.0);
    assert_position(&row, "b", 60.0, 0.0);
    assert_size(&row, "b", 30.0, 10.0);
    assert_position(&row, "c", 0.0, 10.0);
    assert_size(&row, "c", 60.0, 20.0);
    assert_position(&row, "d", 60.0, 10.0);
    assert_size(&row, "d", 30.0, 20.0);
    assert_position(&row, "e", 0.0, 30.0);
    assert_size(&row, "e", 60.0, 40.0);
    assert_position(&row, "f", 60.0, 30.0);
    assert_size(&row, "f", 30.0, 40.0);
    assert_position(&row, "extra", 0.0, 70.0);
    assert_size(&row, "extra", 60.0, 20.0);
    assert_near(
        layout_box(&row, "grid").content.height,
        90.0,
        "row grid height",
    );

    let column_markup = r#"
        <div id="grid">
            <div id="c"></div>
            <div id="d"></div>
            <div id="f"></div>
            <div id="extra"></div>
        </div>
    "#;
    let column_css = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            grid-auto-flow: column;
            width: 300px;
            grid-template-rows: 40px 30px;
            grid-auto-columns: 35px 45px 55px;
            grid-template-areas: "a . c" "d . f";
        }
        #c { grid-area: c; }
        #d { grid-area: d; }
        #f { grid-area: f; }
    "#;
    let column = compile_html(column_markup, column_css);
    assert!(
        column.diagnostics.is_empty(),
        "{:?}",
        column.diagnostics.as_slice()
    );
    assert_position(&column, "c", 80.0, 0.0);
    assert_size(&column, "c", 55.0, 40.0);
    assert_position(&column, "d", 0.0, 40.0);
    assert_size(&column, "d", 35.0, 30.0);
    assert_position(&column, "f", 80.0, 40.0);
    assert_size(&column, "f", 55.0, 30.0);
    assert_position(&column, "extra", 0.0, 0.0);
    assert_size(&column, "extra", 35.0, 40.0);
}

#[test]
fn named_placement_resolution_semantics() {
    let base = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 160px;
            grid-template-columns: 80px 80px;
            grid-template-rows: 20px 30px 40px;
            grid-template-areas: "r1 x" "r2 x" "r3 y";
        }
    "#;
    let markup = r#"<div id="grid"><div id="item"></div></div>"#;
    let cases: Vec<(&str, &str, f32, f32, f32, f32)> = vec![
        (
            "named-start-auto-end",
            "#item { grid-row-start: x; grid-column-start: 2; grid-column-end: 3; }",
            80.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "named-start-span-one",
            "#item { grid-row-start: x; grid-row-end: span 1; grid-column-start: 2; grid-column-end: 3; }",
            80.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "named-start-span-three",
            "#item { grid-row-start: r1; grid-row-end: span 3; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            90.0,
        ),
        (
            "named-start-same-end",
            "#item { grid-row-start: x; grid-row-end: x; grid-column-start: 2; grid-column-end: 3; }",
            80.0,
            0.0,
            80.0,
            50.0,
        ),
        (
            "named-start-different-end",
            "#item { grid-row-start: r1; grid-row-end: r3; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            90.0,
        ),
        (
            "named-start-numeric-end",
            "#item { grid-row-start: r1; grid-row-end: 3; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            50.0,
        ),
        (
            "numeric-start-named-end",
            "#item { grid-row-start: 2; grid-row-end: r3; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            20.0,
            80.0,
            70.0,
        ),
        (
            "named-start-unknown-end",
            "#item { grid-row-start: r1; grid-row-end: missing; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "span-start-named-end",
            "#item { grid-row-start: span 2; grid-row-end: r3; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            50.0,
        ),
        (
            "auto-start-named-end",
            "#item { grid-row-start: auto; grid-row-end: y; grid-column-start: 1; grid-column-end: 2; }",
            0.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "unknown-area-auto",
            "#item { grid-area: missing; }",
            0.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "area-case-sensitive",
            "#item { grid-area: X; }",
            0.0,
            0.0,
            80.0,
            20.0,
        ),
        (
            "grid-row-shorthand-clones-name",
            "#item { grid-row: x; grid-column: 2; }",
            80.0,
            0.0,
            80.0,
            50.0,
        ),
        (
            "grid-area-named-lines",
            "#item { grid-area: x / 2 / 3 / 3; }",
            80.0,
            0.0,
            80.0,
            50.0,
        ),
        (
            "grid-area-named-rectangle",
            "#item { grid-area: r1 / 1 / r3 / 2; }",
            0.0,
            0.0,
            80.0,
            90.0,
        ),
    ];
    for (label, item_css, x, y, width, height) in cases {
        let css = format!("{base}\n{item_css}\n");
        let compilation = compile_html(markup, &css);
        assert!(
            compilation.diagnostics.is_empty(),
            "{label}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_position(&compilation, "item", x, y);
        assert_size(&compilation, "item", width, height);
    }
}

#[test]
fn named_areas_compose_with_dense_sparse_and_order() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="wide" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 200px;
            grid-template-columns: 100px 100px;
            grid-template-areas: "x ." ". y";
        }
        .item { width: 100px; height: 50px; }
        #wide { grid-column: span 2; width: 200px; }
    "#;
    let sparse = compile_html(markup, &format!("{base}\n#grid {{ grid-auto-flow: row; }}"));
    let dense = compile_html(markup, &format!("{base}\n#grid {{ grid-auto-flow: row dense; }}"));
    for compilation in [&sparse, &dense] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
    }
    assert_position(&sparse, "a", 0.0, 0.0);
    assert_position(&sparse, "wide", 0.0, 50.0);
    assert_position(&sparse, "c", 0.0, 100.0);
    assert_near(
        layout_box(&sparse, "grid").content.height,
        150.0,
        "sparse grid height",
    );
    assert_position(&dense, "a", 0.0, 0.0);
    assert_position(&dense, "wide", 0.0, 50.0);
    assert_position(&dense, "c", 100.0, 0.0);
    assert_near(
        layout_box(&dense, "grid").content.height,
        100.0,
        "dense grid height",
    );

    let ordered_css = format!(
        "{base}\n#grid {{ grid-auto-flow: row dense; }}\n#a {{ order: 2; }}\n#wide {{ order: 0; }}\n#c {{ order: -1; }}\n"
    );
    let ordered = compile_html(markup, &ordered_css);
    assert!(
        ordered.diagnostics.is_empty(),
        "{:?}",
        ordered.diagnostics.as_slice()
    );
    assert_position(&ordered, "c", 0.0, 0.0);
    assert_position(&ordered, "wide", 0.0, 50.0);
    assert_position(&ordered, "a", 100.0, 0.0);
}

#[test]
fn named_areas_compose_with_intrinsic_sizing_and_alignment() {
    let intrinsic_markup = r#"
        <div id="grid">
            <div id="a"></div>
            <div id="b"></div>
            <div id="c"></div>
            <div id="d"></div>
        </div>
    "#;
    let intrinsic_css = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            grid-template-columns: auto auto;
            grid-template-rows: auto auto;
            grid-template-areas: "a b" "c d";
        }
        #a { grid-area: a; width: 40px; height: 20px; }
        #b { grid-area: b; width: 60px; height: 30px; }
        #c { grid-area: c; width: 50px; height: 15px; }
        #d { grid-area: d; width: 25px; height: 35px; }
    "#;
    let intrinsic = compile_html(intrinsic_markup, intrinsic_css);
    assert!(
        intrinsic.diagnostics.is_empty(),
        "{:?}",
        intrinsic.diagnostics.as_slice()
    );
    assert_position(&intrinsic, "a", 0.0, 0.0);
    assert_position(&intrinsic, "b", 50.0, 0.0);
    assert_position(&intrinsic, "c", 0.0, 30.0);
    assert_position(&intrinsic, "d", 50.0, 30.0);

    let align_markup = r#"<div id="align"><div id="cell"></div></div>"#;
    let align_css = r#"
        html, body { margin: 0; }
        #align {
            display: grid;
            width: 300px;
            height: 200px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px 50px;
            grid-template-areas: "a b" "c d";
            justify-content: center;
            align-content: center;
            justify-items: center;
            align-items: center;
        }
        #cell { grid-area: d; width: 20px; height: 10px; }
    "#;
    let aligned = compile_html(align_markup, align_css);
    assert!(
        aligned.diagnostics.is_empty(),
        "{:?}",
        aligned.diagnostics.as_slice()
    );
    assert_position(&aligned, "cell", 190.0, 120.0);
    assert_size(&aligned, "cell", 20.0, 10.0);
}

#[test]
fn named_areas_support_nested_grids_flex_and_non_grid_noop() {
    let markup = r#"
        <div id="outer">
            <div id="inner">
                <div id="ia"></div>
                <div id="ic"></div>
            </div>
            <div id="side">
                <div id="f1"></div>
                <div id="f2"></div>
            </div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #outer {
            display: grid;
            width: 220px;
            grid-template-columns: 120px 100px;
            grid-template-rows: 80px;
            grid-template-areas: "main side";
        }
        #inner {
            grid-area: main;
            display: grid;
            width: 120px;
            height: 80px;
            grid-template-columns: 50px 70px;
            grid-template-rows: 40px 40px;
            grid-template-areas: "ia ib" "ic id";
        }
        #ia { grid-area: ib; width: 70px; height: 40px; }
        #ic { grid-area: ic; width: 50px; height: 40px; }
        #side {
            grid-area: side;
            display: flex;
            width: 100px;
            height: 80px;
        }
        #f1, #f2 { width: 30px; height: 20px; }
    "#;
    let nested = compile_html(markup, css);
    assert!(
        nested.diagnostics.is_empty(),
        "{:?}",
        nested.diagnostics.as_slice()
    );
    assert_position(&nested, "inner", 0.0, 0.0);
    assert_size(&nested, "inner", 120.0, 80.0);
    assert_position(&nested, "ia", 50.0, 0.0);
    assert_size(&nested, "ia", 70.0, 40.0);
    assert_position(&nested, "ic", 0.0, 40.0);
    assert_size(&nested, "ic", 50.0, 40.0);
    assert_position(&nested, "side", 120.0, 0.0);
    assert_size(&nested, "side", 100.0, 80.0);
    assert_position(&nested, "f1", 120.0, 0.0);
    assert_position(&nested, "f2", 150.0, 0.0);

    let block_markup = r#"
        <div id="plain">
            <div id="x"></div>
            <div id="y"></div>
        </div>
    "#;
    let baseline_block = compile_html(block_markup, "html, body { margin: 0; }");
    let with_grid_props = compile_html(
        block_markup,
        r#"
            html, body { margin: 0; }
            #plain { grid-template-areas: "a b" "c d"; }
            #x { grid-area: b; }
            #y { grid-area: d; }
        "#,
    );
    assert!(
        with_grid_props.diagnostics.is_empty(),
        "{:?}",
        with_grid_props.diagnostics.as_slice()
    );
    assert_eq!(
        layout_signature(&baseline_block),
        layout_signature(&with_grid_props)
    );
    assert_eq!(
        style(&with_grid_props, "plain")
            .grid_template_areas
            .row_count(),
        2
    );
    assert_eq!(
        style(&with_grid_props, "x").grid_row.start,
        GridPlacement::NamedArea("b".into())
    );

    let flex_markup = r#"
        <div id="flex">
            <div id="f1"></div>
            <div id="f2"></div>
        </div>
    "#;
    let flex_base = r#"
        html, body { margin: 0; }
        #flex { display: flex; width: 200px; height: 50px; }
        #f1, #f2 { width: 50px; height: 50px; }
    "#;
    let baseline_flex = compile_html(flex_markup, flex_base);
    let styled_flex = compile_html(
        flex_markup,
        &format!(
            "{flex_base}\n#flex {{ grid-template-areas: \"a b\"; }}\n#f1 {{ grid-area: b; }}\n"
        ),
    );
    assert!(
        styled_flex.diagnostics.is_empty(),
        "{:?}",
        styled_flex.diagnostics.as_slice()
    );
    assert_eq!(
        layout_signature(&baseline_flex),
        layout_signature(&styled_flex)
    );
    assert_position(&styled_flex, "f1", 0.0, 0.0);
    assert_position(&styled_flex, "f2", 50.0, 0.0);
}

#[test]
fn named_area_overlap_warns_and_auto_places_second_item() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #grid {
            display: grid;
            width: 200px;
            grid-template-columns: 100px 100px;
            grid-template-rows: 50px;
            grid-template-areas: "one two";
        }
        .item { width: 100px; height: 50px; }
        #a, #b { grid-area: one; }
    "#;
    let compilation = compile_html(markup, css);
    let warnings: Vec<&Diagnostic> = compilation
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            diagnostic.message == "explicit grid placement overlaps; the item is auto-placed"
        })
        .collect();
    assert_eq!(warnings.len(), 1, "{:?}", compilation.diagnostics.as_slice());
    assert_eq!(warnings[0].code, DiagnosticCode::LayoutFallback);
    assert!(warnings[0].element.is_some());
    assert_eq!(style(&compilation, "b").grid_row.start, GridPlacement::NamedArea("one".into()));
    assert_position(&compilation, "a", 0.0, 0.0);
    assert_position(&compilation, "b", 100.0, 0.0);
}

#[test]
fn grid_template_areas_none_and_unknown_names_match_default_layout() {
    let markup = r#"
        <div id="grid">
            <div id="a" class="item"></div>
            <div id="b" class="item"></div>
            <div id="c" class="item"></div>
        </div>
    "#;
    let base = r#"
        html, body { margin: 0; }
        #grid { display: grid; width: 200px; grid-template-columns: 100px 100px; }
        .item { width: 100px; height: 50px; }
    "#;
    let baseline = compile_html(markup, base);
    let explicit_none = compile_html(
        markup,
        &format!(
            "{base}\n#grid {{ grid-template-areas: none; }}\n.item {{ grid-area: auto; }}\n"
        ),
    );
    let unknown = compile_html(
        markup,
        &format!("{base}\n.item {{ grid-area: ghost; }}\n"),
    );
    for compilation in [&explicit_none, &unknown] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
        assert_eq!(layout_signature(&baseline), layout_signature(compilation));
    }
    assert!(style(&explicit_none, "grid")
        .grid_template_areas
        .is_none());
    assert_eq!(
        style(&unknown, "a").grid_row.start,
        GridPlacement::NamedArea("ghost".into())
    );
}
