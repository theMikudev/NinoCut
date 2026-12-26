//! CSS `min()`, `max()`, and `clamp()` math functions v1 parsing, cascade,
//! layout, intrinsics, forced states, serde, and diagnostics.

use ninocut_html::{
    compile, compile_with_states, parse_declared_value, BackgroundPositionComponent,
    BackgroundSize, Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode,
    Dimension, ForcedStates, InteractionState, LayoutBox, LineHeight, NodeId, PropertyId,
    PropertyValue, Severity, Size, StateSet, TransformOp, ValueContext,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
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

fn layout_box<'a>(compilation: &'a Compilation, id: &str) -> &'a LayoutBox {
    compilation
        .layout_box(element(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box html:{id}"))
}

fn forced(entries: &[(&str, &[InteractionState])]) -> ForcedStates {
    let mut states = ForcedStates::new();
    for (element, set) in entries {
        states.insert(*element, set.iter().copied().collect::<StateSet>());
    }
    states
}

fn calc_diagnostic(
    compilation: &Compilation,
    code: DiagnosticCode,
    property: &str,
    selector: &str,
) -> Diagnostic {
    compilation
        .diagnostics
        .with_code(code)
        .find(|diagnostic| {
            diagnostic.selector.as_deref() == Some(selector)
                && diagnostic.message.contains(property)
                && diagnostic.message.contains("calc()")
        })
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "missing {code:?} math diagnostic for {property} in {selector}: {:?}",
                compilation.diagnostics
            )
        })
}

#[test]
fn public_value_parser_supports_min_max_clamp_and_collapses_linear_results() {
    let context = ValueContext {
        font_size: 20.0,
        parent_font_size: 16.0,
        root_font_size: 16.0,
        viewport_width: 400.0,
        viewport_height: 300.0,
        ..ValueContext::default()
    };

    match parse_declared_value(PropertyId::Width, "MIN(50%, 200px)", context).expect("min width")
    {
        PropertyValue::Dimension(Dimension::Math(function)) => {
            assert!(function.has_percentage());
            assert_eq!(function.resolve(100.0), Some(50.0));
            assert_eq!(function.resolve(500.0), Some(200.0));
            assert_eq!(function.to_css(), "min(50%, 200px)");
        }
        other => panic!("expected deferred min width, got {other:?}"),
    }
    assert_eq!(
        parse_declared_value(PropertyId::Width, "MAX(10px, 2em)", context).expect("max px"),
        PropertyValue::Dimension(Dimension::Px(40.0))
    );
    assert_eq!(
        parse_declared_value(PropertyId::Width, "clamp(10px, 1em, 30px)", context)
            .expect("clamp px"),
        PropertyValue::Dimension(Dimension::Px(20.0))
    );
    assert_eq!(
        parse_declared_value(PropertyId::Width, "min(10%, 25%)", context).expect("min percent"),
        PropertyValue::Dimension(Dimension::Percent(0.25))
    );
    match parse_declared_value(
        PropertyId::Width,
        "min(10px + 5%, 20px + 5%)",
        context,
    )
    .expect("equal-slope min")
    {
        PropertyValue::Dimension(Dimension::Calc { px, percent }) => {
            approx(px, 10.0);
            approx(percent, 0.05);
        }
        other => panic!("expected equal-slope min to collapse to calc, got {other:?}"),
    }
    match parse_declared_value(PropertyId::Width, "clamp(10px, 50%, 100px)", context)
        .expect("clamp deferred")
    {
        PropertyValue::Dimension(dimension) => {
            assert!(matches!(&dimension, Dimension::Math(_)));
            assert_eq!(dimension.resolve(0.0), Some(10.0));
            assert_eq!(dimension.resolve(100.0), Some(50.0));
            assert_eq!(dimension.resolve(500.0), Some(100.0));
            assert_eq!(
                dimension.math_css().as_deref(),
                Some("clamp(10px, 50%, 100px)")
            );
        }
        other => panic!("expected deferred clamp width, got {other:?}"),
    }
    match parse_declared_value(
        PropertyId::Width,
        "calc(min(50%, 200px) + 10px)",
        context,
    )
    .expect("nested calc min")
    {
        PropertyValue::Dimension(dimension) => {
            assert_eq!(dimension.resolve(100.0), Some(60.0));
            assert_eq!(dimension.resolve(500.0), Some(210.0));
            assert_eq!(
                dimension.math_css().as_deref(),
                Some("calc(min(50%, 200px) + 10px)")
            );
        }
        other => panic!("expected nested calc min width, got {other:?}"),
    }
    match parse_declared_value(
        PropertyId::Width,
        "calc(2 * max(50%, 200px))",
        context,
    )
    .expect("scaled max")
    {
        PropertyValue::Dimension(dimension) => {
            assert_eq!(dimension.resolve(100.0), Some(400.0));
            assert_eq!(dimension.resolve(500.0), Some(500.0));
            assert_eq!(
                dimension.math_css().as_deref(),
                Some("calc(2 * max(50%, 200px))")
            );
        }
        other => panic!("expected scaled max width, got {other:?}"),
    }
    assert_eq!(
        parse_declared_value(PropertyId::LineHeight, "clamp(1, 3, 2)", context)
            .expect("number clamp"),
        PropertyValue::LineHeight(LineHeight::Number(2.0))
    );

    // Existing non-math parsing stays on the original Px/Percent paths.
    assert_eq!(
        parse_declared_value(PropertyId::Width, "12.5px", ValueContext::default())
            .expect("plain px"),
        PropertyValue::Dimension(Dimension::Px(12.5))
    );
    assert_eq!(
        parse_declared_value(PropertyId::Width, "25%", ValueContext::default())
            .expect("plain percent"),
        PropertyValue::Dimension(Dimension::Percent(0.25))
    );
}

