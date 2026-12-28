//! M40 CSS vertical-align v1: parsing (keywords, signed px/em/rem/% and
//! calc()/min()/max()/clamp() offsets), typed diagnostics and fallback,
//! non-inheritance and cascade, baseline pixel/geometry identity, keyword and
//! offset layout math, line-height expansion, wrapping/hard breaks,
//! text-indent/justify/white-space/decorations/shadows interactions, inline
//! ancestors, inline-block/flex/grid intrinsic sizing, forced states, and
//! bounded degenerate values.

use ninocut_html::{
    compile, is_supported_property, parse_declared_value, BoxId, Compilation, CompileOptions,
    ComputedStyle, DiagnosticCode, Dimension, ForcedStates, InteractionState, LayoutBox, NodeId,
    PropertyId, PropertyValue, Size, TextRun, ValueContext, ValueErrorKind, VerticalAlign,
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
    ninocut_html::compile_with_states(html, &[css], &options(), states)
        .expect("compile with states")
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

fn first_text_run_from(compilation: &Compilation, box_id: BoxId) -> Option<&TextRun> {
    let layout_box = compilation.layout.get(box_id)?;
    if let Some(run) = &layout_box.text {
        if !run.text.trim().is_empty() {
            return Some(run);
        }
    }
    for child in &layout_box.children {
        if let Some(run) = first_text_run_from(compilation, *child) {
            return Some(run);
        }
    }
    None
}

fn first_text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a TextRun {
    first_text_run_from(compilation, box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing text run html:{id}"))
}

fn run_exact<'a>(compilation: &'a Compilation, text: &str) -> &'a TextRun {
    compilation
        .layout
        .iter()
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .find(|run| run.text.trim() == text)
        .unwrap_or_else(|| panic!("missing text run with trimmed text {text:?}"))
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn parse_vertical_align(input: &str, context: ValueContext) -> VerticalAlign {
    match parse_declared_value(PropertyId::VerticalAlign, input, context) {
        Ok(PropertyValue::VerticalAlign(value)) => value,
        Ok(other) => panic!("expected vertical-align for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid vertical-align {input:?}, got {error}"),
    }
}

fn parse_offset(input: &str, context: ValueContext) -> Dimension {
    match parse_vertical_align(input, context) {
        VerticalAlign::Offset(dimension) => dimension,
        other => panic!("expected offset for {input:?}, got {other:?}"),
    }
}

fn assert_resolves(input: &str, context: ValueContext, base: f32, expected: f32) {
    let dimension = parse_offset(input, context);
    let actual = dimension
        .resolve(base)
        .unwrap_or_else(|| panic!("{input}: dimension must resolve"));
    assert!(
        (actual - expected).abs() < 1e-4,
        "{input}: expected {expected} at base {base}, got {actual}"
    );
    if expected == 0.0 {
        assert_eq!(actual.to_bits(), 0, "{input} must normalize zero to +0.0");
    }
}

fn assert_invalid(input: &str, message_part: &str) {
    let error = parse_declared_value(PropertyId::VerticalAlign, input, ValueContext::default())
        .expect_err(&format!("expected invalid vertical-align {input:?}"));
    assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
    assert_eq!(error.property, "vertical-align", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

fn assert_unsupported(input: &str, message_part: &str) {
    let error = parse_declared_value(PropertyId::VerticalAlign, input, ValueContext::default())
        .expect_err(&format!("expected unsupported vertical-align {input:?}"));
    assert_eq!(
        error.kind,
        ValueErrorKind::Unsupported,
        "{input:?}: {error}"
    );
    assert_eq!(error.property, "vertical-align", "{input:?}");
    assert!(
        error.message.contains(message_part),
        "{input:?}: expected message containing {message_part:?}, got {:?}",
        error.message
    );
}

#[test]
fn vertical_align_parses_keywords_offsets_percentages_math_and_diagnostics() {
    assert!(is_supported_property("vertical-align"));
    assert_eq!(
        PropertyId::from_name("vertical-align"),
        Some(PropertyId::VerticalAlign)
    );
    assert_eq!(PropertyId::VerticalAlign.as_str(), "vertical-align");

    let default = ValueContext::default();
    for (input, expected) in [
        ("baseline", VerticalAlign::Baseline),
        ("BASELINE", VerticalAlign::Baseline),
        ("middle", VerticalAlign::Middle),
        ("MiDdLe", VerticalAlign::Middle),
        ("top", VerticalAlign::Top),
        ("bottom", VerticalAlign::Bottom),
        ("text-top", VerticalAlign::TextTop),
        ("TEXT-TOP", VerticalAlign::TextTop),
        ("text-bottom", VerticalAlign::TextBottom),
        ("sub", VerticalAlign::Sub),
        ("super", VerticalAlign::Super),
        ("SUPER", VerticalAlign::Super),
    ] {
        assert_eq!(parse_vertical_align(input, default), expected, "{input}");
    }

    for input in [
        "0",
        "-0",
        "0px",
        "-0px",
        "0em",
        "0rem",
        "calc(1px - 1px)",
        "calc(0%)",
    ] {
        let dimension = parse_offset(input, default);
        assert!(
            matches!(dimension, Dimension::Px(value) if value.to_bits() == 0),
            "{input}: expected normalized Px(0.0), got {dimension:?}"
        );
        assert_resolves(input, default, 16.0, 0.0);
    }
    let zero_percent = parse_offset("0%", default);
    assert!(
        matches!(zero_percent, Dimension::Percent(value) if value.to_bits() == 0),
        "expected normalized Percent(0.0), got {zero_percent:?}"
    );
    assert!(matches!(
        parse_offset("-0%", default),
        Dimension::Percent(value) if value.to_bits() == 0
    ));

    let context = ValueContext {
        font_size: 20.0,
        parent_font_size: 32.0,
        root_font_size: 32.0,
        viewport_width: 500.0,
        viewport_height: 200.0,
        ..Default::default()
    };
    for (input, expected) in [
        ("2px", 2.0),
        ("+2px", 2.0),
        ("-1.5px", -1.5),
        ("2PX", 2.0),
        ("1em", 20.0),
        ("0.25em", 5.0),
        ("1rem", 32.0),
        ("0.5rem", 16.0),
        ("calc(1em + 2px)", 22.0),
        ("calc(1vw + 1vh)", 7.0),
        ("calc((10px + 2px) / 2)", 6.0),
        ("calc(2 * (0.1em + 1px))", 6.0),
        ("calc(-1em + 4px)", -16.0),
        ("min(1px, 2em)", 1.0),
        ("max(1px, 2em)", 40.0),
        ("clamp(10px, 1em, 30px)", 20.0),
        ("calc(min(2em, 100px) + max(1px, 10px))", 50.0),
    ] {
        assert_resolves(input, context, 40.0, expected);
    }
    for (input, expected) in [
        ("50%", 20.0),
        ("-25%", -10.0),
        ("calc(25% + 2px)", 12.0),
        ("calc(50% - 50%)", 0.0),
        ("calc(25%)", 10.0),
        ("min(10px, 20%)", 8.0),
        ("max(2px, 5%)", 2.0),
        ("clamp(2px, 20%, 4px)", 4.0),
    ] {
        assert_resolves(input, context, 40.0, expected);
    }

    for (input, message_part) in [
        ("", "expected a single vertical-align"),
        ("1px 2px", "expected a single vertical-align"),
        ("top bottom", "expected a single vertical-align"),
        ("2", "requires a length"),
        ("-3", "requires a length"),
        ("calc()", "empty expression"),
        ("calc(2)", "got a number"),
        ("calc(1px / 0)", "division by zero"),
    ] {
        assert_invalid(input, message_part);
    }
    for (input, message_part) in [
        ("auto", "not supported"),
        ("inherit", "not supported"),
        ("initial", "not supported"),
        ("unset", "not supported"),
        ("revert", "not supported"),
        ("center", "not supported"),
        ("1vw", "expected a vertical-align"),
        ("1cm", "expected a vertical-align"),
        ("1pt", "expected a vertical-align"),
        ("rgb(0, 0, 0)", "only calc()"),
        ("var(--align)", "only calc()"),
    ] {
        assert_unsupported(input, message_part);
    }
}

#[test]
fn vertical_align_computed_style_is_non_inherited_with_typed_fallback() {
    let html = r#"
        <div id="parent"><span id="inherit">aa</span><span id="override">bb</span></div>
        <div id="bad">cc</div>
        <div id="bad-unit">dd</div>
        <div id="unsupported">ee</div>
        <div id="initial">ff</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { width: 100px; vertical-align: super; }
        #override { vertical-align: -2px; }
        #bad { vertical-align: middle; vertical-align: 2; }
        #bad-unit { vertical-align: text-top; vertical-align: 1cm; }
        #unsupported { vertical-align: inherit; }
        #initial { vertical-align: initial; }
    "#;
    let compilation = compile_html(html, css);
    assert_eq!(style(&compilation, "parent").vertical_align, VerticalAlign::Super);
    assert_eq!(
        style(&compilation, "inherit").vertical_align,
        VerticalAlign::Baseline
    );
    assert_eq!(
        style(&compilation, "override").vertical_align,
        VerticalAlign::Offset(Dimension::Px(-2.0))
    );
    assert_eq!(style(&compilation, "bad").vertical_align, VerticalAlign::Middle);
    assert_eq!(
        style(&compilation, "bad-unit").vertical_align,
        VerticalAlign::TextTop
    );
    assert_eq!(
        style(&compilation, "unsupported").vertical_align,
        VerticalAlign::Baseline
    );
    assert_eq!(
        style(&compilation, "initial").vertical_align,
        VerticalAlign::Baseline
    );

    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::InvalidValue));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::UnsupportedValue));
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::UnsupportedProperty));
    let mut vertical_align_diagnostics = 0;
    for diagnostic in compilation.diagnostics.as_slice() {
        if diagnostic.message.contains("vertical-align") {
            vertical_align_diagnostics += 1;
            assert!(
                diagnostic.location.is_some(),
                "diagnostic missing source location: {diagnostic:?}"
            );
            assert!(
                matches!(
                    diagnostic.code,
                    DiagnosticCode::InvalidValue | DiagnosticCode::UnsupportedValue
                ),
                "unexpected vertical-align diagnostic: {diagnostic:?}"
            );
            assert!(!diagnostic.message.trim().is_empty());
        }
    }
    assert_eq!(vertical_align_diagnostics, 4, "{:?}", compilation.diagnostics);
}

