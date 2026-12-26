//! CSS `calc()` v1 parsing, cascade, layout, forced states, and diagnostics.

use ninocut_html::{
    compile, compile_with_states, parse_declared_value, BoxKind, Compilation, CompileOptions,
    ComputedStyle, Diagnostic, DiagnosticCode, Dimension, ForcedStates, InteractionState,
    LayoutBox, LineHeight, NodeId, PropertyId, PropertyValue, Severity, Size, StateSet, TextRun,
    TransformOp, ValueContext,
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

fn text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a TextRun {
    let parent = layout_box(compilation, id);
    let child = *parent.children.first().expect("text child");
    let text_box = compilation.layout.get(child).expect("text box");
    assert_eq!(text_box.kind, BoxKind::Text);
    text_box.text.as_ref().expect("text run")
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
                "missing {code:?} calc diagnostic for {property} in {selector}: {:?}",
                compilation.diagnostics
            )
        })
}

#[test]
fn public_value_parser_supports_calc_with_viewport_and_keeps_non_calc_output() {
    let context = ValueContext {
        font_size: 20.0,
        parent_font_size: 16.0,
        root_font_size: 16.0,
        viewport_width: 400.0,
        viewport_height: 300.0,
        ..ValueContext::default()
    };
    match parse_declared_value(PropertyId::Width, "calc(50% - 10vw)", context).expect("width")
    {
        PropertyValue::Dimension(Dimension::Calc { px, percent }) => {
            approx(px, -40.0);
            approx(percent, 0.5);
        }
        other => panic!("expected calc width, got {other:?}"),
    }
    assert_eq!(
        parse_declared_value(PropertyId::LineHeight, "calc(1em + 4px)", context)
            .expect("line-height"),
        PropertyValue::LineHeight(LineHeight::Px(24.0))
    );

    // Existing non-calc parsing stays on the original Px/Percent paths.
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
fn box_dimensions_min_max_padding_and_margin_resolve_calc_through_layout() {
    let html = r#"
        <div id="box"></div>
        <div id="min"></div>
        <div id="max"></div>
        <div id="pad"></div>
        <div id="clamp"></div>
        <div id="height-parent"><div id="height"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #box { width: calc(50% - 20px); height: calc(1rem + 2vw + 2vh + 1em); font-size: 10px; }
        #min { width: 10px; min-width: calc(100px + 1em); }
        #max { width: calc(100% - 10px); max-width: calc(50% + 10px); }
        #pad {
            width: calc(100% - 20px);
            padding: calc(10px + 2%) calc(1em) calc(2rem - 10px) calc(5vw);
            margin: calc(4px + 1%);
            box-sizing: content-box;
        }
        #clamp { width: 200px; padding-left: calc(10% - 100px); }
        #height-parent { width: 200px; height: 200px; }
        #height { width: 20px; height: calc(50% + 10px); max-height: calc(30px + 2vh); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    let box_layout = layout_box(&compilation, "box");
    approx(box_layout.content.width, 180.0);
    approx(box_layout.content.height, 40.0);
    approx(style(&compilation, "box").font_size, 10.0);

    approx(layout_box(&compilation, "min").content.width, 116.0);
    approx(layout_box(&compilation, "max").content.width, 210.0);

    let pad = layout_box(&compilation, "pad");
    approx(pad.padding.top, 18.0);
    approx(pad.padding.right, 16.0);
    approx(pad.padding.bottom, 22.0);
    approx(pad.padding.left, 20.0);
    approx(pad.margin.top, 8.0);
    approx(pad.margin.left, 8.0);
    approx(pad.content.x, 28.0);
    approx(pad.content.y, 66.0);
    approx(pad.content.width, 380.0);

    let clamp_style = style(&compilation, "clamp");
    match &clamp_style.padding.left {
        Dimension::Calc { px, percent } => {
            approx(*px, -100.0);
            approx(*percent, 0.1);
        }
        other => panic!("expected mixed calc padding, got {other:?}"),
    }
    approx(layout_box(&compilation, "clamp").padding.left, 0.0);

    approx(layout_box(&compilation, "height").content.height, 36.0);
}

