//! M40 CSS `inset` shorthand v1: one-to-four-value expansion to
//! top/right/bottom/left, auto/length/percentage/calc()/math parsing parity
//! with longhands, typed diagnostics and fallback, cascade/specificity/
//! !important/var()/forced-state behavior, non-inheritance, and relative,
//! absolute, percentage, calc/math, negative, and shrink-to-fit layout.

use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, Compilation,
    CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, Dimension, ForcedStates,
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

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn assert_px(dimension: &Dimension, expected: f32) {
    match dimension {
        Dimension::Px(value) => approx(*value, expected),
        other => panic!("expected Px({expected}), got {other:?}"),
    }
}

fn assert_percent(dimension: &Dimension, expected: f32) {
    match dimension {
        Dimension::Percent(value) => approx(*value, expected),
        other => panic!("expected Percent({expected}), got {other:?}"),
    }
}

fn assert_inset_px(
    compilation: &Compilation,
    id: &str,
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
) {
    let style = style(compilation, id);
    assert_px(&style.inset_top, top);
    assert_px(&style.inset_right, right);
    assert_px(&style.inset_bottom, bottom);
    assert_px(&style.inset_left, left);
}

fn parse_longhand(property: PropertyId, input: &str, context: ValueContext) -> Dimension {
    match parse_declared_value(property, input, context) {
        Ok(PropertyValue::Dimension(dimension)) => dimension,
        Ok(other) => panic!("expected dimension for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid {property:?} {input:?}, got {error}"),
    }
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

#[test]
fn inset_shorthand_expands_one_to_four_values_and_matches_longhands() {
    assert!(is_supported_property("inset"));
    let html = r#"
        <div id="one"></div>
        <div id="two"></div>
        <div id="three"></div>
        <div id="four"></div>
        <div id="mixed"></div>
        <div id="negative"></div>
        <div id="math"></div>
        <div id="longhand"></div>
        <div id="inline-case" style="INSET: 3px 4px"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #one { inset: 10px; }
        #two { inset: 10px 20px; }
        #three { inset: 10px 20px 30px; }
        #four { inset: 10px 20px 30px 40px; }
        #mixed { font-size: 20px; inset: AUTO 10% 2em calc(10% + 5px); }
        #negative { inset: -5px +10px -15% 0; }
        #math {
            inset: min(10%, 20px) max(10px, 20%) clamp(5px, 10%, 12px)
                calc(20% - 2px);
        }
        #longhand { top: 10px; right: 20px; bottom: 30px; left: 40px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_inset_px(&compilation, "one", 10.0, 10.0, 10.0, 10.0);
    assert_inset_px(&compilation, "two", 10.0, 20.0, 10.0, 20.0);
    assert_inset_px(&compilation, "three", 10.0, 20.0, 30.0, 20.0);
    assert_inset_px(&compilation, "four", 10.0, 20.0, 30.0, 40.0);
    assert_inset_px(&compilation, "inline-case", 3.0, 4.0, 3.0, 4.0);

    let longhand = style(&compilation, "longhand");
    let four = style(&compilation, "four");
    assert_eq!(longhand.inset_top, four.inset_top);
    assert_eq!(longhand.inset_right, four.inset_right);
    assert_eq!(longhand.inset_bottom, four.inset_bottom);
    assert_eq!(longhand.inset_left, four.inset_left);

    let mixed = style(&compilation, "mixed");
    assert_eq!(mixed.inset_top, Dimension::Auto);
    assert_percent(&mixed.inset_right, 0.1);
    assert_px(&mixed.inset_bottom, 40.0);
    match &mixed.inset_left {
        Dimension::Calc { px, percent } => {
            approx(*px, 5.0);
            approx(*percent, 0.1);
        }
        other => panic!("expected calc inset left, got {other:?}"),
    }
    approx(mixed.inset_right.resolve(200.0).expect("right"), 20.0);
    approx(mixed.inset_left.resolve(200.0).expect("left"), 25.0);

    let negative = style(&compilation, "negative");
    assert_px(&negative.inset_top, -5.0);
    assert_px(&negative.inset_right, 10.0);
    assert_percent(&negative.inset_bottom, -0.15);
    assert_px(&negative.inset_left, 0.0);
    approx(negative.inset_bottom.resolve(100.0).expect("bottom"), -15.0);
    assert!(
        matches!(&negative.inset_left, Dimension::Px(value) if value.to_bits() == 0),
        "unitless zero must normalize to +0.0"
    );

    let math = style(&compilation, "math");
    approx(math.inset_top.resolve(200.0).expect("top"), 20.0);
    approx(math.inset_right.resolve(200.0).expect("right"), 40.0);
    approx(math.inset_bottom.resolve(200.0).expect("bottom"), 12.0);
    match &math.inset_left {
        Dimension::Calc { px, percent } => {
            approx(*px, -2.0);
            approx(*percent, 0.2);
        }
        other => panic!("expected calc inset left, got {other:?}"),
    }
    approx(math.inset_left.resolve(200.0).expect("left"), 38.0);
}