#[test]
fn default_baseline_and_zero_offsets_are_layout_identical() {
    let markup = |declaration: &str| {
        format!(
            r#"<div id="row" style="position:absolute;left:20px;top:10px;width:200px;font-size:10px;line-height:16px;white-space:nowrap"><span id="base">AA</span><span id="target" style="{declaration}">BB</span></div>"#
        )
    };
    let default = compile_html(&markup(""), "");
    assert!(
        default.diagnostics.is_empty(),
        "{:?}",
        default.diagnostics.as_slice()
    );
    let default_style = style(&default, "target");
    assert_eq!(default_style.vertical_align, VerticalAlign::Baseline);
    let default_row = layout_box(&default, "row");
    let default_base = first_text_run(&default, "base");
    let default_target = first_text_run(&default, "target");
    approx(default_target.lines[0].rect.y - default_row.content.y, 2.0);
    approx(default_base.lines[0].rect.y - default_row.content.y, 2.0);
    approx(default_row.content.height, 16.0);

    for declaration in [
        "vertical-align: baseline;",
        "vertical-align: 0;",
        "vertical-align: 0px;",
        "vertical-align: -0px;",
        "vertical-align: 0em;",
        "vertical-align: 0rem;",
        "vertical-align: 0%;",
        "vertical-align: calc(1px - 1px);",
    ] {
        let compilation = compile_html(&markup(declaration), "");
        assert!(
            compilation.diagnostics.is_empty(),
            "{declaration}: {:?}",
            compilation.diagnostics.as_slice()
        );
        assert_eq!(
            compilation.layout, default.layout,
            "{declaration} must be layout-identical to default baseline"
        );
    }
}