#[test]
fn font_size_and_line_height_calc_use_font_context_inheritance_and_line_boxes() {
    let html = r#"
        <div id="fs-root"><span id="fs-pct">x</span></div>
        <div id="fs-em-parent"><span id="fs-em">x</span></div>
        <div id="vwfont">x</div>
        <div id="vhfont">x</div>
        <div id="remfont">x</div>
        <div id="lh1">x</div>
        <div id="lh2">x</div>
        <div id="lh3">x</div>
        <div id="lhbox">hello</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #fs-root { font-size: calc(1rem + 2px); }
        #fs-pct { font-size: calc(120% - 2px); }
        #fs-em-parent { font-size: 20px; }
        #fs-em { font-size: calc(1em + 4px); }
        #vwfont { font-size: calc(1vw + 10px); }
        #vhfont { font-size: calc(1vh + 10px); }
        #remfont { font-size: calc(2rem); }
        #lh1 { font-size: 20px; line-height: calc(1em + 6px); }
        #lh2 { font-size: 16px; line-height: calc(150% - 4px); }
        #lh3 { line-height: calc(1.2 * 1.5); }
        #lhbox { width: 200px; font-size: 20px; line-height: calc(1em + 6px); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    approx(style(&compilation, "fs-root").font_size, 18.0);
    approx(style(&compilation, "fs-pct").font_size, 19.6);
    approx(style(&compilation, "fs-em").font_size, 24.0);
    approx(style(&compilation, "vwfont").font_size, 14.0);
    approx(style(&compilation, "vhfont").font_size, 13.0);
    approx(style(&compilation, "remfont").font_size, 32.0);

    assert_eq!(style(&compilation, "lh1").line_height, LineHeight::Px(26.0));
    assert_eq!(style(&compilation, "lh2").line_height, LineHeight::Px(20.0));
    match style(&compilation, "lh3").line_height {
        LineHeight::Number(factor) => approx(factor, 1.8),
        other => panic!("expected numeric line-height, got {other:?}"),
    }
    let lines = &text_run(&compilation, "lhbox").lines;
    assert_eq!(lines.len(), 1);
    approx(layout_box(&compilation, "lhbox").content.height, 26.0);
}