#[test]
fn deferred_math_functions_resolve_through_layout_intrinsics_and_paint_properties() {
    let html = r#"
        <div id="p1">
            <div id="a"></div>
            <div id="minw"></div>
            <div id="maxw"></div>
            <div id="flex"><div id="f1"></div><div id="f2"></div></div>
            <div id="grid"><div id="g1"></div><div id="g2"></div></div>
            <div id="ib"></div>
        </div>
        <div id="p2"><div id="b"></div></div>
        <div id="radius"></div>
        <div id="bg"></div>
        <div id="tr"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #p1 { width: 300px; height: 200px; }
        #a {
            width: min(50%, 100px);
            height: clamp(15px, 10%, 30px);
            padding: max(4px, 2%);
            margin-left: min(10%, 20px);
        }
        #minw { width: 100px; min-width: min(50%, 140px); height: 10px; }
        #maxw { width: 250px; max-width: max(20%, 100px); height: 10px; }
        #flex { display: flex; width: 300px; }
        #f1 { flex: 0 0 min(50%, 100px); height: 20px; }
        #f2 { flex: 1 1 0; height: 20px; }
        #grid {
            display: grid;
            width: 400px;
            grid-template-columns: min(50%, 150px) max(25%, 50px);
            column-gap: min(10px, 2%);
        }
        #g1, #g2 { height: 20px; }
        #ib {
            display: inline-block;
            width: clamp(20px, 10%, 50px);
            height: max(10px, 5vh);
        }
        #p2 { width: 100px; height: 100px; }
        #b { width: min(50%, 100px); height: max(20px, 50%); }
        #radius {
            width: 200px;
            height: 100px;
            border-radius: min(50%, 20px);
        }
        #bg {
            width: 200px;
            height: 100px;
            background-image: linear-gradient(90deg, #ff0000, #0000ff);
            background-position: min(50%, 120px) max(25%, 40px);
            background-size: min(50%, 80px) max(20%, 30px);
        }
        #tr {
            width: 200px;
            height: 100px;
            transform: translate(min(10px, 2%), max(5px, 20%));
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    assert_eq!(
        style(&compilation, "a").width.math_css().as_deref(),
        Some("min(50%, 100px)")
    );
    assert_eq!(
        style(&compilation, "a").height.math_css().as_deref(),
        Some("clamp(15px, 10%, 30px)")
    );
    let a = layout_box(&compilation, "a");
    approx(a.content.width, 100.0);
    approx(a.content.height, 20.0);
    approx(a.padding.top, 6.0);
    approx(a.padding.left, 6.0);
    approx(a.margin.left, 20.0);
    approx(a.content.x, 26.0);
    approx(a.content.y, 6.0);

    approx(layout_box(&compilation, "minw").content.width, 140.0);
    approx(layout_box(&compilation, "maxw").content.width, 100.0);

    let f1 = layout_box(&compilation, "f1");
    let f2 = layout_box(&compilation, "f2");
    approx(f1.content.width, 100.0);
    approx(f2.content.width, 200.0);
    approx(f2.content.x - f1.content.x, 100.0);

    let g1 = layout_box(&compilation, "g1");
    let g2 = layout_box(&compilation, "g2");
    approx(g1.content.width, 150.0);
    approx(g2.content.width, 100.0);
    approx(g2.content.x - g1.content.x, 158.0);

    approx(layout_box(&compilation, "ib").content.width, 30.0);
    approx(layout_box(&compilation, "ib").content.height, 15.0);
    approx(layout_box(&compilation, "b").content.width, 50.0);
    approx(layout_box(&compilation, "b").content.height, 50.0);

    let radius = style(&compilation, "radius");
    approx(
        radius
            .border_radius
            .top_left
            .x
            .resolve(200.0)
            .expect("radius x"),
        20.0,
    );
    approx(
        radius
            .border_radius
            .top_left
            .y
            .resolve(100.0)
            .expect("radius y"),
        20.0,
    );

    let bg = style(&compilation, "bg");
    match &bg.background_position.x {
        BackgroundPositionComponent::Relative(dimension) => {
            assert_eq!(
                dimension.math_css().as_deref(),
                Some("min(50%, 120px)")
            );
            approx(dimension.resolve(200.0).expect("position x"), 100.0);
        }
        other => panic!("expected relative math background x, got {other:?}"),
    }
    match &bg.background_position.y {
        BackgroundPositionComponent::Relative(dimension) => {
            assert_eq!(
                dimension.math_css().as_deref(),
                Some("max(25%, 40px)")
            );
            approx(dimension.resolve(100.0).expect("position y"), 40.0);
        }
        other => panic!("expected relative math background y, got {other:?}"),
    }
    match &bg.background_size {
        BackgroundSize::Explicit { width, height } => {
            let width = width.as_ref().expect("background width");
            let height = height.as_ref().expect("background height");
            approx(width.resolve(200.0).expect("background width"), 80.0);
            approx(height.resolve(100.0).expect("background height"), 30.0);
        }
        other => panic!("expected explicit math background size, got {other:?}"),
    }

    match &style(&compilation, "tr").transform[0] {
        TransformOp::Translate { x, y } => {
            approx(x.resolve(200.0).expect("translate x"), 4.0);
            approx(y.resolve(100.0).expect("translate y"), 20.0);
        }
        other => panic!("expected math translate, got {other:?}"),
    }
}

