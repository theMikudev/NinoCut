//! Regression tests for deterministic CSS selector and var() resource limits.

use ninocut_html::{
    compile, Compilation, CompileOptions, DiagnosticCode, NodeId, Severity, Size,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn nested_divs(depth: usize) -> String {
    let mut html = String::new();
    for index in 0..depth {
        let id = if index + 1 == depth {
            format!(" id=\"deepest\"")
        } else {
            String::new()
        };
        html.push_str(&format!("<div class=\"n\"{id}>"));
    }
    for _ in 0..depth {
        html.push_str("</div>");
    }
    html
}

#[test]
fn pathological_descendant_selector_is_bounded_and_diagnosed() {
    let depth = 60;
    let html = nested_divs(depth);
    let pathological = format!("#missing{}", " *".repeat(24));
    let css = format!(
        "{pathological} {{ color: rgb(255, 0, 0) }}\n#deepest {{ color: rgb(0, 0, 255) }}"
    );
    let compilation = compile(&html, &[&css], &options()).expect("compile");
    let deepest = compilation
        .style(element(&compilation, "deepest"))
        .expect("deepest style");
    assert_eq!(deepest.color.to_srgba8(), [0, 0, 255, 255]);
    let diagnostic = compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .find(|diagnostic| diagnostic.message.contains("matching exceeded"))
        .expect("matching budget diagnostic");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert_eq!(diagnostic.selector.as_deref(), Some(pathological.as_str()));
    assert_eq!(diagnostic.stylesheet, Some(0));
    assert!(diagnostic.location.is_some());
    assert!(diagnostic.message.contains("2048"), "{}", diagnostic.message);
    assert!(diagnostic.element.is_some());
}

#[test]
fn selector_complexity_caps_skip_rules_with_diagnostics() {
    let too_many_parts = format!("{} span", "div ".repeat(64));
    let css = format!(
        "#target {{ color: rgb(0, 0, 255) }}\n{too_many_parts} {{ color: rgb(255, 0, 0) }}"
    );
    let compilation =
        compile("<div id=\"target\"></div>", &[&css], &options()).expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "target"))
            .expect("style")
            .color
            .to_srgba8(),
        [0, 0, 255, 255]
    );
    assert!(compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .any(|diagnostic| diagnostic.message.contains("parts")
            && diagnostic.message.contains("limit")));

    let too_long = format!("#target,{}", ".missing,".repeat(600));
    let css = format!(
        "#target {{ color: rgb(0, 0, 255) }}\n{too_long} {{ color: rgb(255, 0, 0) }}"
    );
    let compilation =
        compile("<div id=\"target\"></div>", &[&css], &options()).expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "target"))
            .expect("style")
            .color
            .to_srgba8(),
        [0, 0, 255, 255]
    );
    assert!(compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .any(|diagnostic| diagnostic.message.contains("bytes")
            && diagnostic.message.contains("limit")));
}

#[test]
fn normal_combinator_selectors_still_match() {
    let html = r#"<div id="outer" class="wrap"><div class="mid"><div id="leaf" class="leaf"><p id="item" class="item"></p></div></div></div>"#;
    let css = r#"
        .wrap .mid .leaf { color: rgb(10, 20, 30); }
        #outer > .mid > .leaf > p.item:first-child { background-color: rgb(40, 50, 60); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "leaf"))
            .expect("leaf")
            .color
            .to_srgba8(),
        [10, 20, 30, 255]
    );
    assert_eq!(
        compilation
            .style(element(&compilation, "item"))
            .expect("item")
            .background_color
            .to_srgba8(),
        [40, 50, 60, 255]
    );
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::InvalidSelector));
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::ComplexityLimit));
}

#[test]
fn deep_child_selector_matches_without_recursion() {
    let depth = 60;
    let html = nested_divs(depth);
    let selector = vec!["div"; depth].join(" > ");
    let css = format!(
        "#deepest {{ color: rgb(0, 0, 255) }}\n{selector} {{ background-color: rgb(10, 20, 30) }}"
    );
    let compilation = compile(&html, &[&css], &options()).expect("compile");
    let style = compilation
        .style(element(&compilation, "deepest"))
        .expect("deepest style");
    assert_eq!(style.color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(style.background_color.to_srgba8(), [10, 20, 30, 255]);
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::ComplexityLimit));
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::InvalidSelector));
}

