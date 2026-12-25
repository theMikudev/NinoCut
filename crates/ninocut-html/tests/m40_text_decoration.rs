//! M40 CSS text-decoration v1: parsing, cascade, currentColor, shorthand
//! resets, diagnostics/fallback, non-inheritance, and visual propagation to
//! descendant text without affecting layout geometry.

use ninocut_html::{
    compile, BoxId, Compilation, CompileOptions, DiagnosticCode, Display, LayoutBox, NodeId,
    Size, TextDecorationLine, TextDecorationStyle, TextDecorationThickness, TextUnderlineOffset,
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

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn style<'a>(compilation: &'a Compilation, id: &str) -> &'a ninocut_html::ComputedStyle {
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

fn first_text_run_from(
    compilation: &Compilation,
    box_id: BoxId,
) -> Option<&ninocut_html::TextRun> {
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

fn first_text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a ninocut_html::TextRun {
    first_text_run_from(compilation, box_id(compilation, id))
        .unwrap_or_else(|| panic!("missing text run html:{id}"))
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

#[test]
fn text_decoration_parses_longhands_shorthand_defaults_current_color_and_calc() {
    let html = r#"
        <div id="long">a</div>
        <div id="shorthand">a</div>
        <div id="order">a</div>
        <div id="reset">a</div>
        <div id="none">a</div>
        <div id="default">a</div>
        <div id="current">a</div>
        <div id="current-before">a</div>
        <div id="calc">a</div>
        <div id="percent">a</div>
        <div id="em">a</div>
        <div id="zero">a</div>
        <div id="parent"><div id="child">a</div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #long {
            color: rgb(255, 0, 0);
            text-decoration-line: underline overline line-through;
            text-decoration-color: rgb(0, 255, 0);
            text-decoration-style: solid;
            text-decoration-thickness: 4px;
            text-underline-offset: 5px;
        }
        #shorthand {
            text-decoration: 3px underline solid rgb(1, 2, 3);
            text-underline-offset: -2px;
        }
        #order { text-decoration: rgb(0, 0, 255) overline auto; }
        #reset {
            color: rgb(12, 34, 56);
            text-decoration-line: overline;
            text-decoration-style: solid;
            text-decoration-color: red;
            text-decoration-thickness: 7px;
            text-underline-offset: 9px;
            text-decoration: underline;
        }
        #none {
            text-decoration: underline solid red 4px;
            text-decoration: none;
        }
        #default {
            color: rgb(10, 20, 30);
            text-decoration-line: underline;
        }
        #current {
            color: rgb(5, 6, 7);
            text-decoration-color: currentColor;
            text-decoration-line: line-through;
        }
        #current-before {
            text-decoration-color: currentColor;
            color: rgb(7, 8, 9);
            text-decoration-line: line-through;
        }
        #calc {
            font-size: 10px;
            text-decoration: underline 3px #ff0000;
            text-decoration-thickness: calc(1px + 0.5em);
            text-underline-offset: calc(12px - 1em);
        }
        #percent {
            font-size: 20px;
            text-decoration: underline;
            text-decoration-thickness: 10%;
            text-underline-offset: -25%;
        }
        #em {
            font-size: 10px;
            text-decoration: underline;
            text-decoration-thickness: 0.2em;
            text-underline-offset: -1em;
        }
        #zero { text-decoration: underline 0px red; }
        #parent {
            color: rgb(5, 6, 7);
            text-decoration: underline overline line-through solid rgb(1, 2, 3) 6px;
            text-underline-offset: 8px;
        }
        #child { color: rgb(9, 9, 9); }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "valid text-decoration declarations must not diagnose: {:?}",
        compilation.diagnostics.as_slice()
    );

    let long = style(&compilation, "long");
    assert_eq!(
        long.text_decoration_line,
        TextDecorationLine::UNDERLINE
            .union(TextDecorationLine::OVERLINE)
            .union(TextDecorationLine::LINE_THROUGH)
    );
    assert_eq!(long.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(long.text_decoration_color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(long.text_decoration_thickness, TextDecorationThickness::Px(4.0));
    assert_eq!(long.text_underline_offset, TextUnderlineOffset::Px(5.0));

    let shorthand = style(&compilation, "shorthand");
    assert_eq!(shorthand.text_decoration_line, TextDecorationLine::UNDERLINE);
    assert_eq!(shorthand.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(shorthand.text_decoration_color.to_srgba8(), [1, 2, 3, 255]);
    assert_eq!(shorthand.text_decoration_thickness, TextDecorationThickness::Px(3.0));
    assert_eq!(shorthand.text_underline_offset, TextUnderlineOffset::Px(-2.0));

    let order = style(&compilation, "order");
    assert_eq!(order.text_decoration_line, TextDecorationLine::OVERLINE);
    assert_eq!(order.text_decoration_color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(order.text_decoration_thickness, TextDecorationThickness::Auto);
    assert_eq!(order.text_underline_offset, TextUnderlineOffset::Auto);

    let reset = style(&compilation, "reset");
    assert_eq!(reset.text_decoration_line, TextDecorationLine::UNDERLINE);
    assert_eq!(reset.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(reset.text_decoration_color.to_srgba8(), [12, 34, 56, 255]);
    assert_eq!(reset.text_decoration_thickness, TextDecorationThickness::Auto);
    assert_eq!(reset.text_underline_offset, TextUnderlineOffset::Px(9.0));

    let none = style(&compilation, "none");
    assert!(none.text_decoration_line.is_none());
    assert_eq!(none.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(none.text_decoration_thickness, TextDecorationThickness::Auto);
    assert_eq!(none.text_underline_offset, TextUnderlineOffset::Auto);

    let default = style(&compilation, "default");
    assert_eq!(default.text_decoration_line, TextDecorationLine::UNDERLINE);
    assert_eq!(default.text_decoration_color.to_srgba8(), [10, 20, 30, 255]);
    assert_eq!(default.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(default.text_decoration_thickness, TextDecorationThickness::Auto);
    assert_eq!(default.text_underline_offset, TextUnderlineOffset::Auto);

    let current = style(&compilation, "current");
    assert_eq!(current.text_decoration_color.to_srgba8(), [5, 6, 7, 255]);
    let current_before = style(&compilation, "current-before");
    assert_eq!(current_before.text_decoration_color.to_srgba8(), [7, 8, 9, 255]);

    let calc = style(&compilation, "calc");
    assert_eq!(calc.text_decoration_thickness, TextDecorationThickness::Px(6.0));
    assert_eq!(calc.text_underline_offset, TextUnderlineOffset::Px(2.0));

    let percent = style(&compilation, "percent");
    assert_eq!(percent.text_decoration_thickness, TextDecorationThickness::Px(2.0));
    assert_eq!(percent.text_underline_offset, TextUnderlineOffset::Px(-5.0));

    let em = style(&compilation, "em");
    assert_eq!(em.text_decoration_thickness, TextDecorationThickness::Px(2.0));
    assert_eq!(em.text_underline_offset, TextUnderlineOffset::Px(-10.0));

    let zero = style(&compilation, "zero");
    assert_eq!(zero.text_decoration_thickness, TextDecorationThickness::Px(0.0));

    let child = style(&compilation, "child");
    assert!(child.text_decoration_line.is_none());
    assert_eq!(child.text_decoration_style, TextDecorationStyle::Solid);
    assert_eq!(child.text_decoration_thickness, TextDecorationThickness::Auto);
    assert_eq!(child.text_underline_offset, TextUnderlineOffset::Auto);
    // Initial currentColor resolves against the child's own final color, not
    // the parent's decoration color.
    assert_eq!(child.text_decoration_color.to_srgba8(), [9, 9, 9, 255]);
}

#[test]
fn text_decoration_diagnostics_and_fallbacks_are_typed() {
    let html = r#"
        <div id="negative-thickness">a</div>
        <div id="calc-negative">a</div>
        <div id="from-font">a</div>
        <div id="dashed">a</div>
        <div id="dotted">a</div>
        <div id="double">a</div>
        <div id="wavy">a</div>
        <div id="dup-line">a</div>
        <div id="none-plus">a</div>
        <div id="blink">a</div>
        <div id="bad-shorthand-dup">a</div>
        <div id="bad-shorthand-style">a</div>
        <div id="bad-shorthand-from-font">a</div>
        <div id="bad-shorthand-none">a</div>
        <div id="bad-shorthand-thickness">a</div>
        <div id="bad-offset-syntax">a</div>
        <div id="bad-offset-unit">a</div>
        <div id="bad-color">a</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #negative-thickness { text-decoration-thickness: 3px; text-decoration-thickness: -1px; }
        #calc-negative { text-decoration-thickness: calc(1px - 2px); }
        #from-font { text-decoration-thickness: 2px; text-decoration-thickness: from-font; }
        #dashed { text-decoration-style: solid; text-decoration-style: dashed; }
        #dotted { text-decoration-style: dotted; }
        #double { text-decoration-style: double; }
        #wavy { text-decoration-style: wavy; }
        #dup-line { text-decoration-line: underline; text-decoration-line: underline underline; }
        #none-plus { text-decoration-line: underline; text-decoration-line: none overline; }
        #blink { text-decoration-line: underline; text-decoration-line: blink; }
        #bad-shorthand-dup {
            text-decoration: underline solid red 3px;
            text-decoration: 2px 4px red;
        }
        #bad-shorthand-style {
            text-decoration: underline solid red 3px;
            text-decoration: dashed;
        }
        #bad-shorthand-from-font {
            text-decoration: underline solid red 3px;
            text-decoration: underline from-font;
        }
        #bad-shorthand-none {
            text-decoration: underline solid red 3px;
            text-decoration: none underline;
        }
        #bad-shorthand-thickness {
            text-decoration: underline solid red 3px;
            text-decoration: underline -2px;
        }
        #bad-offset-syntax { text-underline-offset: 2px; text-underline-offset: 1px 2px; }
        #bad-offset-unit { text-underline-offset: 2px; text-underline-offset: 1ch; }
        #bad-color { text-decoration-color: 12px; }
    "#;
    let compilation = compile_html(html, css);

    let has = |code: DiagnosticCode| compilation.diagnostics.contains_code(code);
    assert!(has(DiagnosticCode::InvalidValue), "{:?}", compilation.diagnostics.as_slice());
    assert!(has(DiagnosticCode::UnsupportedValue), "{:?}", compilation.diagnostics.as_slice());
    assert!(!has(DiagnosticCode::UnsupportedProperty));

    let negative = style(&compilation, "negative-thickness");
    assert_eq!(negative.text_decoration_thickness, TextDecorationThickness::Px(3.0));
    let calc_negative = style(&compilation, "calc-negative");
    assert_eq!(calc_negative.text_decoration_thickness, TextDecorationThickness::Auto);
    let from_font = style(&compilation, "from-font");
    assert_eq!(from_font.text_decoration_thickness, TextDecorationThickness::Px(2.0));
    for id in ["dashed", "dotted", "double", "wavy"] {
        assert_eq!(style(&compilation, id).text_decoration_style, TextDecorationStyle::Solid);
    }
    assert_eq!(
        style(&compilation, "dup-line").text_decoration_line,
        TextDecorationLine::UNDERLINE
    );
    assert_eq!(
        style(&compilation, "none-plus").text_decoration_line,
        TextDecorationLine::UNDERLINE
    );
    assert_eq!(
        style(&compilation, "blink").text_decoration_line,
        TextDecorationLine::UNDERLINE
    );
    for id in [
        "bad-shorthand-dup",
        "bad-shorthand-style",
        "bad-shorthand-from-font",
        "bad-shorthand-none",
        "bad-shorthand-thickness",
    ] {
        let fallback = style(&compilation, id);
        assert_eq!(fallback.text_decoration_line, TextDecorationLine::UNDERLINE, "{id}");
        assert_eq!(fallback.text_decoration_style, TextDecorationStyle::Solid, "{id}");
        assert_eq!(fallback.text_decoration_color.to_srgba8(), [255, 0, 0, 255], "{id}");
        assert_eq!(
            fallback.text_decoration_thickness,
            TextDecorationThickness::Px(3.0),
            "{id}"
        );
    }
    assert_eq!(
        style(&compilation, "bad-offset-syntax").text_underline_offset,
        TextUnderlineOffset::Px(2.0)
    );
    assert_eq!(
        style(&compilation, "bad-offset-unit").text_underline_offset,
        TextUnderlineOffset::Px(2.0)
    );
    let bad_color = style(&compilation, "bad-color");
    assert_eq!(bad_color.text_decoration_color.to_srgba8(), [0, 0, 0, 255]);

    let invalid_selector = |selector: &str| {
        compilation
            .diagnostics
            .iter()
            .any(|d| d.selector.as_deref() == Some(selector) && d.code == DiagnosticCode::InvalidValue)
    };
    assert!(invalid_selector("#negative-thickness"));
    assert!(invalid_selector("#calc-negative"));
    assert!(invalid_selector("#dup-line"));
    assert!(invalid_selector("#bad-shorthand-dup"));

    let unsupported_selector = |selector: &str| {
        compilation.diagnostics.iter().any(|d| {
            d.selector.as_deref() == Some(selector) && d.code == DiagnosticCode::UnsupportedValue
        })
    };
    for selector in [
        "#from-font",
        "#dashed",
        "#dotted",
        "#double",
        "#wavy",
        "#blink",
        "#bad-shorthand-style",
        "#bad-shorthand-from-font",
        "#bad-offset-unit",
        "#bad-color",
    ] {
        assert!(unsupported_selector(selector), "missing unsupported diagnostic for {selector}");
    }
    for diagnostic in compilation.diagnostics.iter() {
        assert!(diagnostic.location.is_some(), "diagnostic missing source location: {diagnostic:?}");
        assert!(!diagnostic.message.trim().is_empty());
    }
}

#[test]
fn text_decoration_propagates_to_inline_and_block_descendants_without_inheritance() {
    let html = r#"
        <div id="parent">
            <span id="child">aa<em id="deep">bb</em></span>
            <span id="own">cc</span>
            <span id="none">dd</span>
            <div id="block">ee</div>
            <span id="ib" style="display:inline-block;text-decoration:line-through #0000ff 2px">ff</span>
            <span id="abs" style="position:absolute;text-decoration:overline #00ff00 2px">gg</span>
        </div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent {
            text-decoration: underline #ff0000 3px;
            text-underline-offset: 4px;
        }
        #own { text-decoration: overline #00ff00 2px; }
        #none { text-decoration: none; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "valid propagation must not diagnose: {:?}",
        compilation.diagnostics.as_slice()
    );

    let parent_style = style(&compilation, "parent");
    assert_eq!(parent_style.text_decoration_line, TextDecorationLine::UNDERLINE);
    assert_eq!(parent_style.text_decoration_color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(parent_style.text_decoration_thickness, TextDecorationThickness::Px(3.0));
    assert_eq!(parent_style.text_underline_offset, TextUnderlineOffset::Px(4.0));

    for id in ["child", "deep", "own", "none", "block", "ib", "abs"] {
        let child_style = style(&compilation, id);
        assert_ne!(
            child_style.text_decoration_line,
            parent_style.text_decoration_line,
            "{id} must not inherit text-decoration-line"
        );
    }
    assert_eq!(style(&compilation, "child").text_underline_offset, TextUnderlineOffset::Auto);
    assert_eq!(style(&compilation, "own").text_underline_offset, TextUnderlineOffset::Auto);
    assert_eq!(style(&compilation, "ib").text_decoration_line, TextDecorationLine::LINE_THROUGH);
    assert_eq!(style(&compilation, "abs").text_decoration_line, TextDecorationLine::OVERLINE);

    let child_run = first_text_run(&compilation, "child");
    assert_eq!(child_run.decorations.len(), 1);
    assert_eq!(child_run.decorations[0].line, TextDecorationLine::UNDERLINE);
    assert_eq!(child_run.decorations[0].color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(child_run.decorations[0].thickness, TextDecorationThickness::Px(3.0));
    assert_eq!(child_run.decorations[0].underline_offset, TextUnderlineOffset::Px(4.0));

    let deep_run = first_text_run(&compilation, "deep");
    assert_eq!(deep_run.decorations.len(), 1);
    assert_eq!(deep_run.decorations[0].line, TextDecorationLine::UNDERLINE);

    let own_run = first_text_run(&compilation, "own");
    assert_eq!(own_run.decorations.len(), 2);
    assert_eq!(own_run.decorations[0].line, TextDecorationLine::UNDERLINE);
    assert_eq!(own_run.decorations[0].color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(own_run.decorations[0].underline_offset, TextUnderlineOffset::Px(4.0));
    assert_eq!(own_run.decorations[1].line, TextDecorationLine::OVERLINE);
    assert_eq!(own_run.decorations[1].color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(own_run.decorations[1].thickness, TextDecorationThickness::Px(2.0));

    let none_run = first_text_run(&compilation, "none");
    assert_eq!(none_run.decorations.len(), 1);
    assert_eq!(none_run.decorations[0].line, TextDecorationLine::UNDERLINE);

    let block_run = first_text_run(&compilation, "block");
    assert_eq!(block_run.decorations.len(), 1);
    assert_eq!(block_run.decorations[0].line, TextDecorationLine::UNDERLINE);

    let ib_run = first_text_run(&compilation, "ib");
    assert_eq!(ib_run.decorations.len(), 1);
    assert_eq!(ib_run.decorations[0].line, TextDecorationLine::LINE_THROUGH);
    assert_eq!(ib_run.decorations[0].color.to_srgba8(), [0, 0, 255, 255]);

    let abs_run = first_text_run(&compilation, "abs");
    assert_eq!(abs_run.decorations.len(), 1);
    assert_eq!(abs_run.decorations[0].line, TextDecorationLine::OVERLINE);
    assert_eq!(abs_run.decorations[0].color.to_srgba8(), [0, 255, 0, 255]);
}

#[test]
fn text_decoration_propagation_is_capped_with_layout_fallback() {
    let mut html = String::new();
    for index in 0..20 {
        html.push_str(&format!(r#"<span id="n{index}">"#));
    }
    html.push_str("leaf");
    for _ in 0..20 {
        html.push_str("</span>");
    }
    let css = format!(
        "html, body {{ margin: 0; }} {}",
        (0..20)
            .map(|index| format!("#n{index} {{ text-decoration: underline #ff0000 2px; }}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let compilation = compile_html(&html, &css);
    let run = first_text_run(&compilation, "n19");
    assert_eq!(run.decorations.len(), 16);
    assert!(run.decorations.iter().all(|decoration| decoration.line == TextDecorationLine::UNDERLINE));
    let warning = compilation
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == DiagnosticCode::LayoutFallback)
        .expect("propagation cap must emit layout_fallback");
    assert!(warning.message.contains("text-decoration"), "{warning:?}");
    assert!(warning.message.contains("16"), "{warning:?}");
}

#[test]
fn text_decoration_does_not_affect_layout_geometry() {
    let html = r#"
        <div id="plain" class="base">Hello wrapped text</div>
        <div id="decorated" class="base">Hello wrapped text</div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        .base {
            position: absolute;
            left: 10px;
            top: 10px;
            width: 60px;
            padding: 4px;
            border: 2px solid #ffffff;
            font-size: 16px;
            line-height: 20px;
        }
        #decorated {
            text-decoration: underline overline line-through 7px #ff0000;
            text-underline-offset: 12px;
        }
    "#;
    let compilation = compile_html(html, css);
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics.as_slice());
    let plain = layout_box(&compilation, "plain");
    let decorated = layout_box(&compilation, "decorated");
    approx(decorated.content.x, plain.content.x);
    approx(decorated.content.y, plain.content.y);
    approx(decorated.content.width, plain.content.width);
    approx(decorated.content.height, plain.content.height);
    assert_eq!(decorated.padding, plain.padding);
    assert_eq!(decorated.border, plain.border);
    assert_eq!(decorated.margin, plain.margin);
    assert_eq!(decorated.fragments, plain.fragments);

    let plain_runs: Vec<_> = compilation
        .layout
        .iter()
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect();
    let decorated_runs: Vec<_> = compilation
        .layout
        .iter()
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .collect();
    assert_eq!(plain_runs.len(), decorated_runs.len());
    for (plain_run, decorated_run) in plain_runs.iter().zip(decorated_runs.iter()) {
        assert_eq!(plain_run.text, decorated_run.text);
        assert_eq!(plain_run.style, decorated_run.style);
        assert_eq!(plain_run.lines, decorated_run.lines);
        assert!(plain_run.decorations.is_empty());
    }
    let decorated_run = first_text_run(&compilation, "decorated");
    assert!(decorated_run.lines.len() >= 2, "test text should wrap: {:?}", decorated_run.lines);
    assert_eq!(decorated_run.decorations.len(), 1);
    let decorated_plain_run = first_text_run(&compilation, "plain");
    assert!(decorated_plain_run.decorations.is_empty());
    assert!(matches!(style(&compilation, "plain").display, Display::Block));
}