#[test]
fn math_inset_functions_resolve_relative_and_absolute_positioning() {
    let html = r#"
        <div id="parent"><div id="rel"></div></div>
        <div id="parent2"><div id="rel2"></div></div>
        <div id="abs-parent"><div id="abs"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { width: 200px; height: 100px; }
        #rel {
            position: relative;
            left: clamp(10px, 50%, 80px);
            top: min(10%, 20px);
            width: 20px;
            height: 20px;
        }
        #parent2 { width: 200px; height: 100px; }
        #rel2 {
            position: relative;
            right: max(10%, 15px);
            bottom: clamp(5px, 10%, 8px);
            width: 20px;
            height: 20px;
        }
        #abs-parent { position: relative; width: 200px; height: 100px; }
        #abs {
            position: absolute;
            left: min(10% + 5px, 40px);
            right: max(20% - 10px, 10px);
            top: clamp(5px, 10%, 15px);
            bottom: min(20%, 25px);
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    let parent = layout_box(&compilation, "parent");
    let rel = layout_box(&compilation, "rel");
    approx(rel.content.x - parent.content.x, 80.0);
    approx(rel.content.y - parent.content.y, 10.0);

    let parent2 = layout_box(&compilation, "parent2");
    let rel2 = layout_box(&compilation, "rel2");
    approx(rel2.content.x - parent2.content.x, -20.0);
    approx(rel2.content.y - parent2.content.y, -8.0);

    let abs_parent = layout_box(&compilation, "abs-parent");
    let abs = layout_box(&compilation, "abs");
    approx(abs.content.x - abs_parent.content.x, 25.0);
    approx(abs.content.y - abs_parent.content.y, 10.0);
    approx(abs.content.width, 145.0);
    approx(abs.content.height, 70.0);
}

