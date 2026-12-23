//! Forced CSS interaction states: matching, cascade, and diagnostics.

use ninocut_html::{
    compile, compile_with_states, Compilation, CompileError, CompileOptions, DiagnosticCode,
    ForcedStates, InteractionState, NodeId, Size, StateSet,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn forced(entries: &[(&str, &[InteractionState])]) -> ForcedStates {
    let mut states = ForcedStates::new();
    for (element, set) in entries {
        states.insert(*element, set.iter().copied().collect::<StateSet>());
    }
    states
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn color(compilation: &Compilation, id: &str) -> [u8; 4] {
    compilation
        .style(element(compilation, id))
        .expect("computed style")
        .color
        .to_srgba8()
}

fn background(compilation: &Compilation, id: &str) -> [u8; 4] {
    compilation
        .style(element(compilation, id))
        .expect("computed style")
        .background_color
        .to_srgba8()
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn hover_changes_background_and_text_color() {
    let html = r#"<div id="card" class="card">Card</div>"#;
    let css = r#"
        .card { color: #0000ff; background-color: #00ff00; }
        .card:hover { color: #ff0000; background-color: #112233; }
    "#;

    let plain = compile(html, &[css], &options()).expect("compile");
    assert_eq!(color(&plain, "card"), [0, 0, 255, 255]);
    assert_eq!(background(&plain, "card"), [0, 255, 0, 255]);

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("card", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    assert_eq!(color(&hovered, "card"), [255, 0, 0, 255]);
    assert_eq!(background(&hovered, "card"), [17, 34, 51, 255]);
}

#[test]
fn focus_matches_only_when_forced() {
    let html = r#"<div id="field" class="field">Field</div>"#;
    let css = r#"
        #field { color: #0000ff; }
        #field:hover { color: #ff0000; }
        #field:focus { color: #00ff00; }
    "#;

    let plain = compile(html, &[css], &options()).expect("compile");
    assert_eq!(color(&plain, "field"), [0, 0, 255, 255]);

    let focused = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("field", &[InteractionState::Focus])]),
    )
    .expect("compile with focus");
    assert_eq!(color(&focused, "field"), [0, 255, 0, 255]);

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("field", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    assert_eq!(color(&hovered, "field"), [255, 0, 0, 255]);

    // Both states forced: the later focus rule wins on equal specificity.
    let both = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("field", &[InteractionState::Hover, InteractionState::Focus])]),
    )
    .expect("compile with hover and focus");
    assert_eq!(color(&both, "field"), [0, 255, 0, 255]);
}

#[test]
fn active_stacks_with_hover() {
    let html = r#"<div id="button" class="btn">Button</div>"#;
    let css = r#"
        .btn { background-color: #0000ff; }
        .btn:hover { background-color: #00ff00; }
        .btn:active { background-color: #ffff00; }
        .btn:hover:active { background-color: #ff0000; }
    "#;

    let plain = compile(html, &[css], &options()).expect("compile");
    assert_eq!(background(&plain, "button"), [0, 0, 255, 255]);

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("button", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    assert_eq!(background(&hovered, "button"), [0, 255, 0, 255]);

    let active = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("button", &[InteractionState::Active])]),
    )
    .expect("compile with active");
    assert_eq!(background(&active, "button"), [255, 255, 0, 255]);

    // .btn:hover:active is more specific than either two-class rule.
    let pressed = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[(
            "button",
            &[InteractionState::Hover, InteractionState::Active],
        )]),
    )
    .expect("compile with hover and active");
    assert_eq!(background(&pressed, "button"), [255, 0, 0, 255]);
}

#[test]
fn default_compile_is_unchanged_and_repeated_compiles_are_deterministic() {
    let html = r#"<div id="card" class="card"><span id="label">Label</span></div>"#;
    let css = r#"
        .card { color: #0000ff; }
        .card:hover { color: #ff0000; }
        .card:focus .label { color: #00ff00; }
    "#;

    let default_states = compile_with_states(html, &[css], &options(), &ForcedStates::default())
        .expect("compile with empty states");
    let baseline = compile(html, &[css], &options()).expect("compile");
    assert_eq!(default_states, baseline);
    assert_eq!(color(&default_states, "card"), [0, 0, 255, 255]);

    let states = forced(&[("card", &[InteractionState::Hover])]);
    let first = compile_with_states(html, &[css], &options(), &states).expect("compile");
    let second = compile_with_states(html, &[css], &options(), &states).expect("compile");
    assert_eq!(first, second);
}

#[test]
fn unknown_element_ids_are_rejected_with_a_typed_error() {
    let html = r#"<div id="card" class="card">Card</div>"#;
    let css = ".card:hover { color: #ff0000; }";
    let error = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("missing", &[InteractionState::Hover])]),
    )
    .expect_err("unknown element id must fail");
    assert_eq!(
        error,
        CompileError::UnknownElementId {
            element: "missing".to_owned()
        }
    );
    assert!(error.to_string().contains("missing"));
}

#[test]
fn grouped_compound_and_descendant_selectors_use_forced_states() {
    let html = r#"<section id="panel" class="panel"><span id="label" class="label">Label</span></section>"#;
    let css = r#"
        #panel { color: #111111; }
        .panel:hover .label, #label.badge { color: #ff0000; }
        .label:hover { color: #00ff00; }
    "#;

    // Forcing the ancestor satisfies the descendant selector.
    let panel_hover = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("panel", &[InteractionState::Hover])]),
    )
    .expect("compile with panel hover");
    assert_eq!(color(&panel_hover, "label"), [255, 0, 0, 255]);

    // Forcing the descendant does not satisfy the ancestor part.
    let label_hover = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("label", &[InteractionState::Hover])]),
    )
    .expect("compile with label hover");
    assert_eq!(color(&label_hover, "label"), [0, 255, 0, 255]);

    // The html: scene id names the same element as the DOM id attribute.
    let by_scene_id = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("html:panel", &[InteractionState::Hover])]),
    )
    .expect("compile with scene id");
    assert_eq!(by_scene_id, panel_hover);
}