#[test]
fn inset_longhand_parser_matches_shorthand_value_acceptance() {
    let context = ValueContext::default();
    assert_eq!(
        parse_longhand(PropertyId::Top, "auto", context),
        Dimension::Auto
    );
    assert_eq!(
        parse_longhand(PropertyId::Top, "0", context),
        Dimension::Px(0.0)
    );
    assert_eq!(
        parse_longhand(PropertyId::Top, "-5px", context),
        Dimension::Px(-5.0)
    );
    assert_eq!(
        parse_longhand(PropertyId::Top, "10%", context),
        Dimension::Percent(0.1)
    );
    match parse_longhand(PropertyId::Top, "calc(10% + 5px)", context) {
        Dimension::Calc { px, percent } => {
            approx(px, 5.0);
            approx(percent, 0.1);
        }
        other => panic!("expected calc dimension, got {other:?}"),
    }
    let math = parse_longhand(PropertyId::Top, "min(10px, 20%)", context);
    approx(math.resolve(200.0).expect("math resolves"), 10.0);

    for (property, input, kind, message_part) in [
        (PropertyId::Top, "2", ValueErrorKind::Unsupported, "expected a length or auto"),
        (PropertyId::Top, "1pt", ValueErrorKind::Unsupported, "expected a length or auto"),
        (PropertyId::Top, "inherit", ValueErrorKind::Unsupported, "expected a length or auto"),
        (PropertyId::Top, "1px 2px", ValueErrorKind::Unsupported, "expected a length or auto"),
        (PropertyId::Top, "calc(1pt)", ValueErrorKind::Unsupported, "unit 'pt'"),
        (PropertyId::Top, "calc()", ValueErrorKind::Invalid, "empty expression"),
        (PropertyId::Top, "calc(1px / 0)", ValueErrorKind::Invalid, "division by zero"),
        (PropertyId::Right, "min(1px, 2)", ValueErrorKind::Invalid, "cannot mix numbers and lengths"),
        (PropertyId::Bottom, "clamp(1px, 2px)", ValueErrorKind::Invalid, "exactly 3 arguments"),
        (PropertyId::Left, "min(1px, 2px, )", ValueErrorKind::Invalid, "empty argument"),
    ] {
        let error = parse_declared_value(property, input, context)
            .expect_err(&format!("expected error for {input:?}"));
        assert_eq!(error.kind, kind, "{property:?} {input:?}: {error}");
        assert_eq!(error.property, property.as_str(), "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{property:?} {input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn inset_diagnostics_are_typed_and_preserve_prior_values() {
    let invalid_cases = [
        ("too-many", "1px 2px 3px 4px 5px", "expected one to four values"),
        ("calc-divzero", "calc(1px / 0) 2px", "division by zero"),
        ("calc-empty-fn", "calc() 2px", "empty expression"),
        ("calc-empty-arg", "min(1px, 2px, ) 2px", "empty argument"),
        ("calc-mixed", "min(1px, 2) 2px", "cannot mix numbers and lengths"),
        ("calc-args", "clamp(1px, 2px) 2px", "exactly 3 arguments"),
    ];
    let unsupported_cases = [
        ("unitless", "2", "expected length or auto"),
        ("unit-pt", "1pt 2px", "expected length or auto"),
        ("inherit", "inherit", "expected length or auto"),
        ("initial", "initial", "expected length or auto"),
        ("unset", "unset", "expected length or auto"),
        ("revert", "revert", "expected length or auto"),
        ("function", "foo(1px)", "expected length or auto"),
        ("calc-pt", "calc(1pt) 2px", "pt"),
        ("calc-trig", "min(1px, calc(sin(1px)))", "sin"),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"inset: 4px 5px 6px 7px; inset: 2\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ inset: 4px 5px 6px 7px; inset: {value}; }}\n"
        ));
    }
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "inset must be recognized as a supported shorthand: {:?}",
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
        assert_inset_px(&compilation, id, 4.0, 5.0, 6.0, 7.0);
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
        assert_inset_px(&compilation, id, 4.0, 5.0, 6.0, 7.0);
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::UnsupportedValue, "{inline:?}");
    assert!(
        inline.message.contains("expected length or auto"),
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
    assert_inset_px(&compilation, "inline-bad", 4.0, 5.0, 6.0, 7.0);
}