#[test]
fn text_keywords_apply_deterministic_math_and_expand_line_boxes() {
    let html = r#"
        <div id="baseline" class="row"><span class="base">AA</span><span id="target-baseline" class="target">BB</span></div>
        <div id="super" class="row"><span class="base">AA</span><span id="target-super" class="target">BB</span></div>
        <div id="sub" class="row"><span class="base">AA</span><span id="target-sub" class="target">BB</span></div>
        <div id="middle" class="row"><span class="base">AA</span><span id="target-middle" class="target">BB</span></div>
        <div id="text-top" class="row"><span class="base">AA</span><span id="target-text-top" class="target">BB</span></div>
        <div id="text-bottom" class="row"><span class="base">AA</span><span id="target-text-bottom" class="target">BB</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; width: 220px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #baseline { top: 10px; }
        #super { top: 50px; }
        #sub { top: 90px; }
        #middle { top: 130px; }
        #text-top { top: 170px; }
        #text-bottom { top: 210px; }
        #target-baseline { vertical-align: baseline; }
        #target-super { vertical-align: super; }
        #target-sub { vertical-align: sub; }
        #target-middle { vertical-align: middle; }
        #target-text-top { vertical-align: text-top; }
        #target-text-bottom { vertical-align: text-bottom; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    for id in [
        "target-baseline",
        "target-super",
        "target-sub",
        "target-middle",
        "target-text-top",
        "target-text-bottom",
    ] {
        let target = first_text_run(&compilation, id);
        assert_eq!(target.text.trim(), "BB", "{id}");
        assert_eq!(target.lines.len(), 1, "{id}");
    }
    for (row_id, base_delta, target_delta, diff, height) in [
        ("baseline", 2.0, 2.0, 0.0, 16.0),
        ("super", 6.0, 2.0, -4.0, 20.0),
        ("sub", 2.0, 4.0, 2.0, 18.0),
        ("middle", 2.0, 6.5, 4.5, 20.5),
        ("text-top", 2.0, 4.0, 2.0, 18.0),
        ("text-bottom", 6.0, 2.0, -4.0, 20.0),
    ] {
        let row = layout_box(&compilation, row_id);
        let target = first_text_run(&compilation, &format!("target-{row_id}"));
        // Locate the base run inside this row by y proximity/order: rows are
        // disjoint, so use the base fragment paired with the target row box.
        let base_y = compilation
            .layout
            .iter()
            .filter_map(|(_, layout_box)| layout_box.text.as_ref())
            .filter(|run| run.text.trim() == "AA")
            .flat_map(|run| run.lines.iter())
            .map(|line| line.rect.y)
            .filter(|y| (*y - row.content.y - base_delta).abs() <= 0.05)
            .next()
            .unwrap_or_else(|| {
                let all: Vec<f32> = compilation
                    .layout
                    .iter()
                    .filter_map(|(_, layout_box)| layout_box.text.as_ref())
                    .filter(|run| run.text.trim() == "AA")
                    .flat_map(|run| run.lines.iter())
                    .map(|line| line.rect.y)
                    .collect();
                panic!(
                    "{row_id}: missing base AA at delta {base_delta} from row top {} (all AA lines: {all:?})",
                    row.content.y
                )
            });
        let target_y = target.lines[0].rect.y;
        approx(base_y - row.content.y, base_delta);
        approx(target_y - row.content.y, target_delta);
        approx(target_y - base_y, diff);
        approx(row.content.height, height);
    }
}