#[test]
fn descendant_selector_finds_near_match_on_deep_document_within_budget() {
    let depth = 2200;
    let mut html = String::new();
    for index in 0..depth {
        let attrs = if index + 1 == depth {
            " id=\"deepest\""
        } else if index + 2 == depth {
            " class=\"parent\""
        } else {
            ""
        };
        html.push_str(&format!("<div{attrs}>"));
    }
    html.push_str(&"</div>".repeat(depth));
    let css = r#"
        .parent #deepest { background-color: rgb(10, 20, 30); }
        #deepest { color: rgb(0, 0, 255); }
    "#;
    let compilation = compile(&html, &[css], &options()).expect("compile");
    let style = compilation
        .style(element(&compilation, "deepest"))
        .expect("deepest style");
    assert_eq!(style.color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(style.background_color.to_srgba8(), [10, 20, 30, 255]);
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::ComplexityLimit));
}

#[test]
fn pathological_sibling_selector_is_bounded_and_diagnosed() {
    let mut siblings = String::from("<div id=\"first\" class=\"s\"></div>");
    siblings.push_str(&"<div class=\"s\"></div>".repeat(59));
    let html = format!("<div id=\"container\">{siblings}</div>");
    let pathological = format!("#missing{}", " ~ *".repeat(24));
    let css = format!(
        "{pathological} {{ color: rgb(255, 0, 0) }}\n.s {{ color: rgb(0, 0, 255) }}"
    );
    let compilation = compile(&html, &[&css], &options()).expect("compile");
    let diagnostic = compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .find(|diagnostic| diagnostic.message.contains("matching exceeded"))
        .expect("matching budget diagnostic");
    assert_eq!(diagnostic.selector.as_deref(), Some(pathological.as_str()));
    assert_eq!(
        compilation
            .style(element(&compilation, "first"))
            .expect("first sibling style")
            .color
            .to_srgba8(),
        [0, 0, 255, 255]
    );
}

#[test]
fn exponential_var_fanout_is_bounded_and_falls_back() {
    let mut css = String::from(":root { --v0: 1px; ");
    for level in 1..=15 {
        css.push_str(&format!(
            "--v{level}: var(--v{previous}) var(--v{previous}); ",
            previous = level - 1
        ));
    }
    css.push_str("} #target { width: 42px; width: var(--v15); color: rgb(1, 2, 3); }");
    let compilation = compile(
        "<div id=\"target\"></div>",
        &[&css],
        &options(),
    )
    .expect("compile");
    let style = compilation
        .style(element(&compilation, "target"))
        .expect("style");
    assert_eq!(style.width.resolve(1.0), Some(42.0));
    assert_eq!(style.color.to_srgba8(), [1, 2, 3, 255]);
    let diagnostic = compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .find(|diagnostic| {
            diagnostic
                .message
                .contains("custom property substitution exceeded")
        })
        .expect("var complexity diagnostic");
    assert_eq!(diagnostic.selector.as_deref(), Some("#target"));
    assert_eq!(diagnostic.stylesheet, Some(0));
    assert!(diagnostic.location.is_some());
    assert!(diagnostic.element.is_some());
}

#[test]
fn recursive_var_cycle_and_deep_var_chain_are_bounded() {
    let mut css = String::from(":root { --v0: 1px; ");
    for level in 1..=20 {
        css.push_str(&format!(
            "--v{level}: var(--v{previous}); ",
            previous = level - 1
        ));
    }
    css.push_str("--cycle: var(--cycle); } #target { width: 42px; width: var(--v20); height: 24px; height: var(--cycle); }");
    let compilation = compile(
        "<div id=\"target\"></div>",
        &[&css],
        &options(),
    )
    .expect("compile");
    let style = compilation
        .style(element(&compilation, "target"))
        .expect("target style");
    assert_eq!(style.width.resolve(1.0), Some(42.0));
    assert_eq!(style.height.resolve(1.0), Some(24.0));
    let depth_messages: Vec<&str> = compilation
        .diagnostics
        .with_code(DiagnosticCode::ComplexityLimit)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(depth_messages.len(), 2, "{depth_messages:?}");
    assert!(depth_messages
        .iter()
        .all(|message| message.contains("levels")));
}