#[test]
fn inset_cascades_with_specificity_importance_variables_and_forced_states() {
    let html = r#"
        <div id="longhand-then-shorthand"></div>
        <div id="shorthand-then-longhand"></div>
        <div id="important-longhand"></div>
        <div id="important-shorthand"></div>
        <div id="specificity"></div>
        <div id="inline" style="inset: 3px 4px"></div>
        <div id="inline-important" style="inset: 9px 8px !important"></div>
        <div id="var"></div>
        <div id="var-fallback"></div>
        <div id="parent"><div id="child"></div></div>
        <div id="state"></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #longhand-then-shorthand {
            top: 1px; right: 2px; bottom: 3px; left: 4px;
            inset: 10px 20px;
        }
        #shorthand-then-longhand { inset: 10px 20px; left: 30px; top: 40px; }
        #important-longhand { inset: 10px 20px; left: 30px !important; }
        #important-shorthand { top: 40px !important; inset: 10px 20px; }
        #specificity { inset: 10px 15px 20px 25px; }
        div#specificity { inset: 1px 2px; }
        #inline { inset: 10px 20px; }
        #inline-important { inset: 1px 2px !important; }
        #var {
            --x: 12px;
            --y: calc(10% + 5px);
            inset: 1px var(--x) 3px var(--y);
        }
        #var-fallback { inset: 1px var(--missing, 7px); }
        #parent { inset: 10px 20px 30px 40px; }
        #state { inset: 1px 2px; }
        #state:hover { inset: 6px 7px 8px 9px; }
        #state:focus { inset: 5px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_inset_px(&compilation, "longhand-then-shorthand", 10.0, 20.0, 10.0, 20.0);
    assert_inset_px(&compilation, "shorthand-then-longhand", 40.0, 20.0, 10.0, 30.0);
    assert_inset_px(&compilation, "important-longhand", 10.0, 20.0, 10.0, 30.0);
    assert_inset_px(&compilation, "important-shorthand", 40.0, 20.0, 10.0, 20.0);
    assert_inset_px(&compilation, "specificity", 1.0, 2.0, 1.0, 2.0);
    assert_inset_px(&compilation, "inline", 3.0, 4.0, 3.0, 4.0);
    assert_inset_px(&compilation, "inline-important", 9.0, 8.0, 9.0, 8.0);
    assert_inset_px(&compilation, "var-fallback", 1.0, 7.0, 1.0, 7.0);

    let var = style(&compilation, "var");
    assert_px(&var.inset_top, 1.0);
    assert_px(&var.inset_right, 12.0);
    assert_px(&var.inset_bottom, 3.0);
    match &var.inset_left {
        Dimension::Calc { px, percent } => {
            approx(*px, 5.0);
            approx(*percent, 0.1);
        }
        other => panic!("expected calc inset left, got {other:?}"),
    }
    approx(var.inset_left.resolve(200.0).expect("left"), 25.0);

    let child = style(&compilation, "child");
    assert_eq!(child.inset_top, Dimension::Auto);
    assert_eq!(child.inset_right, Dimension::Auto);
    assert_eq!(child.inset_bottom, Dimension::Auto);
    assert_eq!(child.inset_left, Dimension::Auto);
    assert_inset_px(&compilation, "state", 1.0, 2.0, 1.0, 2.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("state", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    assert!(
        hovered.diagnostics.is_empty(),
        "unexpected hover diagnostics: {:?}",
        hovered.diagnostics.as_slice()
    );
    assert_inset_px(&hovered, "state", 6.0, 7.0, 8.0, 9.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("state", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    assert!(
        focused.diagnostics.is_empty(),
        "unexpected focus diagnostics: {:?}",
        focused.diagnostics.as_slice()
    );
    assert_inset_px(&focused, "state", 5.0, 5.0, 5.0, 5.0);
}

#[test]
fn inset_shorthand_layouts_relative_absolute_percentage_calc_math_negative_and_shrink_fit() {
    let html = r#"
        <div id="rel-parent-two" class="rel-parent"><div id="rel-two"></div></div>
        <div id="rel-parent-right" class="rel-parent"><div id="rel-right"></div></div>
        <div id="rel-parent-bottom" class="rel-parent"><div id="rel-bottom"></div></div>
        <div id="rel-parent-percent" class="rel-parent"><div id="rel-percent"></div></div>
        <div id="rel-parent-math" class="rel-parent"><div id="rel-math"></div></div>
        <div id="rel-indef-parent"><div id="rel-indef"></div></div>
        <div id="abs-parent">
            <div id="abs-fill"></div>
            <div id="abs-offset"></div>
            <div id="abs-percent"></div>
            <div id="abs-calc"></div>
            <div id="abs-math"></div>
            <div id="abs-neg"></div>
            <div id="abs-shrink"><div id="abs-shrink-content"></div></div>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .rel-parent { width: 200px; height: 100px; }
        .rel-parent > div { position: relative; width: 20px; height: 20px; }
        #rel-two { inset: 5px 10px; }
        #rel-right { inset: auto 20px auto auto; }
        #rel-bottom { inset: auto auto 10% auto; }
        #rel-percent { inset: 10% 25%; }
        #rel-math {
            inset: clamp(4px, 10%, 8px) min(30%, 20px) auto max(10%, 12px);
        }
        #rel-indef-parent { width: 200px; }
        #rel-indef { position: relative; inset: 50% 10%; width: 20px; height: 20px; }
        #abs-parent { position: relative; width: 200px; height: 100px; }
        #abs-parent > div { position: absolute; }
        #abs-fill { inset: 10px 20px; }
        #abs-offset { inset: 5px auto auto 15px; width: 50px; height: 20px; }
        #abs-percent { inset: 10% 20%; }
        #abs-calc { inset: calc(10% + 5px) calc(20% - 10px); }
        #abs-math {
            inset: min(10%, 20px) max(10%, 40px) clamp(5px, 15%, 12px)
                min(20%, 30px);
        }
        #abs-neg { inset: -10px auto auto -5px; width: 20px; height: 20px; }
        #abs-shrink { inset: 12px auto auto 18px; }
        #abs-shrink-content { width: 44px; height: 24px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    let rel_two_parent = layout_box(&compilation, "rel-parent-two");
    let rel_two = layout_box(&compilation, "rel-two");
    approx(rel_two.content.x - rel_two_parent.content.x, 10.0);
    approx(rel_two.content.y - rel_two_parent.content.y, 5.0);

    let rel_right_parent = layout_box(&compilation, "rel-parent-right");
    let rel_right = layout_box(&compilation, "rel-right");
    approx(rel_right.content.x - rel_right_parent.content.x, -20.0);
    approx(rel_right.content.y - rel_right_parent.content.y, 0.0);

    let rel_bottom_parent = layout_box(&compilation, "rel-parent-bottom");
    let rel_bottom = layout_box(&compilation, "rel-bottom");
    approx(rel_bottom.content.x - rel_bottom_parent.content.x, 0.0);
    approx(rel_bottom.content.y - rel_bottom_parent.content.y, -10.0);

    let rel_percent_parent = layout_box(&compilation, "rel-parent-percent");
    let rel_percent = layout_box(&compilation, "rel-percent");
    approx(rel_percent.content.x - rel_percent_parent.content.x, 50.0);
    approx(rel_percent.content.y - rel_percent_parent.content.y, 10.0);

    let rel_math_parent = layout_box(&compilation, "rel-parent-math");
    let rel_math = layout_box(&compilation, "rel-math");
    approx(rel_math.content.x - rel_math_parent.content.x, 20.0);
    approx(rel_math.content.y - rel_math_parent.content.y, 8.0);

    let rel_indef_parent = layout_box(&compilation, "rel-indef-parent");
    let rel_indef = layout_box(&compilation, "rel-indef");
    approx(rel_indef.content.x - rel_indef_parent.content.x, 20.0);
    approx(rel_indef.content.y - rel_indef_parent.content.y, 0.0);

    let abs_parent = layout_box(&compilation, "abs-parent");
    let abs_fill = layout_box(&compilation, "abs-fill");
    approx(abs_fill.content.x - abs_parent.content.x, 20.0);
    approx(abs_fill.content.y - abs_parent.content.y, 10.0);
    approx(abs_fill.content.width, 160.0);
    approx(abs_fill.content.height, 80.0);

    let abs_offset = layout_box(&compilation, "abs-offset");
    approx(abs_offset.content.x - abs_parent.content.x, 15.0);
    approx(abs_offset.content.y - abs_parent.content.y, 5.0);
    approx(abs_offset.content.width, 50.0);
    approx(abs_offset.content.height, 20.0);

    let abs_percent = layout_box(&compilation, "abs-percent");
    approx(abs_percent.content.x - abs_parent.content.x, 40.0);
    approx(abs_percent.content.y - abs_parent.content.y, 10.0);
    approx(abs_percent.content.width, 120.0);
    approx(abs_percent.content.height, 80.0);

    let abs_calc = layout_box(&compilation, "abs-calc");
    approx(abs_calc.content.x - abs_parent.content.x, 30.0);
    approx(abs_calc.content.y - abs_parent.content.y, 15.0);
    approx(abs_calc.content.width, 140.0);
    approx(abs_calc.content.height, 70.0);

    let abs_math = layout_box(&compilation, "abs-math");
    approx(abs_math.content.x - abs_parent.content.x, 30.0);
    approx(abs_math.content.y - abs_parent.content.y, 10.0);
    approx(abs_math.content.width, 130.0);
    approx(abs_math.content.height, 78.0);

    let abs_neg = layout_box(&compilation, "abs-neg");
    approx(abs_neg.content.x - abs_parent.content.x, -5.0);
    approx(abs_neg.content.y - abs_parent.content.y, -10.0);
    approx(abs_neg.content.width, 20.0);
    approx(abs_neg.content.height, 20.0);

    let abs_shrink = layout_box(&compilation, "abs-shrink");
    approx(abs_shrink.content.x - abs_parent.content.x, 18.0);
    approx(abs_shrink.content.y - abs_parent.content.y, 12.0);
    approx(abs_shrink.content.width, 44.0);
    approx(abs_shrink.content.height, 24.0);
}