#[test]
fn offsets_accumulate_across_inline_ancestors_and_resolve_own_line_height() {
    let html = r#"
        <div id="nested" class="row">
            <span class="base">AA</span>
            <span id="outer-offset" class="offset4"><span id="inner-super" class="super">BB</span></span>
        </div>
        <div id="ancestor-keyword" class="row">
            <span class="base">AA</span>
            <span id="outer-super" class="super"><span id="inner-baseline" class="baseline">BB</span></span>
        </div>
        <div id="inner-keyword" class="row">
            <span class="base">AA</span>
            <span id="outer-super-2" class="super"><span id="inner-sub" class="sub">BB</span></span>
        </div>
        <div id="pct" class="row">
            <span class="base">AA</span>
            <span id="pct-outer" class="pct-outer"><span id="pct-inner" class="pct-inner">BB</span></span>
        </div>
        <div id="math" class="row20">
            <span class="base">AA</span>
            <span id="math-target" class="math">BB</span>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row, .row20 {
            position: absolute; left: 20px; width: 260px; white-space: nowrap;
            font-size: 10px; line-height: 16px;
        }
        .row20 { line-height: 20px; }
        #nested { top: 0px; }
        #ancestor-keyword { top: 40px; }
        #inner-keyword { top: 80px; }
        #pct { top: 120px; }
        #math { top: 170px; }
        .baseline { vertical-align: baseline; }
        .super { vertical-align: super; }
        .sub { vertical-align: sub; }
        .offset4 { vertical-align: 4px; }
        .pct-outer { line-height: 40px; vertical-align: 25%; }
        .pct-inner { line-height: 20px; vertical-align: 10%; }
        .math { vertical-align: calc(10% + 2px); }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let assert_row = |row_id: &str, target_id: &str, expected_diff: f32, expected_height: f32| {
        let row = layout_box(&compilation, row_id);
        let target = first_text_run(&compilation, target_id);
        let target_y = target.lines[0].rect.y;
        let base_y = compilation
            .layout
            .iter()
            .filter_map(|(_, layout_box)| layout_box.text.as_ref())
            .filter(|run| run.text.trim() == "AA")
            .flat_map(|run| run.lines.iter())
            .map(|line| line.rect.y)
            .find(|y| *y >= row.content.y - 0.05 && *y < row.content.y + expected_height + 0.05)
            .unwrap_or_else(|| panic!("{row_id}: missing baseline AA line"));
        approx(target_y - base_y, expected_diff);
        approx(row.content.height, expected_height);
    };

    assert_eq!(
        style(&compilation, "inner-baseline").vertical_align,
        VerticalAlign::Baseline
    );
    assert_eq!(
        style(&compilation, "inner-super").vertical_align,
        VerticalAlign::Super
    );
    assert_eq!(
        style(&compilation, "inner-sub").vertical_align,
        VerticalAlign::Sub
    );
    // 4px offset + 0.4em super of the 10px inner owner.
    assert_row("nested", "inner-super", -8.0, 24.0);
    // Nearest keyword (outer super) applies even though the inner span does
    // not inherit it and explicitly computes baseline.
    assert_row("ancestor-keyword", "inner-baseline", -4.0, 20.0);
    // Nearest non-baseline keyword (inner sub) wins over outer super.
    assert_row("inner-keyword", "inner-sub", 2.0, 18.0);
    // 25% of the outer 40px line-height + 10% of the inner 20px line-height.
    assert_row("pct", "pct-inner", -12.0, 32.0);
    // calc(10% + 2px) against the target's 20px computed line-height.
    assert_row("math", "math-target", -4.0, 24.0);
}