#[test]
fn normal_variables_fallback_and_current_color_are_preserved() {
    let html = r#"<div id="parent"><div id="child"></div><span id="fallback"></span></div>"#;
    let css = r#"
        :root {
            --accent: rgb(10, 20, 30);
            --alias: var(--accent);
            --pad: 4px;
            --border-color: currentColor;
        }
        #parent { color: var(--alias); }
        #child {
            color: var(--missing, rgb(40, 50, 60));
            border: 2px solid var(--border-color);
            padding: var(--pad) var(--pad) var(--pad) var(--pad);
        }
        #fallback { color: var(--missing, rgb(70, 80, 90)); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "parent"))
            .expect("parent")
            .color
            .to_srgba8(),
        [10, 20, 30, 255]
    );
    let child = compilation
        .style(element(&compilation, "child"))
        .expect("child");
    assert_eq!(child.color.to_srgba8(), [40, 50, 60, 255]);
    assert_eq!(child.border_color.top.to_srgba8(), [40, 50, 60, 255]);
    assert_eq!(child.padding.left.resolve(1.0), Some(4.0));
    assert_eq!(
        compilation
            .style(element(&compilation, "fallback"))
            .expect("fallback")
            .color
            .to_srgba8(),
        [70, 80, 90, 255]
    );
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::UndefinedCustomProperty));
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::InvalidValue));
    assert!(!compilation
        .diagnostics
        .contains_code(DiagnosticCode::ComplexityLimit));
}

#[test]
fn nth_child_formulas_match_and_extreme_arguments_do_not_panic() {
    let html = r#"<ul id="list">
        <li id="i1"></li><li id="i2"></li><li id="i3"></li>
        <li id="i4"></li><li id="i5"></li><li id="i6"></li>
    </ul>"#;
    let css = r#"
        #list li:nth-child(2n+1) { color: rgb(255, 0, 0); }
        #list li:nth-child(3n+2) { background-color: rgb(0, 255, 0); }
        #list li:nth-child(-n+2) { padding-left: 7px; }
        #list li:nth-child(0n+5) { padding-top: 5px; }
        #list li:nth-child(even) { margin-left: 2px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let style = |id: &str| {
        compilation
            .style(element(&compilation, id))
            .expect("list item style")
    };
    assert_eq!(style("i1").color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(style("i2").color.to_srgba8(), [0, 0, 0, 255]);
    assert_eq!(style("i3").color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(style("i2").background_color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(style("i5").background_color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(style("i1").padding.left.resolve(1.0), Some(7.0));
    assert_eq!(style("i2").padding.left.resolve(1.0), Some(7.0));
    assert_eq!(style("i3").padding.left.resolve(1.0), Some(0.0));
    assert_eq!(style("i5").padding.top.resolve(1.0), Some(5.0));
    assert_eq!(style("i4").padding.top.resolve(1.0), Some(0.0));
    assert_eq!(style("i2").margin.left.resolve(1.0), Some(2.0));
    assert_eq!(style("i1").margin.left.resolve(1.0), Some(0.0));

    let extreme = r#"
        #list li:nth-child(-2147483648n-2147483648) { color: rgb(1, 2, 3); }
        #list li:nth-child(-2147483648n+2147483647) { background-color: rgb(4, 5, 6); }
        #list li:nth-child(2147483647n+2147483647) { padding-left: 3px; }
    "#;
    let compilation = compile(html, &[extreme], &options()).expect("compile");
    // Extreme constants may be rejected by cssparser or accepted; either way
    // matching must not overflow or panic.
    assert!(compilation.style(element(&compilation, "i1")).is_some());
}