#[test]
fn font_size_line_height_and_font_shorthand_resolve_deferred_math() {
    let html = r#"<div id="fs"></div><div id="lh">text</div><div id="font"></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #fs { font-size: clamp(10px, 150%, 20px); }
        #lh { font-size: 10px; line-height: min(150%, 30px); }
        #font { font: min(150%, 30px)/1.5 'Noto Sans'; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );
    approx(style(&compilation, "fs").font_size, 20.0);
    assert_eq!(style(&compilation, "lh").line_height, LineHeight::Px(15.0));
    approx(style(&compilation, "font").font_size, 24.0);
    assert_eq!(style(&compilation, "font").line_height, LineHeight::Number(1.5));
}

#[test]
fn cascade_variables_forced_states_and_important_support_math_functions() {
    let html = r#"
        <div id="parent">
            <div id="child"></div>
            <div id="var2"></div>
            <div id="div"></div>
            <div id="imp"></div>
        </div>
        <div id="btn"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent {
            --limit: min(50%, 120px);
            --pad: clamp(4px, 2%, 10px);
            width: 400px;
            font-size: 20px;
        }
        #child { width: var(--limit); padding-left: var(--pad); }
        #var2 { width: max(var(--missing, 25% + 10px), 100px); }
        #div { width: calc(min(40%, 300px) / 2); }
        #imp { width: 50px; width: min(50%, 100px) !important; }
        #btn { width: 100px; height: 20px; }
        #btn:hover { width: min(50%, 150px); padding-left: max(10px, 5%); }
    "#;
    let plain = compile(html, &[css], &options()).expect("compile");
    assert!(
        plain.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        plain.diagnostics
    );
    approx(
        style(&plain, "child").width.resolve(400.0).expect("child width"),
        120.0,
    );
    approx(
        style(&plain, "child")
            .padding
            .left
            .resolve(400.0)
            .expect("child padding"),
        8.0,
    );
    approx(layout_box(&plain, "child").content.width, 120.0);
    approx(layout_box(&plain, "child").padding.left, 8.0);
    approx(
        style(&plain, "var2").width.resolve(400.0).expect("var fallback"),
        110.0,
    );
    approx(
        style(&plain, "div").width.resolve(400.0).expect("divided min"),
        80.0,
    );
    approx(
        style(&plain, "imp").width.resolve(400.0).expect("important width"),
        100.0,
    );
    approx(style(&plain, "btn").width.resolve(400.0).expect("plain btn"), 100.0);
    approx(layout_box(&plain, "btn").content.width, 100.0);

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("btn", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    assert_eq!(
        style(&hovered, "btn").width.math_css().as_deref(),
        Some("min(50%, 150px)")
    );
    assert_eq!(
        style(&hovered, "btn")
            .padding
            .left
            .math_css()
            .as_deref(),
        Some("max(10px, 5%)")
    );
    approx(
        style(&hovered, "btn")
            .width
            .resolve(400.0)
            .expect("hover width"),
        150.0,
    );
    approx(
        layout_box(&hovered, "btn").padding.left,
        20.0,
    );
    approx(layout_box(&hovered, "btn").content.width, 150.0);
}

#[test]
fn invalid_math_functions_emit_contextual_diagnostics_and_fallback() {
    let html = r#"
        <div id="bad" class="bad"></div>
        <div id="fallback" class="fallback"></div>
        <div id="abs" class="abs"></div>
        <div id="inline" style="width: max(1px, 2)"></div>
    "#;
    let css = r#"
.bad {
    width: min();
    height: max(1px, 2);
    padding: clamp(1px, 2px);
    margin: min(1px, 2px, );
    gap: min(1px, calc(10ch));
    top: calc(min(10px, 20px) / 0);
    right: min(1px, calc(sin(1px)));
    font-size: clamp(1px, 2px, 3px, 4px);
    border-radius: max(-10px, -5%);
    line-height: min(-1, 2);
}
.fallback {
    width: 120px;
    width: min(10px, 2);
    padding: 10px;
    padding: clamp(1px, 2px);
}
.abs {
    letter-spacing: min(1px, 2%);
    word-spacing: max(1px, 2%);
    text-indent: clamp(1px, 2%, 3px);
    border-top-width: min(1px, 2%);
}
"#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let bad_path = compilation
        .dom
        .path(element(&compilation, "bad"))
        .expect("bad path")
        .as_str()
        .to_owned();
    let inline_path = compilation
        .dom
        .path(element(&compilation, "inline"))
        .expect("inline path")
        .as_str()
        .to_owned();

    let width = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "width", ".bad");
    assert_eq!(width.severity, Severity::Warning);
    assert_eq!(width.stylesheet, Some(0));
    assert!(width.location.is_some());
    assert_eq!(width.element.as_deref(), Some(bad_path.as_str()));
    assert!(
        width.message.contains("requires at least one argument"),
        "{}",
        width.message
    );

    let height = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "height", ".bad");
    assert!(
        height.message.contains("cannot mix numbers and lengths"),
        "{}",
        height.message
    );
    let padding = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "padding", ".bad");
    assert!(
        padding.message.contains("exactly 3 arguments"),
        "{}",
        padding.message
    );
    let margin = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "margin", ".bad");
    assert!(
        margin.message.contains("empty argument"),
        "{}",
        margin.message
    );
    let gap = calc_diagnostic(&compilation, DiagnosticCode::UnsupportedValue, "gap", ".bad");
    assert!(gap.message.contains("unit"), "{}", gap.message);
    assert!(gap.message.contains("ch"), "{}", gap.message);
    let top = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "top", ".bad");
    assert!(
        top.message.contains("division by zero"),
        "{}",
        top.message
    );
    let right = calc_diagnostic(&compilation, DiagnosticCode::UnsupportedValue, "right", ".bad");
    assert!(right.message.contains("sin"), "{}", right.message);
    let font_size = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "font-size",
        ".bad",
    );
    assert!(
        font_size.message.contains("exactly 3 arguments"),
        "{}",
        font_size.message
    );
    let radius = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "border-radius",
        ".bad",
    );
    assert!(radius.message.contains("negative"), "{}", radius.message);
    let line_height = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "line-height",
        ".bad",
    );
    assert!(
        line_height.message.contains("line height must not be negative"),
        "{}",
        line_height.message
    );

    let fallback_width = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "width",
        ".fallback",
    );
    assert!(
        fallback_width
            .message
            .contains("cannot mix numbers and lengths"),
        "{}",
        fallback_width.message
    );
    calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "padding",
        ".fallback",
    );
    assert_eq!(style(&compilation, "fallback").width, Dimension::Px(120.0));
    approx(layout_box(&compilation, "fallback").content.width, 120.0);
    let fallback_padding = &style(&compilation, "fallback").padding;
    for side in [
        &fallback_padding.top,
        &fallback_padding.right,
        &fallback_padding.bottom,
        &fallback_padding.left,
    ] {
        assert_eq!(*side, Dimension::Px(10.0));
    }

    for property in [
        "letter-spacing",
        "word-spacing",
        "text-indent",
        "border-top-width",
    ] {
        let diagnostic =
            calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, property, ".abs");
        assert!(
            diagnostic.message.contains("percentage"),
            "{property}: {}",
            diagnostic.message
        );
    }

    let inline = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "width",
        "inline style",
    );
    assert_eq!(inline.element.as_deref(), Some(inline_path.as_str()));
    assert!(inline.location.is_some());
    assert!(
        inline.message.contains("cannot mix numbers and lengths"),
        "{}",
        inline.message
    );

    let bad_style = style(&compilation, "bad");
    assert_eq!(bad_style.width, Dimension::Auto);
    assert_eq!(bad_style.line_height, LineHeight::Normal);
    assert!(layout_box(&compilation, "bad").content.width.is_finite());
}