#[test]
fn math_and_signed_offset_layouts_match_resolved_pixels() {
    let declarations = [
        "0.5em",
        "1rem",
        "-25%",
        "min(10px, 20%)",
        "max(2px, 20%)",
        "clamp(2px, 20%, 4px)",
    ];
    for (index, declaration) in declarations.iter().enumerate() {
        let top = 10.0 + index as f32 * 40.0;
        let html = format!(
            r#"<div id="row" class="row" style="top:{top}px"><span class="base">AA</span><span id="target" class="target">BB</span></div>"#
        );
        let css = format!(
            r#"
            html, body {{ margin: 0; }}
            .row {{
                position: absolute; left: 20px; width: 220px;
                font-size: 10px; line-height: 20px; white-space: nowrap;
            }}
            .target {{ vertical-align: {declaration}; }}
            "#
        );
        let compilation = compile_html(&html, &css);
        assert!(
            compilation.diagnostics.is_empty(),
            "{declaration}: {:?}",
            compilation.diagnostics.as_slice()
        );
        let expected_offset = match *declaration {
            "0.5em" => 5.0,
            "1rem" => 16.0,
            "-25%" => -5.0,
            _ => 4.0,
        };
        let row = layout_box(&compilation, "row");
        let base = first_text_run(&compilation, "row");
        let target = first_text_run(&compilation, "target");
        let base_y = base.lines[0].rect.y;
        let target_y = target.lines[0].rect.y;
        approx(target_y - base_y, -expected_offset);
        if expected_offset > 0.0 {
            approx(row.content.height, 20.0 + expected_offset);
        } else {
            approx(row.content.height, 20.0 - expected_offset);
        }
    }
}

#[test]
fn line_height_expansion_advances_wrapped_and_hard_break_lines() {
    let html = r#"
        <div id="wrap" class="row"><span id="wrap-base">AA</span><span id="wrap-target" class="super">BB</span><span id="wrap-next">CC</span></div>
        <div id="br" class="row"><span id="br-base">AA</span><span id="br-target" class="sub">BB</span><br><span id="br-next">CC</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; width: 20px;
            font-size: 10px; line-height: 16px;
        }
        #wrap { top: 10px; }
        #br { top: 90px; width: 200px; }
        .super { vertical-align: super; }
        .sub { vertical-align: sub; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );

    let wrap = layout_box(&compilation, "wrap");
    let wrap_base = first_text_run(&compilation, "wrap-base");
    let wrap_target = first_text_run(&compilation, "wrap-target");
    let wrap_next = first_text_run(&compilation, "wrap-next");
    approx(wrap_base.lines[0].rect.y - wrap.content.y, 6.0);
    approx(wrap_target.lines[0].rect.y - wrap.content.y, 2.0);
    approx(wrap_next.lines[0].rect.y - wrap.content.y, 22.0);
    approx(wrap.content.height, 36.0);

    let br = layout_box(&compilation, "br");
    let br_base = first_text_run(&compilation, "br-base");
    let br_target = first_text_run(&compilation, "br-target");
    let br_next = first_text_run(&compilation, "br-next");
    approx(br_base.lines[0].rect.y - br.content.y, 2.0);
    approx(br_target.lines[0].rect.y - br.content.y, 4.0);
    approx(br_next.lines[0].rect.y - br.content.y, 20.0);
    approx(br.content.height, 34.0);
}