#[test]
fn flex_grid_border_radius_and_inline_block_use_calc_sizing_and_gaps() {
    let html = r#"
        <div id="flex"><div id="fa"></div><div id="fb"></div><div id="fc"></div></div>
        <div id="flexbasis"><div id="fi1"></div><div id="fi2"></div></div>
        <div id="grid"><div id="ga"></div><div id="gb"></div></div>
        <div id="ib">hello</div>
        <div id="radius"></div>
        <div id="corner"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #flex {
            display: flex;
            flex-wrap: wrap;
            width: 250px;
            column-gap: calc(10px + 2%);
            row-gap: calc(10px + 2vh);
        }
        #fa, #fb, #fc { width: 100px; height: 20px; flex: none; }
        #flexbasis { display: flex; width: 400px; }
        #fi1 { flex: 0 0 calc(25% + 10px); height: 20px; }
        #fi2 { flex: 1 1 0; height: 20px; }
        #grid {
            display: grid;
            width: 400px;
            grid-template-columns: calc(50% - 20px) calc(25% + 10px);
            column-gap: calc(10px + 1%);
        }
        #ga, #gb { height: 20px; }
        #ib { display: inline-block; width: calc(10px + 2em); height: calc(1rem + 4px); }
        #radius {
            width: 200px;
            height: 100px;
            font-size: 20px;
            border-radius: calc(10px + 5%) calc(1em) / calc(2rem) calc(50%);
        }
        #corner {
            font-size: 10px;
            border-top-left-radius: calc(50% - 5px);
            border-bottom-right-radius: calc(2em + 1vw);
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    let fa = layout_box(&compilation, "fa");
    let fb = layout_box(&compilation, "fb");
    let fc = layout_box(&compilation, "fc");
    approx(fa.content.x, 0.0);
    approx(fb.content.x - fa.content.x, 115.0);
    approx(fa.content.y, 0.0);
    approx(fc.content.x, 0.0);
    approx(fc.content.y, 36.0);

    let fi1 = layout_box(&compilation, "fi1");
    let fi2 = layout_box(&compilation, "fi2");
    approx(fi1.content.width, 110.0);
    approx(fi2.content.width, 290.0);
    approx(fi2.content.x - fi1.content.x, 110.0);

    let ga = layout_box(&compilation, "ga");
    let gb = layout_box(&compilation, "gb");
    approx(ga.content.x, 0.0);
    approx(ga.content.width, 180.0);
    approx(gb.content.x - ga.content.x, 194.0);
    approx(gb.content.width, 110.0);

    let ib = layout_box(&compilation, "ib");
    approx(ib.content.width, 42.0);
    approx(ib.content.height, 20.0);

    let radius = style(&compilation, "radius");
    match &radius.border_radius.top_left.x {
        Dimension::Calc { px, percent } => {
            approx(*px, 10.0);
            approx(*percent, 0.05);
        }
        other => panic!("expected mixed calc radius, got {other:?}"),
    }
    approx(radius.border_radius.top_left.y.resolve(100.0).expect("y"), 32.0);
    approx(radius.border_radius.top_right.x.resolve(200.0).expect("x"), 20.0);
    approx(radius.border_radius.top_right.y.resolve(100.0).expect("y"), 50.0);
    approx(radius.border_radius.top_left.x.resolve(200.0).expect("x"), 20.0);

    let corner = style(&compilation, "corner");
    approx(corner.border_radius.top_left.x.resolve(100.0).expect("x"), 45.0);
    approx(corner.border_radius.top_left.y.resolve(100.0).expect("y"), 45.0);
    approx(corner.border_radius.bottom_right.x.resolve(100.0).expect("x"), 24.0);
    approx(corner.border_radius.bottom_right.y.resolve(100.0).expect("y"), 24.0);
}

#[test]
fn inset_calc_resolves_relative_and_absolute_positioning() {
    let html = r#"
        <div id="parent"><div id="rel"></div></div>
        <div id="parent2"><div id="rel2"></div></div>
        <div id="abs-parent"><div id="abs"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { width: 200px; height: 100px; }
        #rel { position: relative; left: calc(50% - 10px); top: calc(10% + 5px); width: 20px; height: 20px; }
        #parent2 { width: 200px; height: 100px; }
        #rel2 { position: relative; right: calc(10% + 2px); bottom: calc(10% + 5px); width: 20px; height: 20px; }
        #abs-parent { position: relative; width: 200px; height: 100px; }
        #abs {
            position: absolute;
            left: calc(10% + 5px);
            right: calc(20% - 10px);
            top: calc(10% + 2px);
            bottom: calc(20% - 5px);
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
    approx(rel.content.x - parent.content.x, 90.0);
    approx(rel.content.y - parent.content.y, 15.0);

    let parent2 = layout_box(&compilation, "parent2");
    let rel2 = layout_box(&compilation, "rel2");
    approx(rel2.content.x - parent2.content.x, -22.0);
    approx(rel2.content.y - parent2.content.y, -15.0);

    let abs_parent = layout_box(&compilation, "abs-parent");
    let abs = layout_box(&compilation, "abs");
    approx(abs.content.x - abs_parent.content.x, 25.0);
    approx(abs.content.y - abs_parent.content.y, 12.0);
    approx(abs.content.width, 145.0);
    approx(abs.content.height, 73.0);
}