#[test]
fn deeply_nested_math_functions_report_nesting_diagnostic_and_fallback() {
    let mut value = String::from("1px");
    for _ in 0..66 {
        value = format!("min(1px, {value})");
    }
    let css = format!(
        "html, body {{ margin: 0; }} #deep {{ width: 120px; width: {value}; }}"
    );
    let compilation = compile("<div id=\"deep\"></div>", &[css.as_str()], &options())
        .expect("compile deeply nested math");
    let diagnostic = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "width",
        "#deep",
    );
    assert!(
        diagnostic.message.contains("nesting exceeds"),
        "{}",
        diagnostic.message
    );
    assert_eq!(style(&compilation, "deep").width, Dimension::Px(120.0));
}

#[test]
fn negative_math_sign_classification_follows_property_constraints() {
    let html = r#"
        <div id="ok"></div>
        <div id="bad"></div>
        <div id="mixed"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #ok { width: 10px; margin-left: min(-10%, -5px); }
        #bad { width: max(-10px, -5%); }
        #mixed { width: max(-10px, 5%); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let ok = style(&compilation, "ok");
    match &ok.margin.left {
        Dimension::Math(function) => {
            assert_eq!(function.resolve(400.0), Some(-40.0));
        }
        other => panic!("expected negative math margin to remain valid, got {other:?}"),
    }
    approx(layout_box(&compilation, "ok").margin.left, -40.0);

    let bad = calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "width", "#bad");
    assert!(bad.message.contains("negative"), "{}", bad.message);
    assert_eq!(style(&compilation, "bad").width, Dimension::Auto);

    let mixed = style(&compilation, "mixed");
    assert_eq!(
        mixed.width.math_css().as_deref(),
        Some("max(-10px, 5%)")
    );
    approx(mixed.width.resolve(400.0).expect("mixed width"), 20.0);
    approx(layout_box(&compilation, "mixed").content.width, 20.0);
}