#[test]
fn top_and_bottom_align_short_inline_block_margin_boxes() {
    let html = r#"
        <div id="row" class="row">
            <span id="base">AA</span>
            <span id="ib-super" class="ib super"></span>
            <span id="ib-top" class="ib top"></span>
            <span id="ib-bottom" class="ib bottom"></span>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; top: 10px; width: 220px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        .ib { display: inline-block; width: 12px; height: 8px; }
        .super { vertical-align: super; }
        .top { vertical-align: top; }
        .bottom { vertical-align: bottom; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let row = layout_box(&compilation, "row");
    let base = first_text_run(&compilation, "base");
    let super_box = layout_box(&compilation, "ib-super");
    let top_box = layout_box(&compilation, "ib-top");
    let bottom_box = layout_box(&compilation, "ib-bottom");
    // Atomic boxes sit on the bottom of the 16px line box (top = line_top +
    // 8), so a 4px super shift leaves the 8px box inside the line box and no
    // expansion occurs. Top aligns to line_top; bottom aligns to
    // line_top + 16 - 8 = line_top + 8.
    approx(base.lines[0].rect.y - row.content.y, 2.0);
    approx(super_box.content.y - row.content.y, 4.0);
    approx(top_box.content.y - row.content.y, 0.0);
    approx(bottom_box.content.y - row.content.y, 8.0);
    approx(row.content.height, 16.0);
}

#[test]
fn vertical_align_preserves_horizontal_layout_with_indent_justify_decorations_and_shadows() {
    let markup = |target_style: &str| {
        format!(
            r#"
            <div id="box" style="position:absolute;left:20px;top:10px;width:55px;font-size:10px;line-height:20px;text-indent:10px;text-align:justify;">
                <span id="lead">aa bb</span> <span id="hl" style="text-decoration:underline;text-shadow:1px 2px #ff0000;{target_style}">cc</span> dd ee
            </div>
            "#
        )
    };
    let baseline = compile_html(&markup("vertical-align: baseline;"), "");
    let supered = compile_html(&markup("vertical-align: super;"), "");
    for compilation in [&baseline, &supered] {
        assert!(
            compilation.diagnostics.is_empty(),
            "{:?}",
            compilation.diagnostics.as_slice()
        );
    }
    let baseline_box = layout_box(&baseline, "box");
    let super_box = layout_box(&supered, "box");
    assert!(
        baseline_box.content.height > 20.0,
        "test text must soft-wrap: {:?}",
        baseline_box.content
    );
    for text in ["aa bb", "cc", "dd ee"] {
        let left = run_exact(&baseline, text);
        let right = run_exact(&supered, text);
        assert_eq!(left.lines.len(), right.lines.len(), "{text}");
        for (left_line, right_line) in left.lines.iter().zip(&right.lines) {
            assert_eq!(left_line.text, right_line.text, "{text}");
            approx(right_line.rect.x, left_line.rect.x);
            approx(right_line.rect.width, left_line.rect.width);
            approx(
                right_line.justify_extra_space,
                left_line.justify_extra_space,
            );
        }
    }
    let baseline_lead = run_exact(&baseline, "aa bb");
    let super_lead = run_exact(&supered, "aa bb");
    let baseline_hl = first_text_run(&baseline, "hl");
    let super_hl = first_text_run(&supered, "hl");
    assert!(
        baseline_lead.lines[0].justify_extra_space > 0.0,
        "expected justified non-final line: {:?}",
        baseline_lead.lines
    );
    approx(baseline_lead.lines[0].rect.x - baseline_box.content.x, 10.0);
    approx(super_lead.lines[0].rect.x - super_box.content.x, 10.0);
    // Super expands the first line above by 4px and shifts other content on
    // that line down together; the target glyph stays at its pre-expansion y.
    approx(
        super_lead.lines[0].rect.y - baseline_lead.lines[0].rect.y,
        4.0,
    );
    approx(super_hl.lines[0].rect.y, baseline_hl.lines[0].rect.y);
    approx(super_hl.lines[0].rect.y - super_lead.lines[0].rect.y, -4.0);
    approx(super_box.content.height, baseline_box.content.height + 4.0);

    let hl_style = style(&supered, "hl");
    assert_eq!(hl_style.vertical_align, VerticalAlign::Super);
    assert!(hl_style.text_decoration_line.underline);
    assert_eq!(hl_style.text_shadows.len(), 1);
    approx(hl_style.text_shadows[0].offset_x, 1.0);
    approx(hl_style.text_shadows[0].offset_y, 2.0);
    assert!(
        super_hl
            .decorations
            .iter()
            .any(|decoration| decoration.line.underline),
        "shifted target text run must keep propagated underline decoration: {:?}",
        super_hl.decorations
    );
}

#[test]
fn vertical_align_applies_in_preserved_whitespace_modes() {
    let html = r#"
        <div id="pre" class="mode" style="white-space: pre; top: 10px;"><span id="pre-base">AA</span>  <span id="pre-target" class="super">BB</span>  <span id="pre-tail">CC</span></div>
        <div id="preline" class="mode" style="white-space: pre-line; top: 80px;">AA<span id="preline-target" class="super">BB</span>
<span id="preline-next">CC</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .mode {
            position: absolute; left: 20px; width: 200px;
            font-size: 10px; line-height: 16px;
        }
        .super { vertical-align: super; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    let pre = layout_box(&compilation, "pre");
    let pre_base = first_text_run(&compilation, "pre-base");
    let pre_target = first_text_run(&compilation, "pre-target");
    let pre_tail = first_text_run(&compilation, "pre-tail");
    approx(pre_base.lines[0].rect.y - pre.content.y, 6.0);
    approx(pre_target.lines[0].rect.y - pre.content.y, 2.0);
    approx(pre_tail.lines[0].rect.y - pre.content.y, 6.0);
    approx(
        pre_target.lines[0].rect.x - pre_base.lines[0].rect.x,
        20.0,
    );
    approx(pre_tail.lines[0].rect.x - pre_target.lines[0].rect.x, 20.0);
    approx(pre.content.height, 20.0);

    let preline = layout_box(&compilation, "preline");
    let preline_target = first_text_run(&compilation, "preline-target");
    let preline_next = first_text_run(&compilation, "preline-next");
    approx(preline_target.lines[0].rect.y - preline.content.y, 2.0);
    approx(preline_next.lines[0].rect.y - preline.content.y, 22.0);
    approx(preline.content.height, 36.0);
}

#[test]
fn vertical_align_forced_states_override_non_inherited_style() {
    let html = r#"
        <div id="row" class="row"><span id="base">AA</span><span id="target">BB</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; top: 10px; width: 220px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #target { vertical-align: baseline; }
        #target:hover { vertical-align: super; }
        #target:focus { vertical-align: middle; }
    "#;
    let default = compile_html(html, css);
    assert_eq!(
        style(&default, "target").vertical_align,
        VerticalAlign::Baseline
    );
    let default_row = layout_box(&default, "row");
    let default_base = first_text_run(&default, "base");
    let default_target = first_text_run(&default, "target");
    approx(default_base.lines[0].rect.y - default_row.content.y, 2.0);
    approx(default_target.lines[0].rect.y - default_row.content.y, 2.0);
    approx(default_row.content.height, 16.0);

    let mut hover = ForcedStates::new();
    hover.insert_state("target", InteractionState::Hover);
    let hovered = compile_html_states(html, css, &hover);
    assert_eq!(
        style(&hovered, "target").vertical_align,
        VerticalAlign::Super
    );
    let hover_row = layout_box(&hovered, "row");
    let hover_base = first_text_run(&hovered, "base");
    let hover_target = first_text_run(&hovered, "target");
    approx(hover_base.lines[0].rect.y - hover_row.content.y, 6.0);
    approx(hover_target.lines[0].rect.y - hover_row.content.y, 2.0);
    approx(hover_row.content.height, 20.0);

    let mut focus = ForcedStates::new();
    focus.insert_state("target", InteractionState::Focus);
    let focused = compile_html_states(html, css, &focus);
    assert_eq!(
        style(&focused, "target").vertical_align,
        VerticalAlign::Middle
    );
    let focus_row = layout_box(&focused, "row");
    let focus_base = first_text_run(&focused, "base");
    let focus_target = first_text_run(&focused, "target");
    approx(focus_base.lines[0].rect.y - focus_row.content.y, 2.0);
    approx(focus_target.lines[0].rect.y - focus_row.content.y, 6.5);
    approx(focus_row.content.height, 20.5);
}

#[test]
fn vertical_align_expands_intrinsic_flex_grid_and_inline_block_heights() {
    let html = r#"
        <div id="flex-super" class="flex"><div id="flex-item"><span class="super">aa</span></div></div>
        <div id="flex-base" class="flex"><div id="flex-item-base"><span class="baseline">aa</span></div></div>
        <div id="grid-super" class="grid"><div id="grid-item"><span class="super">aa</span></div></div>
        <div id="ib-host" class="host"><div id="ib-inline"><span class="super">aa</span></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .flex { display: flex; width: 200px; font-size: 10px; line-height: 20px; }
        .grid {
            display: grid; grid-template-columns: auto; width: 200px;
            font-size: 10px; line-height: 20px;
        }
        .host { width: 200px; font-size: 10px; line-height: 20px; }
        #ib-inline { display: inline-block; width: 50px; }
        .super { vertical-align: super; }
        .baseline { vertical-align: baseline; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    approx(layout_box(&compilation, "flex-base").content.height, 20.0);
    approx(
        layout_box(&compilation, "flex-item-base").content.height,
        20.0,
    );
    approx(layout_box(&compilation, "flex-super").content.height, 24.0);
    approx(layout_box(&compilation, "flex-item").content.height, 24.0);
    approx(layout_box(&compilation, "grid-super").content.height, 24.0);
    approx(layout_box(&compilation, "grid-item").content.height, 24.0);
    approx(layout_box(&compilation, "ib-host").content.height, 24.0);
    approx(layout_box(&compilation, "ib-inline").content.height, 24.0);
    let flex_item_box = layout_box(&compilation, "flex-item");
    let flex_span_run = first_text_run(&compilation, "flex-item");
    approx(
        flex_span_run.lines[0].rect.y - flex_item_box.content.y,
        4.0,
    );
    let grid_item_box = layout_box(&compilation, "grid-item");
    let grid_span_run = first_text_run(&compilation, "grid-item");
    approx(
        grid_span_run.lines[0].rect.y - grid_item_box.content.y,
        4.0,
    );
}

#[test]
fn vertical_align_offsets_are_bounded_and_finite() {
    let html = r#"
        <div id="huge" class="row"><span id="huge-base">AA</span><span id="huge-target" class="huge">BB</span></div>
        <div id="negative" class="row"><span id="negative-base">AA</span><span id="negative-target" class="negative">BB</span></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .row {
            position: absolute; left: 20px; width: 220px;
            font-size: 10px; line-height: 16px; white-space: nowrap;
        }
        #huge { top: 10px; }
        #negative { top: 1600000px; }
        .huge { vertical-align: 999999999px; }
        .negative { vertical-align: -999999999px; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    for (row_id, base_id, target_id, expected_sign) in [
        ("huge", "huge-base", "huge-target", -1.0f32),
        ("negative", "negative-base", "negative-target", 1.0f32),
    ] {
        let row = layout_box(&compilation, row_id);
        let base = first_text_run(&compilation, base_id);
        let target = first_text_run(&compilation, target_id);
        let row_y = row.content.y;
        let base_y = base.lines[0].rect.y;
        let target_y = target.lines[0].rect.y;
        assert!(row_y.is_finite() && base_y.is_finite() && target_y.is_finite());
        assert!(row.content.height.is_finite() && row.content.height >= 1_000_000.0);
        assert!(row.content.height <= 1_000_100.0, "{}", row.content.height);
        let diff = target_y - base_y;
        assert!(diff.is_finite());
        assert!(
            (diff - expected_sign * 1_000_000.0).abs() <= 10.0,
            "{row_id}: expected bounded diff {}, got {diff}",
            expected_sign * 1_000_000.0
        );
        let target_lines = &target.lines;
        assert_eq!(target_lines.len(), 1);
        assert!(target.lines[0].rect.width.is_finite() && target.lines[0].rect.width > 0.0);
    }
}