#[test]
fn transform_translate_accepts_calc_lengths() {
    let html = r#"<div id="t"></div>"#;
    let css = r#"
        #t {
            font-size: 20px;
            transform: translate(calc(50% - 10px), calc(1rem + 2px))
                translateX(calc(2em)) translateY(calc(1vh + 1px));
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );
    let operations = &style(&compilation, "t").transform;
    assert_eq!(operations.len(), 3);
    match &operations[0] {
        TransformOp::Translate { x, y } => {
            approx(x.resolve(100.0).expect("x"), 40.0);
            approx(y.resolve(100.0).expect("y"), 18.0);
            assert!(matches!(x, Dimension::Calc { .. }));
        }
        other => panic!("expected translate, got {other:?}"),
    }
    match &operations[1] {
        TransformOp::TranslateX(x) => approx(x.resolve(100.0).expect("x"), 40.0),
        other => panic!("expected translateX, got {other:?}"),
    }
    match &operations[2] {
        TransformOp::TranslateY(y) => approx(y.resolve(100.0).expect("y"), 4.0),
        other => panic!("expected translateY, got {other:?}"),
    }
}

#[test]
fn cascade_variables_inheritance_and_important_work_inside_calc() {
    let html = r#"
        <div id="parent">
            <div id="child"></div>
            <div id="var2"></div>
            <div id="varmul"></div>
            <div id="nestedvar"></div>
            <div id="emchild"></div>
            <div id="important"></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent {
            --half: 50% - 10px;
            --factor: 2;
            --calcw: calc(25% + 5px);
            width: 400px;
            font-size: calc(1rem + 4px);
        }
        #child { width: calc(var(--half) + 1em); }
        #var2 { width: calc(var(--missing, 100px + 2rem)); }
        #varmul { width: calc(10px * var(--factor)); }
        #nestedvar { width: calc(var(--calcw) * 2); }
        #emchild { font-size: calc(1em + 2px); }
        #important { width: 100px; width: calc(50% + 5px) !important; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );

    approx(style(&compilation, "parent").font_size, 20.0);
    approx(style(&compilation, "child").font_size, 20.0);
    approx(
        style(&compilation, "child").width.resolve(400.0).expect("child width"),
        210.0,
    );
    approx(
        style(&compilation, "var2").width.resolve(400.0).expect("fallback width"),
        132.0,
    );
    approx(
        style(&compilation, "varmul").width.resolve(400.0).expect("var number"),
        20.0,
    );
    approx(
        style(&compilation, "nestedvar").width.resolve(400.0).expect("nested calc"),
        210.0,
    );
    approx(style(&compilation, "emchild").font_size, 22.0);
    approx(
        style(&compilation, "important").width.resolve(400.0).expect("important width"),
        205.0,
    );
    approx(layout_box(&compilation, "child").content.width, 210.0);
}