#[test]
fn math_dimension_serde_roundtrips_and_keeps_existing_shapes() {
    let context = ValueContext {
        font_size: 20.0,
        parent_font_size: 16.0,
        root_font_size: 16.0,
        viewport_width: 400.0,
        viewport_height: 300.0,
        ..ValueContext::default()
    };
    let dimension =
        match parse_declared_value(PropertyId::Width, "min(50%, 200px)", context).expect("width")
        {
            PropertyValue::Dimension(dimension) => dimension,
            other => panic!("expected dimension value, got {other:?}"),
        };
    let json = serde_json::to_string(&dimension).expect("serialize math dimension");
    assert_eq!(
        json,
        r#"{"kind":"math","expr":{"kind":"min","args":[{"kind":"linear","px":0.0,"percent":0.5},{"kind":"linear","px":200.0,"percent":0.0}]}}"#
    );
    let roundtrip: Dimension = serde_json::from_str(&json).expect("deserialize math dimension");
    assert_eq!(roundtrip, dimension);
    assert_eq!(roundtrip.resolve(500.0), Some(200.0));
    assert_eq!(
        roundtrip.math_css().as_deref(),
        Some("min(50%, 200px)")
    );

    assert_eq!(
        serde_json::to_string(&Dimension::Auto).expect("auto json"),
        r#"{"kind":"auto"}"#
    );
    assert_eq!(
        serde_json::to_string(&Dimension::None).expect("none json"),
        r#"{"kind":"none"}"#
    );
    assert_eq!(
        serde_json::to_string(&Dimension::Px(12.5)).expect("px json"),
        r#"{"kind":"px","value":12.5}"#
    );
    assert_eq!(
        serde_json::to_string(&Dimension::Percent(0.5)).expect("percent json"),
        r#"{"kind":"percent","fraction":0.5}"#
    );
    assert_eq!(
        serde_json::to_string(&Dimension::Calc {
            px: -20.0,
            percent: 0.5,
        })
        .expect("calc json"),
        r#"{"kind":"calc","px":-20.0,"percent":0.5}"#
    );
    assert!(serde_json::from_str::<Dimension>(
        r#"{"kind":"math","expr":{"kind":"linear","px":1.0,"percent":0.0},"extra":1}"#
    )
    .is_err());
}