#[test]
fn forced_state_styles_equal_an_equivalent_matched_selector() {
    let html = r#"<div id="card" class="card"><span id="child">Child</span></div>"#;
    // .card:hover has the same specificity as .card.card, so the forced
    // compile and the normal compile must produce identical computed styles.
    let css = r#"
        .card { color: #0000ff; font-size: 13px; }
        .card:hover { color: #ff0000; font-size: 17px; padding-left: 5px; }
        .card.card { color: #ff0000; font-size: 17px; padding-left: 5px; }
        .card:hover #child, .card.card #child { color: #00ff00; }
    "#;

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("card", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    let normal = compile(html, &[css], &options()).expect("compile");

    let hovered_card = element(&hovered, "card");
    let normal_card = element(&normal, "card");
    assert_eq!(hovered.style(hovered_card), normal.style(normal_card));

    let hovered_child = element(&hovered, "child");
    let normal_child = element(&normal, "child");
    assert_eq!(hovered.style(hovered_child), normal.style(normal_child));
    assert_eq!(color(&hovered, "child"), [0, 255, 0, 255]);

    // Specificity is honored: the id rule still beats .card:hover.
    let css_id = r#"
        #card { color: #0000ff; }
        .card:hover { color: #ff0000; }
    "#;
    let id_wins = compile_with_states(
        html,
        &[css_id],
        &options(),
        &forced(&[("card", &[InteractionState::Hover])]),
    )
    .expect("compile");
    assert_eq!(color(&id_wins, "card"), [0, 0, 255, 255]);
}

#[test]
fn unsupported_state_combinations_are_diagnosed_not_mismatched() {
    let html = r#"<div id="card" class="card">Card</div>"#;
    let css = r#"
        .card { color: #0000ff; }
        .card:not(:hover) { color: #ff0000; }
        .card:hover:has(.x) { color: #00ff00; }
    "#;

    let forced_hover = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("card", &[InteractionState::Hover])]),
    )
    .expect("compile");
    assert!(forced_hover
        .diagnostics
        .contains_code(DiagnosticCode::InvalidSelector));
    assert!(
        forced_hover
            .diagnostics
            .with_code(DiagnosticCode::InvalidSelector)
            .count()
            >= 2,
        "both unsupported rules must be diagnosed"
    );
    // Unsupported selectors are dropped, so they never silently mis-match.
    assert_eq!(color(&forced_hover, "card"), [0, 0, 255, 255]);

    let plain = compile(html, &[css], &options()).expect("compile");
    assert_eq!(forced_hover.styles, plain.styles);
}

#[test]
fn forced_hover_can_switch_white_space_layout_mode() {
    let html = r#"<div id="box">aa   bb</div>"#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #box { width: 20px; white-space: normal; }
        #box:hover { white-space: pre; }
    "#;
    let text_run = |compilation: &Compilation, id: &str| {
        let element = element(compilation, id);
        let parent = compilation.layout_box(element).expect("box layout");
        let child = *parent.children.first().expect("text child");
        compilation
            .layout
            .get(child)
            .and_then(|layout_box| layout_box.text.clone())
            .expect("text run")
    };

    let plain = compile(html, &[css], &options()).expect("compile");
    assert_eq!(
        plain.style(element(&plain, "box")).expect("style").white_space,
        ninocut_html::WhiteSpace::Normal
    );
    let plain_text = text_run(&plain, "box");
    assert_eq!(plain_text.lines.len(), 2);
    assert_eq!(plain_text.lines[0].text, "aa");
    assert_eq!(plain_text.lines[1].text, "bb");
    assert!(
        plain
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space"))
    );

    let hovered = compile_with_states(
        html,
        &[css],
        &options(),
        &forced(&[("box", &[InteractionState::Hover])]),
    )
    .expect("compile with hover");
    assert_eq!(
        hovered.style(element(&hovered, "box")).expect("style").white_space,
        ninocut_html::WhiteSpace::Pre
    );
    let hovered_text = text_run(&hovered, "box");
    assert_eq!(hovered_text.lines.len(), 1);
    assert_eq!(hovered_text.lines[0].text, "aa   bb");
    approx(hovered_text.lines[0].rect.width, 35.0);
    approx(
        hovered
            .layout_box(element(&hovered, "box"))
            .expect("box layout")
            .content
            .height,
        16.0,
    );
}