#[test]
fn forced_states_apply_calc_values() {
    let html = r#"<div id="btn"></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #btn { width: 100px; height: 20px; }
        #btn:hover { width: calc(50% + 10px); padding-left: calc(1em + 4px); }
    "#;
    let plain = compile(html, &[css], &options()).expect("compile");
    approx(style(&plain, "btn").width.resolve(400.0).expect("width"), 100.0);
    approx(layout_box(&plain, "btn").content.width, 100.0);

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("btn", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    approx(style(&hovered, "btn").width.resolve(400.0).expect("width"), 210.0);
    approx(style(&hovered, "btn").padding.left.resolve(400.0).expect("padding"), 20.0);
    approx(layout_box(&hovered, "btn").content.width, 210.0);
    approx(layout_box(&hovered, "btn").padding.left, 20.0);
}

#[test]
fn invalid_and_unsupported_calc_values_emit_contextual_diagnostics_and_fallback() {
    let html = r#"
        <div id="bad" class="bad"></div>
        <div id="fallback" class="fallback"></div>
        <div id="inline" style="width: calc(10px / 0)"></div>
    "#;
    let css = r#"
.bad {
    width: calc(100% / 0);
    height: calc(10ch);
    padding: calc(1px + 2);
    margin: calc(1px * 2px);
    gap: calc(foo(1px));
    font-size: calc(1px / 0);
    border-radius: calc(1px +);
    line-height: calc(1e38px * 1e38);
}
.fallback {
    width: 120px;
    width: calc(50% / 0);
    padding: 10px;
    padding: calc(1px / 0);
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
    assert!(width.message.contains("division by zero"), "{}", width.message);

    let height = calc_diagnostic(&compilation, DiagnosticCode::UnsupportedValue, "height", ".bad");
    assert!(height.message.contains("unit"), "{}", height.message);
    assert!(height.message.contains("ch"), "{}", height.message);
    let gap = calc_diagnostic(&compilation, DiagnosticCode::UnsupportedValue, "gap", ".bad");
    assert!(gap.message.contains("foo"), "{}", gap.message);
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "padding", ".bad");
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "margin", ".bad");
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "font-size", ".bad");
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "border-radius", ".bad");
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "line-height", ".bad");
    assert!(
        calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "width", ".fallback")
            .message
            .contains("division by zero")
    );
    calc_diagnostic(&compilation, DiagnosticCode::InvalidValue, "padding", ".fallback");

    let inline = calc_diagnostic(
        &compilation,
        DiagnosticCode::InvalidValue,
        "width",
        "inline style",
    );
    assert_eq!(inline.element.as_deref(), Some(inline_path.as_str()));
    assert!(inline.location.is_some());
    assert!(inline.message.contains("division by zero"));

    // Invalid declarations leave earlier valid declarations / initial values intact.
    let fallback_style = style(&compilation, "fallback");
    assert_eq!(fallback_style.width, Dimension::Px(120.0));
    approx(layout_box(&compilation, "fallback").content.width, 120.0);
    for side in [
        &fallback_style.padding.top,
        &fallback_style.padding.right,
        &fallback_style.padding.bottom,
        &fallback_style.padding.left,
    ] {
        assert_eq!(*side, Dimension::Px(10.0));
    }
    let bad_style = style(&compilation, "bad");
    assert_eq!(bad_style.width, Dimension::Auto);
    assert!(layout_box(&compilation, "bad").content.width.is_finite());
}

#[test]
fn negative_calc_values_follow_property_constraints() {
    let html = r#"
        <div id="neg" class="neg"></div>
        <div id="margin-neg"></div>
        <div id="radius-neg"></div>
        <div id="fs-zero"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .neg {
            width: calc(-10px);
            height: calc(10% - 20px - 10%);
            padding: calc(-1px - 1%);
            gap: calc(-4px);
            line-height: calc(-2px);
            border-radius: calc(-10% - 2px);
        }
        #margin-neg { margin-left: calc(-10% - 5px); }
        #radius-neg { border-top-left-radius: calc(-5px); }
        #fs-zero { font-size: calc(0px); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    for property in [
        "width",
        "height",
        "padding",
        "gap",
        "line-height",
        "border-radius",
        "font-size",
    ] {
        assert!(
            compilation
                .diagnostics
                .with_code(DiagnosticCode::InvalidValue)
                .any(|diagnostic| {
                    diagnostic.message.contains(property)
                        && diagnostic.message.contains("calc()")
                }),
            "missing negative calc diagnostic for {property}: {:?}",
            compilation.diagnostics
        );
    }
    assert_eq!(style(&compilation, "neg").width, Dimension::Auto);
    assert_eq!(style(&compilation, "neg").line_height, LineHeight::Normal);

    let margin_neg = style(&compilation, "margin-neg");
    match &margin_neg.margin.left {
        Dimension::Calc { px, percent } => {
            approx(*px, -5.0);
            approx(*percent, -0.1);
        }
        other => panic!("expected negative calc margin to remain valid, got {other:?}"),
    }
    approx(
        layout_box(&compilation, "margin-neg").margin.left,
        -45.0,
    );
    assert_eq!(style(&compilation, "radius-neg").border_radius.top_left.x, Dimension::default());
    assert!(compilation
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .any(|diagnostic| diagnostic.message.contains("radius-negative")
            || diagnostic.message.contains("border-top-left-radius")));
}
