//! End-to-end compilation tests against the fixture suite.

use ninocut_html::{
    compile, BoxKind, CompileOptions, Compilation, DiagnosticCode, Display, Easing,
    IterationCount, LayoutBox, NodeId, Severity, Size,
};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn fixture(html: &str, css: &str) -> Compilation {
    compile(html, &[css], &options()).expect("compile")
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn layout_box<'a>(compilation: &'a Compilation, id: &str) -> &'a LayoutBox {
    compilation
        .layout_box(element(compilation, id))
        .unwrap_or_else(|| panic!("missing layout box for html:{id}"))
}

fn text_run<'a>(compilation: &'a Compilation, id: &str) -> &'a ninocut_html::TextRun {
    let parent = layout_box(compilation, id);
    let child = *parent.children.first().expect("text child");
    compilation
        .layout
        .get(child)
        .and_then(|layout_box| layout_box.text.as_ref())
        .expect("text run")
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 0.05,
        "expected {expected}, got {actual}"
    );
}

fn assert_rect(rect: ninocut_core::Rect, x: f32, y: f32, width: f32, height: f32) {
    approx(rect.x, x);
    approx(rect.y, y);
    approx(rect.width, width);
    approx(rect.height, height);
}

#[test]
fn parses_void_elements_entities_and_paths() {
    let compilation = compile(
        "<p>a &amp; b<br>c<img src=x></p>",
        &[],
        &options(),
    )
    .expect("compile");
    let p = compilation
        .dom
        .elements()
        .find(|id| compilation.dom.node(*id).and_then(|node| node.local_name()) == Some("p"))
        .expect("p element");
    let children: Vec<&str> = compilation
        .dom
        .children(p)
        .iter()
        .filter_map(|id| compilation.dom.node(*id).and_then(|node| node.local_name()))
        .collect();
    assert_eq!(children, vec!["br", "img"]);
    assert!(compilation.dom.text_content(p).contains("a & b"));
    assert!(compilation.dom.node(p).expect("node").path.as_str().contains("/p["));
    assert!(compilation.dom.scene_id(p).is_some());

    let first_paths: Vec<String> = compilation
        .dom
        .elements()
        .map(|id| compilation.dom.node(id).expect("node").path.as_str().to_owned())
        .collect();
    let second = compile(
        "<p>a &amp; b<br>c<img src=x></p>",
        &[],
        &options(),
    )
    .expect("compile");
    let second_paths: Vec<String> = second
        .dom
        .elements()
        .map(|id| second.dom.node(id).expect("node").path.as_str().to_owned())
        .collect();
    assert_eq!(first_paths, second_paths);
}

#[test]
fn recovers_from_malformed_html() {
    let compilation = fixture(
        include_str!("fixtures/malformed.html"),
        include_str!("fixtures/malformed.css"),
    );
    let divs = compilation
        .dom
        .elements()
        .filter(|id| compilation.dom.node(*id).and_then(|node| node.local_name()) == Some("div"))
        .count();
    assert_eq!(divs, 2);
    assert!(
        compilation.dom.text_content(compilation.dom.root()).contains("one")
    );
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::UnsupportedElement));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::UnsupportedAtRule));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::MalformedCss));
    let unsupported = compilation
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedProperty)
        .find(|diagnostic| diagnostic.message.contains("cursor"))
        .expect("unsupported property diagnostic");
    assert_eq!(unsupported.selector.as_deref(), Some(".broken"));
    assert_eq!(unsupported.stylesheet, Some(0));
    assert_eq!(unsupported.location.map(|location| location.line), Some(2));
}

#[test]
fn stable_scene_ids_and_sanitization() {
    let compilation = compile(
        r#"<div id="hero title"></div><div id="hero-title"></div><span id="a/b"></span><section data-ninocut-id="data-id"></section><p id="hero title"></p>"#,
        &[],
        &options(),
    )
    .expect("compile");
    let ids: Vec<String> = compilation
        .dom
        .elements()
        .filter_map(|id| compilation.dom.scene_id(id).map(|scene_id| scene_id.as_str().to_owned()))
        .collect();
    assert!(ids.contains(&"html:hero-title".to_owned()));
    assert!(ids.contains(&"html:hero-title-2".to_owned()));
    assert!(ids.contains(&"html:hero-title-3".to_owned()));
    assert!(ids.contains(&"html:a-b".to_owned()));
    assert!(ids.contains(&"html:data-id".to_owned()));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::DuplicateId));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::SanitizedId));
    for scene_id in &ids {
        assert!(scene_id.starts_with("html:"));
        assert!(!scene_id.contains(".."));
    }
    // Elements without explicit ids get a deterministic DOM-derived id.
    let p = compilation
        .dom
        .elements()
        .find(|id| compilation.dom.node(*id).and_then(|node| node.local_name()) == Some("p"))
        .expect("p");
    assert!(compilation
        .dom
        .scene_id(p)
        .expect("id")
        .as_str()
        .starts_with("html:hero-title"));
}

#[test]
fn cascade_specificity_important_inheritance_and_variables() {
    let html = r#"<body>
        <p id="target" class="lead" style="color: orange">Text</p>
        <span id="varred"></span>
        <i id="extra"></i>
        <span id="spec" class="a b"></span>
        <div id="parent"><span id="inherit"></span></div>
    </body>"#;
    let css = r#"
:root { --accent: #ff0000; --pad: 4px; }
body { font-family: serif; font-size: 11px; }
p { color: blue !important; }
body p { color: purple; }
.lead { color: green; }
#target { color: black; font-size: 20px; padding: var(--pad); }
#varred { color: var(--missing, #00ff00); padding-left: var(--pad); }
#extra { color: var(--nope); }
.a { color: red; }
.b { color: green; }
body span.a { color: red; }
#parent { font-size: 14px; }
} 
"#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let target = compilation.style(element(&compilation, "target")).expect("target style");
    assert_eq!(target.color.to_srgba8(), [0, 0, 255, 255]);
    approx(target.font_size, 20.0);
    approx(target.padding.top.resolve(1.0).expect("padding"), 4.0);
    approx(target.padding.left.resolve(1.0).expect("padding"), 4.0);

    let varred = compilation.style(element(&compilation, "varred")).expect("style");
    assert_eq!(varred.color.to_srgba8(), [0, 255, 0, 255]);
    approx(varred.padding.left.resolve(1.0).expect("padding"), 4.0);

    let spec = compilation.style(element(&compilation, "spec")).expect("style");
    assert_eq!(spec.color.to_srgba8(), [255, 0, 0, 255]);

    let inherited = compilation.style(element(&compilation, "inherit")).expect("style");
    approx(inherited.font_size, 14.0);
    assert_eq!(inherited.font_family, vec!["serif".to_owned()]);

    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::UndefinedCustomProperty));
    let diagnostic = compilation
        .diagnostics
        .with_code(DiagnosticCode::UndefinedCustomProperty)
        .find(|diagnostic| diagnostic.message.contains("--nope"))
        .expect("undefined var diagnostic");
    assert_eq!(diagnostic.severity, Severity::Warning);
    assert!(diagnostic.selector.is_some());
}

#[test]
fn block_layout_uses_border_box_and_auto_margins() {
    let compilation = fixture(
        include_str!("fixtures/basic.html"),
        include_str!("fixtures/basic.css"),
    );
    let outer = layout_box(&compilation, "outer");
    approx(outer.margin.left, 50.0);
    approx(outer.margin.right, 50.0);
    assert_rect(outer.border_box(), 50.0, 0.0, 300.0, outer.border_box().height);
    assert_rect(outer.content, 65.0, 15.0, 270.0, outer.content.height);
    approx(outer.padding.left, 10.0);
    approx(outer.border.left, 5.0);

    let inner = layout_box(&compilation, "inner");
    approx(inner.content.x, 70.0);
    approx(inner.border_box().x, 65.0);
    approx(inner.content.width, 135.0);
    approx(inner.content.height, 40.0);
    approx(inner.border_box().width, 145.0);
    assert_eq!(
        compilation.style(element(&compilation, "inner")).expect("style").box_sizing,
        ninocut_html::BoxSizing::ContentBox
    );
}

#[test]
fn inline_layout_wraps_aligns_and_transforms_text() {
    let html = r#"<div id="box">aaaaaa bbbbbb cccccc dddddd</div>
        <div id="upper">hello world</div>
        <div id="center">aaaa bbbb</div>"#;
    let css = r#"body { margin: 0; font-size: 10px; }
        #box, #upper, #center { width: 100px; line-height: 12px; }
        #upper { text-transform: uppercase; }
        #center { text-align: center; }"#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let text_run = |id: &str| {
        let parent = layout_box(&compilation, id);
        let child = *parent.children.first().expect("text child");
        let text_box = compilation.layout.get(child).expect("text box");
        assert_eq!(text_box.kind, BoxKind::Text);
        text_box.text.clone().expect("text run")
    };
    let boxed = text_run("box");
    assert_eq!(boxed.lines.len(), 2);
    assert_eq!(boxed.lines[0].text, "aaaaaa bbbbbb cccccc");
    assert_eq!(boxed.lines[1].text, "dddddd");
    approx(boxed.lines[1].rect.x, 0.0);

    let upper = text_run("upper");
    assert_eq!(upper.lines[0].text, "HELLO WORLD");

    let center = text_run("center");
    assert_eq!(center.lines.len(), 1);
    approx(center.lines[0].rect.width, 45.0);
    approx(center.lines[0].rect.x, 27.5);
}

#[test]
fn flex_row_grow_wrap_and_alignment() {
    let compilation = fixture(
        include_str!("fixtures/flex.html"),
        include_str!("fixtures/flex.css"),
    );
    let a = layout_box(&compilation, "a");
    let b = layout_box(&compilation, "b");
    approx(a.content.width, 100.0);
    approx(b.content.width, 200.0);
    approx(b.content.x, 100.0);

    let wrap_parent = layout_box(&compilation, "wrap");
    let third = wrap_parent.children.get(2).copied().expect("third item");
    let third = compilation.layout.get(third).expect("third box");
    approx(third.content.x, 0.0);
    approx(third.content.y - wrap_parent.content.y, 30.0);
    approx(third.content.width, 100.0);

    let just = layout_box(&compilation, "just");
    let positions: Vec<f32> = just
        .children
        .iter()
        .filter_map(|id| compilation.layout.get(*id))
        .map(|layout_box| layout_box.content.x)
        .collect();
    assert_eq!(positions.len(), 3);
    approx(positions[0], 0.0);
    approx(positions[1], 75.0);
    approx(positions[2], 150.0);
}

#[test]
fn grid_tracks_gaps_and_placement() {
    let compilation = fixture(
        include_str!("fixtures/grid.html"),
        include_str!("fixtures/grid.css"),
    );
    let grid = layout_box(&compilation, "grid");
    let element_children = grid
        .children
        .iter()
        .filter(|id| compilation.layout.get(**id).is_some_and(|layout_box| layout_box.kind == BoxKind::Element))
        .count();
    assert_eq!(element_children, 3);
    let a = layout_box(&compilation, "a");
    approx(a.content.x, 0.0);
    approx(a.content.y, 0.0);
    approx(a.content.width, 100.0);
    approx(a.content.height, 50.0);
    let b = layout_box(&compilation, "b");
    approx(b.content.x, 110.0);
    approx(b.content.width, 190.0);
    approx(b.content.height, 110.0);
    let c = layout_box(&compilation, "c");
    approx(c.content.x, 0.0);
    approx(c.content.y, 60.0);
    approx(c.content.height, 50.0);
}

#[test]
fn absolute_fixed_and_relative_positioning() {
    let compilation = fixture(
        include_str!("fixtures/absolute.html"),
        include_str!("fixtures/absolute.css"),
    );
    let abs = layout_box(&compilation, "abs");
    assert_rect(abs.content, 60.0, 50.0, 40.0, 20.0);
    let abs2 = layout_box(&compilation, "abs2");
    assert_rect(abs2.content, 230.0, 110.0, 20.0, 10.0);
    let fixed = layout_box(&compilation, "fixed");
    assert_rect(fixed.content, 5.0, 5.0, 10.0, 10.0);
    let shift = layout_box(&compilation, "shift");
    approx(shift.content.x, 10.0);
    approx(shift.content.y, 125.0);
}

#[test]
fn extracts_transitions_animations_and_keyframes() {
    let compilation = fixture(
        include_str!("fixtures/animation.html"),
        include_str!("fixtures/animation.css"),
    );
    let style = compilation.style(element(&compilation, "box")).expect("style");
    assert_eq!(style.transitions.len(), 2);
    let opacity = &style.transitions[0];
    assert_eq!(opacity.property, "opacity");
    approx(opacity.duration_ms as f32, 300.0);
    approx(opacity.delay_ms as f32, 50.0);
    assert_eq!(opacity.easing, Easing::EaseIn);
    let transform = &style.transitions[1];
    assert_eq!(transform.property, "transform");
    approx(transform.duration_ms as f32, 1000.0);
    assert_eq!(transform.easing, Easing::Linear);

    assert_eq!(style.animations.len(), 1);
    let animation = &style.animations[0];
    assert_eq!(animation.name, "fade");
    approx(animation.duration_ms as f32, 2000.0);
    approx(animation.delay_ms as f32, 100.0);
    assert_eq!(animation.easing, Easing::EaseOut);
    assert_eq!(animation.iterations, IterationCount::Infinite);
    assert_eq!(animation.direction, ninocut_html::AnimationDirection::Alternate);
    assert_eq!(animation.fill_mode, ninocut_html::AnimationFillMode::Both);

    let keyframes = compilation
        .animations
        .keyframes_for("fade")
        .expect("keyframes");
    assert_eq!(keyframes.frames.len(), 3);
    assert_eq!(keyframes.frames[0].offsets, vec![0.0]);
    assert_eq!(keyframes.frames[1].offsets, vec![0.5]);
    assert_eq!(keyframes.frames[2].offsets, vec![1.0]);
    assert_eq!(keyframes.frames[0].declarations.len(), 2);
    assert_eq!(
        keyframes.frames[0].declarations[0].property.as_str(),
        "opacity"
    );
    assert_eq!(keyframes.frames[0].declarations[0].value, "0");
    let parsed = keyframes.frames[0].declarations[0]
        .parse_value(ninocut_html::ValueContext::default())
        .expect("parse opacity");
    assert_eq!(parsed, ninocut_html::PropertyValue::Opacity(0.0));
    let transform_value = keyframes.frames[0].declarations[1]
        .parse_value(ninocut_html::ValueContext::default())
        .expect("parse transform");
    match transform_value {
        ninocut_html::PropertyValue::Transform(mut operations) => {
            assert_eq!(operations.len(), 1);
            match operations.pop() {
                Some(ninocut_html::TransformOp::TranslateX(dimension)) => {
                    assert_eq!(dimension.resolve(1.0), Some(10.0));
                }
                other => panic!("unexpected keyframe transform: {other:?}"),
            }
        }
        other => panic!("unexpected keyframe value: {other:?}"),
    }

    let element_animations = compilation
        .animations
        .for_element(element(&compilation, "box"))
        .expect("element animations");
    assert_eq!(element_animations.transitions.len(), 2);
    assert_eq!(element_animations.animations.len(), 1);
}

#[test]
fn diagnostics_are_machine_readable_with_locations() {
    let compilation = compile(
        "<div id=\"x\"></div>",
        &[".x { cursor: pointer; color: 12px } p::before { content: \"a\" }"],
        &options(),
    )
    .expect("compile");
    let unsupported = compilation
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedProperty)
        .next()
        .expect("unsupported property diagnostic");
    assert_eq!(unsupported.selector.as_deref(), Some(".x"));
    assert_eq!(unsupported.stylesheet, Some(0));
    assert_eq!(unsupported.location.map(|location| location.line), Some(1));
    assert!(compilation
        .diagnostics
        .contains_code(DiagnosticCode::InvalidSelector));
}

#[test]
fn output_is_deterministic() {
    let html = include_str!("fixtures/flex.html");
    let css = include_str!("fixtures/flex.css");
    let first = fixture(html, css);
    let second = fixture(html, css);
    let first_layout = serde_json::to_string(&first.layout).expect("serialize");
    let second_layout = serde_json::to_string(&second.layout).expect("serialize");
    assert_eq!(first_layout, second_layout);
    assert_eq!(
        serde_json::to_string(&first.diagnostics).expect("serialize"),
        serde_json::to_string(&second.diagnostics).expect("serialize")
    );
    assert_eq!(
        serde_json::to_string(&first.styles).expect("serialize styles"),
        serde_json::to_string(&second.styles).expect("serialize styles")
    );
    assert_eq!(
        serde_json::to_string(&first.animations).expect("serialize animations"),
        serde_json::to_string(&second.animations).expect("serialize animations")
    );
    assert_eq!(first.dom, second.dom);
}

#[test]
fn block_and_inline_children_mix_without_flattening() {
    let compilation = compile(
        "<div id=\"mix\">before<span id=\"mid\">middle</span><div id=\"block\">block</div>after</div>",
        &[ "body { margin: 0; font-size: 10px } #mix { width: 200px } #block { height: 20px; background: red }" ],
        &options(),
    )
    .expect("compile");
    let mix = layout_box(&compilation, "mix");
    let child_kinds: Vec<BoxKind> = mix
        .children
        .iter()
        .filter_map(|id| compilation.layout.get(*id))
        .map(|layout_box| layout_box.kind)
        .collect();
    assert!(child_kinds.contains(&BoxKind::Text));
    assert!(child_kinds.contains(&BoxKind::Element));
    let mid = layout_box(&compilation, "mid");
    assert_eq!(mid.kind, BoxKind::Element);
    let block = layout_box(&compilation, "block");
    approx(block.content.height, 20.0);
}

#[test]
fn display_none_subtrees_are_not_laid_out() {
    let compilation = compile(
        "<div id=\"hidden\" style=\"display: none\"><span id=\"inside\">x</span></div><div id=\"shown\"></div>",
        &[],
        &options(),
    )
    .expect("compile");
    assert!(compilation.layout_box(element(&compilation, "hidden")).is_none());
    assert!(compilation.layout_box(element(&compilation, "inside")).is_none());
    assert!(compilation.layout_box(element(&compilation, "shown")).is_some());
    assert_eq!(
        compilation.style(element(&compilation, "hidden")).expect("style").display,
        Display::None
    );
}

#[test]
fn options_are_validated() {
    let mut bad = options();
    bad.viewport = Size::new(0.0, 100.0);
    assert!(compile("<p>x</p>", &[], &bad).is_err());
    let mut bad = options();
    bad.root_font_size = f32::NAN;
    assert!(compile("<p>x</p>", &[], &bad).is_err());
    let mut bad = options();
    bad.max_elements = 1;
    assert!(compile("<p>x</p><p>y</p>", &[], &bad).is_err());
}

#[test]
fn embedded_style_elements_are_compiled_before_external_sheets() {
    let html = "<style>#x { color: red }</style><div id=\"x\"></div>";
    let compilation = compile(html, &["#x { color: blue }"], &options()).expect("compile");
    let style = compilation.style(element(&compilation, "x")).expect("style");
    assert_eq!(style.color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(compilation.stylesheets.len(), 2);
}

#[test]
fn inline_styles_win_and_important_rules_beat_them() {
    let css = "p { color: blue !important } .x { color: green }";
    let compilation = compile(
        r#"<p id="a" class="x" style="color: orange">a</p><p id="b" style="color: orange">b</p>"#,
        &[css],
        &options(),
    )
    .expect("compile");
    assert_eq!(
        compilation.style(element(&compilation, "a")).expect("style").color.to_srgba8(),
        [0, 0, 255, 255]
    );
    assert_eq!(
        compilation.style(element(&compilation, "b")).expect("style").color.to_srgba8(),
        [0, 0, 255, 255]
    );
    let compilation = compile(
        "<p id=\"c\" style=\"color: orange\">c</p>",
        &[".x { color: green }"],
        &options(),
    )
    .expect("compile");
    assert_eq!(
        compilation.style(element(&compilation, "c")).expect("style").color.to_srgba8(),
        [255, 165, 0, 255]
    );
}

#[test]
fn selector_matching_supports_attributes_pseudos_and_siblings() {
    let html = r#"<div id="root">
        <p id="first" class="item" data-kind="a">one</p>
        <p id="second" class="item">two</p>
        <span id="third">three</span>
    </div>"#;
    let css = r#"
        div > p:first-child { color: red; }
        p + p { color: green; }
        p ~ span { color: blue; }
        p[data-kind="a"] { background-color: yellow; }
        #root .item { padding-left: 3px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let first = compilation.style(element(&compilation, "first")).expect("style");
    assert_eq!(first.color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(first.background_color.to_srgba8(), [255, 255, 0, 255]);
    approx(first.padding.left.resolve(1.0).expect("padding"), 3.0);
    let second = compilation.style(element(&compilation, "second")).expect("style");
    assert_eq!(second.color.to_srgba8(), [0, 128, 0, 255]);
    approx(second.padding.left.resolve(1.0).expect("padding"), 3.0);
    let third = compilation.style(element(&compilation, "third")).expect("style");
    assert_eq!(third.color.to_srgba8(), [0, 0, 255, 255]);
}

#[test]
fn paint_data_gradients_shadows_and_transforms() {
    let html = "<div id=\"paint\">x</div>";
    let css = r#"
        #paint {
            background-image: linear-gradient(90deg, #ff0000 0%, #0000ff 100%);
            box-shadow: 0 2px 4px #00000040, inset 0 1px 0 #ffffff;
            text-shadow: 1px 1px 2px black;
            border-radius: 8px;
            transform: translateX(10px) rotate(45deg) scale(2, 3);
            opacity: 0.5;
            overflow: hidden;
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let style = compilation.style(element(&compilation, "paint")).expect("style");
    match &style.background_image {
        ninocut_html::BackgroundImage::LinearGradient(gradient) => {
            approx(gradient.angle_deg, 90.0);
            assert_eq!(gradient.stops.len(), 2);
            assert_eq!(gradient.stops[0].color.to_srgba8(), [255, 0, 0, 255]);
            assert_eq!(gradient.stops[0].position, Some(0.0));
            assert_eq!(gradient.stops[1].position, Some(1.0));
        }
        other => panic!("unexpected background image: {other:?}"),
    }
    assert_eq!(style.box_shadows.len(), 2);
    assert!(!style.box_shadows[0].inset);
    approx(style.box_shadows[0].offset_y, 2.0);
    approx(style.box_shadows[0].blur, 4.0);
    assert_eq!(style.box_shadows[0].color.to_srgba8(), [0, 0, 0, 64]);
    assert!(style.box_shadows[1].inset);
    assert_eq!(style.text_shadows.len(), 1);
    assert_eq!(style.text_shadows[0].color.to_srgba8(), [0, 0, 0, 255]);
    assert_eq!(style.border_radius.top_left.x.resolve(1.0), Some(8.0));
    assert_eq!(style.transform.len(), 3);
    match &style.transform[0] {
        ninocut_html::TransformOp::TranslateX(dimension) => {
            assert_eq!(dimension.resolve(1.0), Some(10.0));
        }
        other => panic!("unexpected transform: {other:?}"),
    }
    match &style.transform[1] {
        ninocut_html::TransformOp::Rotate(degrees) => approx(*degrees, 45.0),
        other => panic!("unexpected transform: {other:?}"),
    }
    match &style.transform[2] {
        ninocut_html::TransformOp::Scale { x, y } => {
            approx(*x, 2.0);
            approx(*y, 3.0);
        }
        other => panic!("unexpected transform: {other:?}"),
    }
    approx(style.opacity, 0.5);
    assert_eq!(style.overflow, ninocut_html::Overflow::Hidden);
}

#[test]
fn font_shorthand_sets_all_font_longhands() {
    let compilation = compile(
        "<div id=\"f\">x</div>",
        &["#f { font: italic 700 20px/1.5 serif, sans-serif; }"],
        &options(),
    )
    .expect("compile");
    let style = compilation.style(element(&compilation, "f")).expect("style");
    approx(style.font_size, 20.0);
    assert_eq!(style.font_weight, 700);
    assert_eq!(style.font_style, ninocut_html::FontStyle::Italic);
    assert_eq!(style.line_height, ninocut_html::LineHeight::Number(1.5));
    assert_eq!(
        style.font_family,
        vec!["serif".to_owned(), "sans-serif".to_owned()]
    );
}

#[test]
fn font_style_longhand_and_shorthand_preserve_italic_and_oblique() {
    let compilation = compile(
        "<div id=\"i\">i</div><div id=\"o\">o</div><div id=\"n\">n</div><em id=\"e\">e</em>",
        &[
            "#i { font-style: italic; }",
            "#o { font-style: oblique; }",
            "#n { font-style: normal; }",
            "#e { font: oblique 700 20px/1.5 serif, sans-serif; }",
        ],
        &options(),
    )
    .expect("compile");
    let style_of = |id: &str| {
        compilation
            .style(element(&compilation, id))
            .expect("style")
    };
    assert_eq!(style_of("i").font_style, ninocut_html::FontStyle::Italic);
    assert_eq!(style_of("o").font_style, ninocut_html::FontStyle::Oblique);
    assert_eq!(style_of("n").font_style, ninocut_html::FontStyle::Normal);
    assert_eq!(style_of("e").font_style, ninocut_html::FontStyle::Oblique);
    assert_eq!(style_of("e").font_weight, 700);
}

#[test]
fn column_flex_distributes_grow_and_gap() {
    let html = r#"<div id="col"><div id="ca"></div><div id="cb"></div></div>"#;
    let css = r#"
        body { margin: 0; }
        #col { display: flex; flex-direction: column; width: 120px; height: 100px; gap: 10px; }
        #ca { flex: 1 1 0; width: 50px; }
        #cb { flex: 3 1 0; width: 50px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let ca = layout_box(&compilation, "ca");
    let cb = layout_box(&compilation, "cb");
    approx(ca.content.height, 22.5);
    approx(cb.content.height, 67.5);
    approx(cb.content.y - ca.content.y, 32.5);
    approx(ca.content.width, 50.0);
}

#[test]
fn grid_auto_placement_fills_rows() {
    let html = r#"<div id="g"><div id="ga"></div><div id="gb"></div><div id="gc"></div></div>"#;
    let css = r#"
        body { margin: 0; }
        #g { display: grid; width: 220px; grid-template-columns: 100px 100px; gap: 10px; }
        #ga, #gb, #gc { height: 20px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let ga = layout_box(&compilation, "ga");
    let gb = layout_box(&compilation, "gb");
    let gc = layout_box(&compilation, "gc");
    approx(ga.content.x, 0.0);
    approx(ga.content.y, 0.0);
    approx(gb.content.x, 110.0);
    approx(gb.content.y, 0.0);
    approx(gc.content.x, 0.0);
    approx(gc.content.y, 30.0);
}

#[test]
fn box_sizing_content_box_and_border_box_treat_padding_and_border() {
    let html = r#"<div id="content"></div><div id="border"></div>"#;
    let css = r#"
        body { margin: 0; }
        #content { width: 100px; height: 50px; padding: 10px; border: 2px solid black; box-sizing: content-box; }
        #border { width: 100px; height: 50px; padding: 10px; border: 2px solid black; box-sizing: border-box; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let content = layout_box(&compilation, "content");
    approx(content.content.width, 100.0);
    approx(content.content.height, 50.0);
    approx(content.border_box().width, 124.0);
    approx(content.border_box().height, 74.0);
    let border = layout_box(&compilation, "border");
    approx(border.content.width, 76.0);
    approx(border.content.height, 26.0);
    approx(border.border_box().width, 100.0);
    approx(border.border_box().height, 50.0);
}

#[test]
fn flex_auto_base_uses_max_content_and_grow_overrides_width() {
    let html = r#"
        <div id="labels"><div id="label">Make logo bounce</div><div id="short">Go</div></div>
        <div id="grow"><div id="left"></div><div id="right"></div></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; }
        #labels { display: flex; width: 400px; gap: 10px; }
        #label, #short { flex: none; }
        #grow { display: flex; width: 300px; height: 10px; }
        #left, #right { width: 50px; height: 10px; flex: 1 1 0; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let labels = layout_box(&compilation, "labels");
    let label = layout_box(&compilation, "label");
    let short = layout_box(&compilation, "short");
    // The deterministic measurer is 5px/character at font-size 10.
    approx(label.content.width, 80.0);
    approx(short.content.x - label.content.x, 90.0);
    approx(labels.content.width, 400.0);
    let text = label
        .children
        .iter()
        .filter_map(|id| compilation.layout.get(*id))
        .find_map(|layout_box| layout_box.text.as_ref())
        .expect("label text");
    assert_eq!(text.lines.len(), 1, "text must not wrap to a single word: {text:?}");
    assert_eq!(text.lines[0].text, "Make logo bounce");

    let left = layout_box(&compilation, "left");
    let right = layout_box(&compilation, "right");
    approx(left.content.width, 150.0);
    approx(right.content.width, 150.0);
    approx(right.content.x - left.content.x, 150.0);
}

#[test]
fn absolute_flex_layout_uses_content_width_and_stays_single_line() {
    let html = r#"
        <div id="rel"><div id="abs"><span id="a">Make logo bounce</span><span id="b">Go</span></div></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; }
        #rel { position: relative; width: 200px; height: 100px; margin-left: 20px; margin-top: 10px; }
        #abs { position: absolute; left: 10px; top: 5px; display: flex; gap: 10px; }
        #a, #b { flex: none; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let abs = layout_box(&compilation, "abs");
    approx(abs.content.x, 30.0);
    approx(abs.content.y, 15.0);
    approx(abs.content.width, 100.0);
    let a = layout_box(&compilation, "a");
    let b = layout_box(&compilation, "b");
    approx(a.content.x, 30.0);
    approx(b.content.x, 120.0);
    let text = a
        .children
        .iter()
        .filter_map(|id| compilation.layout.get(*id))
        .find_map(|layout_box| layout_box.text.as_ref())
        .expect("header text");
    assert_eq!(text.lines.len(), 1);
    assert_eq!(text.lines[0].text, "Make logo bounce");
}

#[test]
fn malformed_html_reports_token_and_white_space_is_supported() {
    let compilation = compile(
        "<div><p>one<div>two</p></div><div style='white-space: nowrap'>x</div>",
        &[],
        &options(),
    )
    .expect("compile");
    let malformed: Vec<_> = compilation
        .diagnostics
        .with_code(DiagnosticCode::MalformedHtml)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(!malformed.is_empty());
    assert!(
        malformed.iter().any(|message| {
            message.starts_with("HTML tree-construction error:")
                && (message.contains("tag")
                    || message.contains("token")
                    || message.contains("insertion mode"))
        }),
        "malformed HTML diagnostics must include parser token details: {malformed:?}"
    );
    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space")),
        "supported white-space must not report an unsupported-property warning"
    );
}

#[test]
fn flex_direct_text_reports_layout_fallback() {
    let compilation = compile(
        "<div id='row'><div id='item'>kept</div>ignored text</div>",
        &["body { margin: 0 } #row { display: flex; width: 200px }"],
        &options(),
    )
    .expect("compile");
    let fallback = compilation
        .diagnostics
        .with_code(DiagnosticCode::LayoutFallback)
        .find(|diagnostic| {
            diagnostic
                .message
                .contains("text directly inside a flex or grid container is ignored")
        })
        .expect("flex raw text fallback diagnostic");
    assert!(fallback.message.contains("wrap it in an element"));
    assert!(fallback.element.as_deref().is_some_and(|path| path.contains("text")));
}

struct WideMeasurer;

impl ninocut_html::TextMeasurer for WideMeasurer {
    fn measure(&self, text: &str, style: &ninocut_html::TextStyle) -> ninocut_html::TextMetrics {
        let width = text.chars().count() as f32 * style.font_size;
        ninocut_html::TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

#[test]
fn custom_text_measurer_changes_line_breaking() {
    let html = "<div id=\"m\">ab cd</div>";
    let css = "body { margin: 0; font-size: 10px } #m { width: 40px; line-height: 12px }";
    let options = options();
    let compilation = ninocut_html::compile_with_measurer(html, &[css], &options, &WideMeasurer)
        .expect("compile");
    let parent = layout_box(&compilation, "m");
    let text_box = compilation
        .layout
        .get(*parent.children.first().expect("text child"))
        .expect("text box");
    let run = text_box.text.as_ref().expect("text run");
    assert_eq!(run.lines.len(), 2);
    assert_eq!(run.lines[0].text, "ab");
    assert_eq!(run.lines[1].text, "cd");
}

struct CaseWidthMeasurer;

impl ninocut_html::TextMeasurer for CaseWidthMeasurer {
    fn measure(&self, text: &str, style: &ninocut_html::TextStyle) -> ninocut_html::TextMetrics {
        let width: f32 = text
            .chars()
            .map(|character| {
                if character == ' ' {
                    4.0
                } else if character.is_uppercase() {
                    8.0
                } else {
                    2.0
                }
            })
            .sum();
        ninocut_html::TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

#[test]
fn text_transform_applies_to_normal_white_space_intrinsic_measurements() {
    let html = r#"
        <div id="inline-block">ab cd</div>
        <div id="absolute">ab cd</div>
        <div id="flex"><div id="flex-item">ab cd</div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #inline-block, #absolute, #flex-item {
            font-size: 10px; line-height: 12px; white-space: normal;
            text-transform: uppercase;
        }
        #inline-block { display: inline-block; }
        #absolute { position: absolute; left: 10px; top: 10px; }
        #flex { display: flex; align-items: flex-start; width: 200px; }
        #flex-item { width: 20px; }
    "#;
    let compilation =
        ninocut_html::compile_with_measurer(html, &[css], &options(), &CaseWidthMeasurer)
            .expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics.as_slice()
    );
    approx(layout_box(&compilation, "inline-block").content.width, 16.0);
    approx(layout_box(&compilation, "absolute").content.width, 36.0);
    let flex_item = layout_box(&compilation, "flex-item");
    approx(flex_item.content.width, 20.0);
    approx(flex_item.content.height, 24.0);
}

struct ShrinkingPrefixMeasurer;

impl ninocut_html::TextMeasurer for ShrinkingPrefixMeasurer {
    fn measure(&self, text: &str, style: &ninocut_html::TextStyle) -> ninocut_html::TextMetrics {
        let width: f32 = text
            .chars()
            .map(|character| match character {
                'a' => 5.0,
                'b' => 7.0,
                'c' => -6.0,
                _ => 1.0,
            })
            .sum();
        ninocut_html::TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

#[test]
fn layout_finds_longest_fitting_prefix_with_shrinking_negative_spacing_widths() {
    let css = r#"
        html, body { margin: 0; }
        #box {
            width: 8px; font-size: 10px; line-height: 12px;
            letter-spacing: -1px; word-break: break-all;
        }
    "#;
    let compilation = ninocut_html::compile_with_measurer(
        r#"<div id="box">abca</div>"#,
        &[css],
        &options(),
        &ShrinkingPrefixMeasurer,
    )
    .expect("compile");
    let run = text_run(&compilation, "box");
    let lines: Vec<&str> = run.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(lines, vec!["abc", "a"]);
}

#[test]
fn root_font_size_and_rem_units_follow_the_root_element() {
    let mut options = options();
    options.root_font_size = 20.0;
    let compilation = compile(
        "<div id=\"r\"><span id=\"s\"></span></div>",
        &["html { font-size: 2rem } #r { width: 1rem } #s { font-size: 1rem }"],
        &options,
    )
    .expect("compile");
    let html = compilation
        .dom
        .elements()
        .find(|id| compilation.dom.node(*id).and_then(|node| node.local_name()) == Some("html"))
        .expect("html");
    approx(compilation.style(html).expect("style").font_size, 40.0);
    let root_width = &compilation
        .style(element(&compilation, "r"))
        .expect("style")
        .width;
    assert_eq!(root_width.resolve(1.0), Some(40.0));
    let span_size = compilation
        .style(element(&compilation, "s"))
        .expect("style")
        .font_size;
    approx(span_size, 40.0);
}

#[test]
fn background_shorthand_sets_color_and_clears_image() {
    let compilation = compile(
        "<div id=\"flat\"></div>",
        &["#flat { background: #112233; background-image: none; }"],
        &options(),
    )
    .expect("compile");
    let style = compilation.style(element(&compilation, "flat")).expect("style");
    assert_eq!(style.background_color.to_srgba8(), [17, 34, 51, 255]);
    assert_eq!(style.background_image, ninocut_html::BackgroundImage::None);
}

#[test]
fn background_shorthand_parses_radial_gradient_and_final_color_fallback() {
    let html = r#"<div id="glow" style="width:400px;height:200px;background:radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(110,130,180,0.26) 20%, rgba(30,40,70,0.08) 42%, rgba(0,0,0,0) 62%), #050608"></div>"#;
    let compilation = compile(html, &[], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics
    );
    let style = compilation
        .style(element(&compilation, "glow"))
        .expect("style");
    assert_eq!(style.background_color.to_srgba8(), [5, 6, 8, 255]);
    match &style.background_image {
        ninocut_html::BackgroundImage::RadialGradient(radial) => {
            assert_eq!(radial.shape, ninocut_html::RadialShape::Circle);
            approx(radial.center_x.resolve_or_zero(400.0), 0.0);
            approx(radial.center_y.resolve_or_zero(200.0), 84.0);
            assert_eq!(radial.stops.len(), 4);
            let positions: Vec<f32> = radial
                .stops
                .iter()
                .map(|stop| stop.position.expect("explicit position"))
                .collect();
            for (actual, expected) in positions.iter().zip([0.0, 0.2, 0.42, 0.62]) {
                approx(*actual, expected);
            }
            let first = radial.stops[0].color.to_srgba8();
            assert!(
                first[0].abs_diff(185) <= 1
                    && first[1].abs_diff(200) <= 1
                    && first[2].abs_diff(235) <= 1
                    && first[3].abs_diff(140) <= 1,
                "unexpected first stop {first:?}"
            );
            let second = radial.stops[1].color.to_srgba8();
            assert!(second[3].abs_diff(66) <= 1, "unexpected second alpha {second:?}");
            let third = radial.stops[2].color.to_srgba8();
            assert!(third[3].abs_diff(20) <= 1, "unexpected third alpha {third:?}");
            let last = radial.stops[3].color.to_srgba8();
            assert_eq!(last[3], 0);
        }
        other => panic!("unexpected background image: {other:?}"),
    }
}

#[test]
fn background_shorthand_rejects_multiple_images_and_nonfinal_color() {
    let multiple = compile(
        "<div id=\"x\"></div>",
        &["#x { background: linear-gradient(#ff0000, #0000ff), radial-gradient(#ff0000, #0000ff); }"],
        &options(),
    )
    .expect("compile");
    assert!(multiple
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedValue)
        .any(|diagnostic| diagnostic
            .message
            .contains("multiple background image layers")));

    let early_color = compile(
        "<div id=\"x\"></div>",
        &["#x { background: #112233, radial-gradient(#ff0000, #0000ff); }"],
        &options(),
    )
    .expect("compile");
    assert!(early_color
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .any(|diagnostic| diagnostic.message.contains("final layer")));
}

#[test]
fn rgba_alpha_accepts_unit_numbers_and_percentages() {
    let compilation = compile(
        "<div id=\"a\"></div>",
        &["#a { color: rgba(255, 0, 0, 0.5); background-color: rgba(0, 128, 255, 25%); }"],
        &options(),
    )
    .expect("compile");
    assert!(compilation.diagnostics.is_empty(), "{:?}", compilation.diagnostics);
    let style = compilation.style(element(&compilation, "a")).expect("style");
    assert_eq!(style.color.to_srgba8()[3], 128);
    assert_eq!(style.background_color.to_srgba8()[3], 64);
}

#[test]
fn inline_important_beats_important_author_rules() {
    let compilation = compile(
        "<p id=\"i\" style=\"color: green !important\">x</p>",
        &["p { color: red !important }"],
        &options(),
    )
    .expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "i"))
            .expect("style")
            .color
            .to_srgba8(),
        [0, 128, 0, 255]
    );
}

#[test]
fn public_models_serialize_to_json() {
    let cases = [
        (
            include_str!("fixtures/animation.html"),
            include_str!("fixtures/animation.css"),
        ),
        (
            include_str!("fixtures/grid.html"),
            include_str!("fixtures/grid.css"),
        ),
        (
            include_str!("fixtures/absolute.html"),
            include_str!("fixtures/absolute.css"),
        ),
        (
            "<div id=\"paint\">x</div>",
            "#paint { background-image: radial-gradient(circle at center, #ff0000, #0000ff); box-shadow: 0 1px 2px black; transform: translateX(5px) rotate(15deg); }",
        ),
    ];
    for (html, css) in cases {
        let compilation = fixture(html, css);
        serde_json::to_value(&compilation.dom).expect("dom json");
        serde_json::to_value(&compilation.stylesheets).expect("stylesheets json");
        serde_json::to_value(&compilation.styles).expect("styles json");
        serde_json::to_value(&compilation.layout).expect("layout json");
        serde_json::to_value(&compilation.animations).expect("animations json");
        serde_json::to_value(&compilation.diagnostics).expect("diagnostics json");
    }
    serde_json::to_value(ninocut_html::PropertyValue::Opacity(1.0)).expect("property value json");
    serde_json::to_value(ninocut_html::Dimension::Percent(0.5)).expect("dimension json");
    serde_json::to_value(ninocut_html::TransformOp::Rotate(45.0)).expect("transform json");
    serde_json::to_value(ninocut_html::GridPlacement::Line(2)).expect("placement json");
    serde_json::to_value(ninocut_html::LineHeight::Number(1.5)).expect("line height json");
}

#[test]
fn compiler_builder_reuses_stylesheets() {
    let mut compiler = ninocut_html::Compiler::new(options());
    compiler.add_stylesheet("body { margin: 0; }");
    compiler.add_stylesheets(["#b { color: red; }"]);
    let compilation = compiler
        .compile("<div id=\"b\">x</div>")
        .expect("compile");
    assert_eq!(compilation.stylesheets.len(), 2);
    assert_eq!(
        compilation
            .style(element(&compilation, "b"))
            .expect("style")
            .color
            .to_srgba8(),
        [255, 0, 0, 255]
    );
}

#[test]
fn later_stylesheets_win_after_global_source_ordering() {
    let compilation = compile(
        "<div id=\"s\" class=\"x\"></div>",
        &[".x { color: red }", ".x { color: blue }", ".x { color: green }"],
        &options(),
    )
    .expect("compile");
    assert_eq!(
        compilation
            .style(element(&compilation, "s"))
            .expect("style")
            .color
            .to_srgba8(),
        [0, 128, 0, 255]
    );
    assert_eq!(compilation.stylesheets[0].rules[0].source_order, 0);
    assert_eq!(compilation.stylesheets[1].rules[0].source_order, 1);
    assert_eq!(compilation.stylesheets[2].rules[0].source_order, 2);
}

#[test]
fn root_font_size_percentage_em_and_absolute_resolve_against_initial_root() {
    let html = r#"<div id="rem"></div><div id="percent"></div><div id="em"></div><div id="abs"><span id="abs-rem"></span></div>"#;
    let css = r#"
        html { font-size: 150%; }
        body { margin: 0; }
        #rem { font-size: 1rem; }
        #percent { font-size: 150%; }
        #em { font-size: 2em; }
        #abs { font-size: 20px; }
        #abs-rem { font-size: 1rem; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let html_node = compilation
        .dom
        .elements()
        .find(|id| compilation.dom.node(*id).and_then(|node| node.local_name()) == Some("html"))
        .expect("html root");
    // 150% resolves once against the configured 16px initial root.
    approx(compilation.style(html_node).expect("root style").font_size, 24.0);
    approx(compilation.style(element(&compilation, "rem")).expect("style").font_size, 24.0);
    approx(compilation.style(element(&compilation, "percent")).expect("style").font_size, 36.0);
    approx(compilation.style(element(&compilation, "em")).expect("style").font_size, 48.0);
    approx(compilation.style(element(&compilation, "abs")).expect("style").font_size, 20.0);
    approx(
        compilation.style(element(&compilation, "abs-rem")).expect("style").font_size,
        24.0,
    );

    let em_root = compile(
        "<div id=\"r\"></div>",
        &["html { font-size: 2em } #r { width: 1rem }"],
        &options(),
    )
    .expect("compile");
    let em_html = em_root
        .dom
        .elements()
        .find(|id| em_root.dom.node(*id).and_then(|node| node.local_name()) == Some("html"))
        .expect("html root");
    approx(em_root.style(em_html).expect("style").font_size, 32.0);
    assert_eq!(
        em_root.style(element(&em_root, "r")).expect("style").width.resolve(1.0),
        Some(32.0)
    );

    let absolute_root = compile(
        "<div id=\"r\"></div>",
        &["html { font-size: 40px } #r { font-size: 1rem }"],
        &options(),
    )
    .expect("compile");
    let abs_html = absolute_root
        .dom
        .elements()
        .find(|id| absolute_root.dom.node(*id).and_then(|node| node.local_name()) == Some("html"))
        .expect("html root");
    approx(absolute_root.style(abs_html).expect("style").font_size, 40.0);
    approx(
        absolute_root.style(element(&absolute_root, "r")).expect("style").font_size,
        40.0,
    );
}

#[test]
fn line_height_percentage_computes_to_pixels_while_number_stays_a_multiplier() {
    let html = r#"
        <div id="pct"><span id="pct-child">x</span></div>
        <div id="num"><span id="num-child">x</span></div>
        <div id="short"><span id="short-child">x</span></div>
        <div id="short-num"><span id="short-num-child">x</span></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 20px; }
        #pct { line-height: 150%; }
        #pct-child { font-size: 40px; }
        #num { line-height: 1.5; }
        #num-child { font-size: 40px; }
        #short { font: 20px/150% sans-serif; }
        #short-child { font-size: 40px; }
        #short-num { font: 20px/1.5 sans-serif; }
        #short-num-child { font-size: 40px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let pct = compilation.style(element(&compilation, "pct")).expect("style");
    assert!(
        matches!(pct.line_height, ninocut_html::LineHeight::Px(value) if (value - 30.0).abs() < 0.05),
        "expected computed 30px line-height, got {:?}",
        pct.line_height
    );
    approx(pct.text_style().line_height, 30.0);
    let pct_child = compilation
        .style(element(&compilation, "pct-child"))
        .expect("style");
    assert!(
        matches!(pct_child.line_height, ninocut_html::LineHeight::Px(value) if (value - 30.0).abs() < 0.05),
        "percentage line-height must inherit as its computed length, got {:?}",
        pct_child.line_height
    );
    approx(pct_child.text_style().line_height, 30.0);

    let num = compilation.style(element(&compilation, "num")).expect("style");
    assert!(matches!(num.line_height, ninocut_html::LineHeight::Number(value) if (value - 1.5).abs() < 0.05));
    let num_child = compilation
        .style(element(&compilation, "num-child"))
        .expect("style");
    assert!(matches!(num_child.line_height, ninocut_html::LineHeight::Number(value) if (value - 1.5).abs() < 0.05));
    approx(num_child.text_style().line_height, 60.0);

    let short = compilation.style(element(&compilation, "short")).expect("style");
    assert!(
        matches!(short.line_height, ninocut_html::LineHeight::Px(value) if (value - 30.0).abs() < 0.05),
        "font shorthand percentage line-height must compute to pixels, got {:?}",
        short.line_height
    );
    let short_child = compilation
        .style(element(&compilation, "short-child"))
        .expect("style");
    approx(short_child.text_style().line_height, 30.0);

    let short_num_child = compilation
        .style(element(&compilation, "short-num-child"))
        .expect("style");
    approx(short_num_child.text_style().line_height, 60.0);
}

#[test]
fn current_color_resolves_against_final_cascaded_color() {
    let html = r#"
        <div id="same"></div>
        <div id="spec" class="spec"></div>
        <div id="low" class="low"></div>
        <div id="inline" style="background-color: currentColor; color: rgb(171, 205, 239); border: 3px solid currentColor"></div>
        <div id="custom"></div>
        <div id="grad"></div>
        <div id="parent" style="color: rgb(0, 255, 0)">
            <span id="inh" style="background-color: currentColor"></span>
            <span id="over" style="color: rgb(0, 0, 255); background-color: currentColor; border-color: currentColor"></span>
            <span id="self" style="color: currentColor"></span>
            <span id="self-bg" style="background-color: currentColor; color: currentColor"></span>
        </div>
    "#;
    let css = r#"
        #same { background-color: currentColor; color: rgb(255, 0, 0); border-color: currentColor; box-shadow: 0 1px 2px currentColor; border-style: solid; border-width: 1px; }
        #spec { background-color: currentColor; color: rgb(255, 0, 0); }
        .spec { color: rgb(0, 128, 0); }
        #low { background-color: currentColor; }
        .low { color: rgb(0, 128, 0); }
        #custom { --c: rgb(18, 52, 86); background-color: currentColor; color: var(--c); border-color: currentColor; }
        #grad { color: rgb(255, 0, 0); background-image: linear-gradient(currentColor, rgb(0, 255, 0)); }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let same = compilation.style(element(&compilation, "same")).expect("style");
    assert_eq!(same.background_color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(same.border_color.top.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(same.box_shadows[0].color.to_srgba8(), [255, 0, 0, 255]);

    let spec = compilation.style(element(&compilation, "spec")).expect("style");
    assert_eq!(spec.color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(spec.background_color.to_srgba8(), [255, 0, 0, 255]);

    let low = compilation.style(element(&compilation, "low")).expect("style");
    assert_eq!(low.color.to_srgba8(), [0, 128, 0, 255]);
    assert_eq!(low.background_color.to_srgba8(), [0, 128, 0, 255]);

    let inline = compilation.style(element(&compilation, "inline")).expect("style");
    assert_eq!(inline.background_color.to_srgba8(), [171, 205, 239, 255]);
    assert_eq!(inline.border_color.top.to_srgba8(), [171, 205, 239, 255]);

    let custom = compilation.style(element(&compilation, "custom")).expect("style");
    assert_eq!(custom.color.to_srgba8(), [18, 52, 86, 255]);
    assert_eq!(custom.background_color.to_srgba8(), [18, 52, 86, 255]);
    assert_eq!(custom.border_color.top.to_srgba8(), [18, 52, 86, 255]);

    let grad = compilation.style(element(&compilation, "grad")).expect("style");
    match &grad.background_image {
        ninocut_html::BackgroundImage::LinearGradient(linear) => {
            assert_eq!(linear.stops[0].color.to_srgba8(), [255, 0, 0, 255]);
        }
        other => panic!("unexpected background image: {other:?}"),
    }

    let inh = compilation.style(element(&compilation, "inh")).expect("style");
    assert_eq!(inh.background_color.to_srgba8(), [0, 255, 0, 255]);
    let over = compilation.style(element(&compilation, "over")).expect("style");
    assert_eq!(over.background_color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(over.border_color.top.to_srgba8(), [0, 0, 255, 255]);
    let self_color = compilation.style(element(&compilation, "self")).expect("style");
    assert_eq!(self_color.color.to_srgba8(), [0, 255, 0, 255]);
    let self_bg = compilation.style(element(&compilation, "self-bg")).expect("style");
    assert_eq!(self_bg.color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(self_bg.background_color.to_srgba8(), [0, 255, 0, 255]);

    let bad = compile(
        "<div id=\"bad\"></div>",
        &["#bad { color: oklch(1 0 0); background-color: currentColor; }"],
        &options(),
    )
    .expect("compile");
    assert!(bad.diagnostics.contains_code(DiagnosticCode::UnsupportedValue));
    let bad_style = bad.style(element(&bad, "bad")).expect("style");
    assert_eq!(bad_style.background_color.to_srgba8(), [0, 0, 0, 255]);
}

#[test]
fn relative_percentage_insets_resolve_against_containing_block() {
    let html = r#"
        <div id="parent"><div id="child"></div></div>
        <div id="wide"><div id="wide-child"></div></div>
        <div id="height-parent"><div id="height-child"></div><div id="bottom-child"></div></div>
        <div id="indef"><div id="indef-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { width: 200px; height: 100px; }
        #child { position: relative; left: 50%; top: 10%; width: 20px; height: 20px; }
        #wide { width: 600px; height: 100px; }
        #wide-child { position: relative; left: 10%; width: 20px; height: 20px; }
        #height-parent { width: 200px; height: 120px; }
        #height-child { position: relative; top: 25%; width: 20px; height: 20px; }
        #bottom-child { position: relative; right: 10%; bottom: 10%; width: 20px; height: 20px; }
        #indef { width: 200px; }
        #indef-child { position: relative; top: 50%; left: 10%; width: 20px; height: 20px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let parent = layout_box(&compilation, "parent");
    let child = layout_box(&compilation, "child");
    approx(child.content.x - parent.content.x, 100.0);
    approx(child.content.y - parent.content.y, 10.0);

    let wide = layout_box(&compilation, "wide");
    let wide_child = layout_box(&compilation, "wide-child");
    approx(wide_child.content.x - wide.content.x, 60.0);

    let height_parent = layout_box(&compilation, "height-parent");
    let height_child = layout_box(&compilation, "height-child");
    approx(height_child.content.y - height_parent.content.y, 30.0);
    let bottom_child = layout_box(&compilation, "bottom-child");
    approx(bottom_child.content.x - height_parent.content.x, -20.0);
    // bottom-child starts after height-child at y=20, then shifts up by 12.
    approx(bottom_child.content.y - height_parent.content.y, 8.0);

    let indef = layout_box(&compilation, "indef");
    let indef_child = layout_box(&compilation, "indef-child");
    approx(indef_child.content.x - indef.content.x, 20.0);
    approx(indef_child.content.y - indef.content.y, 0.0);
}


#[test]

#[test]
fn white_space_parses_cascades_inherits_and_diagnoses_invalid_values() {
    assert!(ninocut_html::is_supported_property("white-space"));
    let context = ninocut_html::ValueContext::default();
    assert_eq!(
        ninocut_html::parse_declared_value(
            ninocut_html::PropertyId::WhiteSpace,
            "pre-wrap",
            context,
        )
        .expect("parse pre-wrap"),
        ninocut_html::PropertyValue::WhiteSpace(ninocut_html::WhiteSpace::PreWrap)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(
            ninocut_html::PropertyId::WhiteSpace,
            "pre-line",
            context,
        )
        .expect("parse pre-line"),
        ninocut_html::PropertyValue::WhiteSpace(ninocut_html::WhiteSpace::PreLine)
    );

    let html = r#"
        <div id="n"><span id="nc">x</span></div>
        <div id="nw"><span id="nwc">x</span></div>
        <div id="p" style="white-space: pre"><span id="pc">x</span></div>
        <div id="pw" style="white-space: pre-wrap"></div>
        <div id="pl" style="white-space: pre-line"></div>
        <div id="css"></div>
        <div id="ov" style="white-space: nowrap"><span id="ovc" style="white-space: normal">x</span></div>
        <div id="break-spaces" style="white-space: break-spaces"><span id="break-spaces-child">x</span></div>
        <div id="bad-word" style="white-space: wat"></div>
        <div id="bad-multi" style="white-space: pre nowrap"></div>
    "#;
    let css = r#"
        #n { white-space: pre-line; }
        #nw { white-space: nowrap; }
        #css { white-space: pre-wrap; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let mode = |id: &str| {
        compilation
            .style(element(&compilation, id))
            .expect("style")
            .white_space
    };
    assert_eq!(mode("n"), ninocut_html::WhiteSpace::PreLine);
    assert_eq!(mode("nc"), ninocut_html::WhiteSpace::PreLine);
    assert_eq!(mode("nw"), ninocut_html::WhiteSpace::NoWrap);
    assert_eq!(mode("nwc"), ninocut_html::WhiteSpace::NoWrap);
    assert_eq!(mode("p"), ninocut_html::WhiteSpace::Pre);
    assert_eq!(mode("pc"), ninocut_html::WhiteSpace::Pre);
    assert_eq!(mode("pw"), ninocut_html::WhiteSpace::PreWrap);
    assert_eq!(mode("pl"), ninocut_html::WhiteSpace::PreLine);
    assert_eq!(mode("css"), ninocut_html::WhiteSpace::PreWrap);
    assert_eq!(mode("ov"), ninocut_html::WhiteSpace::NoWrap);
    assert_eq!(mode("ovc"), ninocut_html::WhiteSpace::Normal);
    assert_eq!(mode("break-spaces"), ninocut_html::WhiteSpace::BreakSpaces);
    assert_eq!(mode("break-spaces-child"), ninocut_html::WhiteSpace::BreakSpaces);
    assert_eq!(mode("bad-word"), ninocut_html::WhiteSpace::Normal);
    assert_eq!(mode("bad-multi"), ninocut_html::WhiteSpace::Normal);

    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space")),
        "supported white-space must not emit html_unsupported_property"
    );
    let invalid = compilation
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .find(|diagnostic| diagnostic.message.contains("white-space"))
        .expect("multi-keyword white-space should be invalid");
    assert_eq!(invalid.selector.as_deref(), Some("inline style"));
    let unsupported: Vec<&str> = compilation
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedValue)
        .filter(|diagnostic| diagnostic.message.contains("white-space"))
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(
        unsupported
            .iter()
            .all(|message| !message.contains("break-spaces")),
        "break-spaces must be supported: {unsupported:?}"
    );
    assert!(
        unsupported.iter().any(|message| message.contains("wat")),
        "unknown keyword must be reported unsupported: {unsupported:?}"
    );
}

#[test]
fn white_space_layout_modes_preserve_collapse_wrap_and_expand_tabs() {
    let html = "<div id=\"normal\">aa   bb cc</div>\
        <div id=\"nowrap\">aa   bb cc</div>\
        <div id=\"pre\">aa  bb\ncc\tdd</div>\
        <div id=\"prewrap\">aa   bb   cc</div>\
        <div id=\"preline\">aa   bb\ncc\tdd</div>\
        <div id=\"br-nowrap\">aa<br>bb</div>";
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #normal, #nowrap, #pre, #prewrap, #preline, #br-nowrap { width: 30px; overflow: hidden; }
        #normal { white-space: normal; }
        #nowrap { white-space: nowrap; }
        #pre { white-space: pre; }
        #prewrap { white-space: pre-wrap; }
        #preline { white-space: pre-line; }
        #br-nowrap { white-space: nowrap; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space"))
    );

    let normal = text_run(&compilation, "normal");
    assert_eq!(normal.lines.len(), 2);
    assert_eq!(normal.lines[0].text, "aa bb");
    assert_eq!(normal.lines[1].text, "cc");
    approx(normal.lines[0].rect.width, 25.0);
    approx(normal.lines[1].rect.y - normal.lines[0].rect.y, 16.0);
    approx(layout_box(&compilation, "normal").content.height, 32.0);

    let nowrap = text_run(&compilation, "nowrap");
    assert_eq!(nowrap.lines.len(), 1);
    assert_eq!(nowrap.lines[0].text, "aa bb cc");
    approx(nowrap.lines[0].rect.width, 40.0);
    approx(layout_box(&compilation, "nowrap").content.height, 16.0);

    let pre = text_run(&compilation, "pre");
    assert_eq!(pre.lines.len(), 2);
    assert_eq!(pre.lines[0].text, "aa  bb");
    assert_eq!(pre.lines[1].text, "cc      dd");
    approx(pre.lines[0].rect.width, 30.0);
    approx(pre.lines[1].rect.width, 50.0);
    approx(pre.lines[1].rect.y - pre.lines[0].rect.y, 16.0);
    approx(layout_box(&compilation, "pre").content.height, 32.0);

    let prewrap = text_run(&compilation, "prewrap");
    assert_eq!(prewrap.lines.len(), 3);
    assert_eq!(prewrap.lines[0].text, "aa   ");
    assert_eq!(prewrap.lines[1].text, "bb   ");
    assert_eq!(prewrap.lines[2].text, "cc");
    approx(prewrap.lines[0].rect.width, 25.0);
    approx(prewrap.lines[1].rect.width, 25.0);
    approx(prewrap.lines[2].rect.width, 10.0);
    approx(prewrap.lines[2].rect.y - prewrap.lines[0].rect.y, 32.0);
    approx(layout_box(&compilation, "prewrap").content.height, 48.0);

    let preline = text_run(&compilation, "preline");
    assert_eq!(preline.lines.len(), 2);
    assert_eq!(preline.lines[0].text, "aa bb");
    assert_eq!(preline.lines[1].text, "cc dd");
    approx(preline.lines[0].rect.width, 25.0);
    approx(preline.lines[1].rect.y - preline.lines[0].rect.y, 16.0);
    approx(layout_box(&compilation, "preline").content.height, 32.0);

    let br_box = layout_box(&compilation, "br-nowrap");
    let br_runs: Vec<&ninocut_html::TextRun> = br_box
        .children
        .iter()
        .filter_map(|child| compilation.layout.get(*child))
        .filter_map(|layout_box| layout_box.text.as_ref())
        .collect();
    assert_eq!(br_runs.len(), 2);
    assert_eq!(br_runs[0].lines.len(), 1);
    assert_eq!(br_runs[0].lines[0].text, "aa");
    assert_eq!(br_runs[1].lines.len(), 1);
    assert_eq!(br_runs[1].lines[0].text, "bb");
    approx(
        br_runs[1].lines[0].rect.y - br_runs[0].lines[0].rect.y,
        16.0,
    );
    approx(br_box.content.height, 32.0);
}

#[test]
fn white_space_pre_wrap_wraps_overflowing_word_after_leading_spaces() {
    let html = r#"
        <div id="leading">    abc</div>
        <div id="flex"><div id="item">    abc</div></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #leading { width: 30px; white-space: pre-wrap; }
        #flex { display: flex; width: 200px; }
        #item { width: 30px; white-space: pre-wrap; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let leading = text_run(&compilation, "leading");
    assert_eq!(leading.lines.len(), 2);
    assert_eq!(leading.lines[0].text, "    ");
    assert_eq!(leading.lines[1].text, "abc");
    approx(leading.lines[0].rect.width, 20.0);
    approx(leading.lines[1].rect.width, 15.0);
    approx(leading.lines[1].rect.y - leading.lines[0].rect.y, 16.0);
    approx(layout_box(&compilation, "leading").content.height, 32.0);

    let item = layout_box(&compilation, "item");
    let item_run = text_run(&compilation, "item");
    assert_eq!(item_run.lines.len(), 2);
    assert_eq!(item_run.lines[0].text, "    ");
    assert_eq!(item_run.lines[1].text, "abc");
    approx(item.content.height, 24.0);
}

#[test]
fn white_space_nested_spans_inherit_and_override_modes() {
    let html = r#"
        <div id="parent"><span id="child">aa   bb</span></div>
        <div id="parent2"><span id="child2">aa   bb</span></div>
        <div id="nest"><span id="a">aa </span><span id="b">bb</span></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #parent { width: 20px; white-space: pre; }
        #child { white-space: normal; }
        #parent2 { width: 20px; white-space: normal; }
        #child2 { white-space: pre; }
        #nest { width: 20px; white-space: pre-wrap; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    let child = text_run(&compilation, "child");
    assert_eq!(child.lines.len(), 2);
    assert_eq!(child.lines[0].text, "aa");
    assert_eq!(child.lines[1].text, "bb");
    approx(layout_box(&compilation, "parent").content.height, 24.0);

    let child2 = text_run(&compilation, "child2");
    assert_eq!(child2.lines.len(), 1);
    assert_eq!(child2.lines[0].text, "aa   bb");
    approx(child2.lines[0].rect.width, 35.0);
    approx(layout_box(&compilation, "parent2").content.height, 12.0);

    let a = text_run(&compilation, "a");
    let b = text_run(&compilation, "b");
    assert_eq!(a.lines[0].text, "aa ");
    assert_eq!(b.lines[0].text, "bb");
    approx(a.lines[0].rect.width, 15.0);
    approx(b.lines[0].rect.y - a.lines[0].rect.y, 12.0);
    approx(layout_box(&compilation, "nest").content.height, 24.0);
}

#[test]
fn white_space_intrinsic_sizing_applies_to_flex_grid_and_inline_blocks() {
    let html = r#"
        <div id="flex"><div id="flex-pre">aa   bb</div><div id="flex-nowrap">aa   bb</div></div>
        <div id="grid"><div id="grid-pre">aa   bb</div></div>
        <span id="ib-pre">aa   bb</span>
        <span id="ib-nowrap">aa   bb</span>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #flex { display: flex; width: 200px; gap: 10px; }
        #flex-pre { white-space: pre; flex: none; }
        #flex-nowrap { white-space: nowrap; flex: none; }
        #grid { display: grid; grid-template-columns: auto; width: 200px; }
        #grid-pre { white-space: pre; }
        #ib-pre { display: inline-block; white-space: pre; }
        #ib-nowrap { display: inline-block; white-space: nowrap; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    let flex_pre = layout_box(&compilation, "flex-pre");
    let flex_nowrap = layout_box(&compilation, "flex-nowrap");
    approx(flex_pre.content.width, 35.0);
    approx(flex_nowrap.content.width, 25.0);
    approx(flex_nowrap.content.x - flex_pre.content.x, 45.0);
    let flex_pre_text = text_run(&compilation, "flex-pre");
    assert_eq!(flex_pre_text.lines.len(), 1);
    assert_eq!(flex_pre_text.lines[0].text, "aa   bb");
    let flex_nowrap_text = text_run(&compilation, "flex-nowrap");
    assert_eq!(flex_nowrap_text.lines.len(), 1);
    assert_eq!(flex_nowrap_text.lines[0].text, "aa bb");

    let grid_pre = layout_box(&compilation, "grid-pre");
    approx(grid_pre.content.width, 35.0);
    assert_eq!(text_run(&compilation, "grid-pre").lines[0].text, "aa   bb");

    let ib_pre = layout_box(&compilation, "ib-pre");
    approx(ib_pre.content.width, 35.0);
    let ib_pre_text = text_run(&compilation, "ib-pre");
    assert_eq!(ib_pre_text.lines.len(), 1);
    assert_eq!(ib_pre_text.lines[0].text, "aa   bb");
    let ib_nowrap = layout_box(&compilation, "ib-nowrap");
    approx(ib_nowrap.content.width, 25.0);
    let ib_nowrap_text = text_run(&compilation, "ib-nowrap");
    assert_eq!(ib_nowrap_text.lines.len(), 1);
    assert_eq!(ib_nowrap_text.lines[0].text, "aa bb");
}

#[test]
fn overflow_wrap_and_word_break_parse_cascade_inherit_alias_and_diagnose() {
    assert!(ninocut_html::is_supported_property("overflow-wrap"));
    assert!(ninocut_html::is_supported_property("word-wrap"));
    assert!(ninocut_html::is_supported_property("word-break"));
    assert_eq!(
        ninocut_html::PropertyId::from_name("word-wrap"),
        Some(ninocut_html::PropertyId::OverflowWrap)
    );
    let context = ninocut_html::ValueContext::default();
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::OverflowWrap, "break-word", context)
            .expect("parse break-word"),
        ninocut_html::PropertyValue::OverflowWrap(ninocut_html::OverflowWrap::BreakWord)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::OverflowWrap, "anywhere", context)
            .expect("parse anywhere"),
        ninocut_html::PropertyValue::OverflowWrap(ninocut_html::OverflowWrap::Anywhere)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::WordBreak, "break-all", context)
            .expect("parse break-all"),
        ninocut_html::PropertyValue::WordBreak(ninocut_html::WordBreak::BreakAll)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::WordBreak, "keep-all", context)
            .expect("parse keep-all"),
        ninocut_html::PropertyValue::WordBreak(ninocut_html::WordBreak::KeepAll)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::OverflowWrap, "normal", context)
            .expect("parse normal"),
        ninocut_html::PropertyValue::OverflowWrap(ninocut_html::OverflowWrap::Normal)
    );
    assert_eq!(
        ninocut_html::parse_declared_value(ninocut_html::PropertyId::WordBreak, "normal", context)
            .expect("parse normal"),
        ninocut_html::PropertyValue::WordBreak(ninocut_html::WordBreak::Normal)
    );

    let html = r#"
        <div id="css-wrap"><span id="css-wrap-child">x</span></div>
        <div id="alias" style="word-wrap: break-word"><span id="alias-child">x</span></div>
        <div id="break" style="word-break: break-all"></div>
        <div id="keep" style="word-break: keep-all"></div>
        <div id="swap" style="overflow-wrap: anywhere; word-break: break-all">
            <span id="swap-child" style="overflow-wrap: normal; word-break: keep-all">x</span>
        </div>
        <div id="bad-ident" style="overflow-wrap: wat; word-break: wat"></div>
        <div id="bad-shape" style="overflow-wrap: break-word anywhere; word-break: normal break-all"></div>
        <div id="bad-type" style="overflow-wrap: 4px; word-break: 3"></div>
    "#;
    let css = r#"
        #css-wrap { overflow-wrap: anywhere; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let style = |id: &str| compilation.style(element(&compilation, id)).expect("style");
    assert_eq!(style("css-wrap").overflow_wrap, ninocut_html::OverflowWrap::Anywhere);
    assert_eq!(style("css-wrap-child").overflow_wrap, ninocut_html::OverflowWrap::Anywhere);
    assert_eq!(style("alias").overflow_wrap, ninocut_html::OverflowWrap::BreakWord);
    assert_eq!(style("alias-child").overflow_wrap, ninocut_html::OverflowWrap::BreakWord);
    assert_eq!(style("alias").word_break, ninocut_html::WordBreak::Normal);
    assert_eq!(style("break").word_break, ninocut_html::WordBreak::BreakAll);
    assert_eq!(style("keep").word_break, ninocut_html::WordBreak::KeepAll);
    assert_eq!(style("swap").overflow_wrap, ninocut_html::OverflowWrap::Anywhere);
    assert_eq!(style("swap").word_break, ninocut_html::WordBreak::BreakAll);
    assert_eq!(style("swap-child").overflow_wrap, ninocut_html::OverflowWrap::Normal);
    assert_eq!(style("swap-child").word_break, ninocut_html::WordBreak::KeepAll);
    assert_eq!(style("bad-ident").overflow_wrap, ninocut_html::OverflowWrap::Normal);
    assert_eq!(style("bad-ident").word_break, ninocut_html::WordBreak::Normal);
    assert_eq!(style("bad-shape").overflow_wrap, ninocut_html::OverflowWrap::Normal);
    assert_eq!(style("bad-type").word_break, ninocut_html::WordBreak::Normal);

    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| {
                !diagnostic.message.contains("overflow-wrap")
                    && !diagnostic.message.contains("word-wrap")
                    && !diagnostic.message.contains("word-break")
            }),
        "supported text-flow properties must not emit html_unsupported_property"
    );
    let invalid: Vec<&str> = compilation
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .filter(|diagnostic| {
            diagnostic.message.contains("overflow-wrap") || diagnostic.message.contains("word-break")
        })
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(
        invalid.iter().any(|message| message.contains("overflow-wrap")),
        "multi-keyword overflow-wrap should be invalid: {invalid:?}"
    );
    assert!(
        invalid.iter().any(|message| message.contains("word-break")),
        "multi-keyword word-break should be invalid: {invalid:?}"
    );
    let unsupported: Vec<&str> = compilation
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedValue)
        .filter(|diagnostic| {
            diagnostic.message.contains("overflow-wrap") || diagnostic.message.contains("word-break")
        })
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert!(
        unsupported.iter().any(|message| message.contains("wat")),
        "unknown keywords should be reported unsupported: {unsupported:?}"
    );
}

#[test]
fn long_word_breaking_modes_wrap_lines_and_update_metrics() {
    let html = "<div id=\"normal\">abcdefghij</div>\
        <div id=\"breakword\">abcdefghij</div>\
        <div id=\"anywhere\">abcdefghij</div>\
        <div id=\"breakall\">abcdefghij</div>\
        <div id=\"n-space\">ab cdefghij</div>\
        <div id=\"b-space\">ab cdefghij</div>\
        <div id=\"a-space\">ab cdefghij</div>\
        <div id=\"all-space\">ab cdefghij</div>\
        <div id=\"keep\">ab cdefghij</div>";
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #normal, #breakword, #anywhere, #breakall,
        #n-space, #b-space, #a-space, #all-space, #keep { width: 30px; }
        #breakword, #b-space { overflow-wrap: break-word; }
        #anywhere, #a-space { overflow-wrap: anywhere; }
        #breakall, #all-space { word-break: break-all; }
        #keep { word-break: keep-all; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| {
                !diagnostic.message.contains("overflow-wrap")
                    && !diagnostic.message.contains("word-break")
            })
    );

    let normal = text_run(&compilation, "normal");
    assert_eq!(normal.lines.len(), 1);
    assert_eq!(normal.lines[0].text, "abcdefghij");
    approx(normal.lines[0].rect.width, 50.0);
    approx(layout_box(&compilation, "normal").content.height, 16.0);

    for id in ["breakword", "anywhere", "breakall"] {
        let run = text_run(&compilation, id);
        assert_eq!(run.lines.len(), 2, "{id} lines: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "abcdef");
        assert_eq!(run.lines[1].text, "ghij");
        approx(run.lines[0].rect.width, 30.0);
        approx(run.lines[1].rect.width, 20.0);
        approx(run.lines[1].rect.y - run.lines[0].rect.y, 16.0);
        approx(layout_box(&compilation, id).content.height, 32.0);
    }

    let n_space = text_run(&compilation, "n-space");
    assert_eq!(n_space.lines.len(), 2);
    assert_eq!(n_space.lines[0].text, "ab");
    assert_eq!(n_space.lines[1].text, "cdefghij");
    approx(n_space.lines[1].rect.width, 40.0);

    let keep = text_run(&compilation, "keep");
    assert_eq!(keep.lines.len(), 2);
    assert_eq!(keep.lines[0].text, "ab");
    assert_eq!(keep.lines[1].text, "cdefghij");

    for id in ["b-space", "a-space"] {
        let run = text_run(&compilation, id);
        assert_eq!(run.lines.len(), 3, "{id} lines: {:?}", run.lines);
        assert_eq!(run.lines[0].text, "ab");
        assert_eq!(run.lines[1].text, "cdefgh");
        assert_eq!(run.lines[2].text, "ij");
        approx(run.lines[1].rect.width, 30.0);
        approx(run.lines[2].rect.width, 10.0);
        approx(layout_box(&compilation, id).content.height, 48.0);
    }

    let all_space = text_run(&compilation, "all-space");
    assert_eq!(all_space.lines.len(), 2, "lines: {:?}", all_space.lines);
    assert_eq!(all_space.lines[0].text, "ab cde");
    assert_eq!(all_space.lines[1].text, "fghij");
    approx(all_space.lines[0].rect.width, 30.0);
    approx(all_space.lines[1].rect.width, 25.0);
    approx(layout_box(&compilation, "all-space").content.height, 32.0);
}

#[test]
fn long_word_breaking_pre_wrap_and_multibyte_text_are_scalar_safe() {
    let html = "<div id=\"prewrap\">aa superlongword</div>\
        <div id=\"cjk\">日本語日本語</div>\
        <div id=\"latin\">éééééé</div>\
        <div id=\"prewrap-normal\">aa superlongword</div>";
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #prewrap, #prewrap-normal { width: 30px; white-space: pre-wrap; }
        #prewrap { overflow-wrap: break-word; }
        #cjk { width: 15px; overflow-wrap: break-word; }
        #latin { width: 15px; word-break: break-all; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    let prewrap = text_run(&compilation, "prewrap");
    let texts: Vec<&str> = prewrap.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(texts, vec!["aa ", "superl", "ongwor", "d"]);
    approx(layout_box(&compilation, "prewrap").content.height, 64.0);

    let prewrap_normal = text_run(&compilation, "prewrap-normal");
    assert_eq!(prewrap_normal.lines.len(), 2);
    assert_eq!(prewrap_normal.lines[0].text, "aa ");
    assert_eq!(prewrap_normal.lines[1].text, "superlongword");
    approx(prewrap_normal.lines[1].rect.width, 65.0);
    approx(layout_box(&compilation, "prewrap-normal").content.height, 32.0);

    let cjk = text_run(&compilation, "cjk");
    let cjk_texts: Vec<&str> = cjk.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(cjk_texts, vec!["日本語", "日本語"]);
    assert_eq!(cjk_texts.concat(), "日本語日本語");
    approx(layout_box(&compilation, "cjk").content.height, 32.0);

    let latin = text_run(&compilation, "latin");
    let latin_texts: Vec<&str> = latin.lines.iter().map(|line| line.text.as_str()).collect();
    assert_eq!(latin_texts, vec!["ééé", "ééé"]);
    assert_eq!(latin_texts.concat(), "éééééé");
    approx(layout_box(&compilation, "latin").content.height, 32.0);
}

#[test]
fn long_unbroken_tokens_break_with_bounded_measure_calls() {
    use std::cell::Cell;
    struct CountingMeasurer {
        inner: ninocut_html::DeterministicTextMeasurer,
        calls: Cell<usize>,
    }
    impl ninocut_html::TextMeasurer for CountingMeasurer {
        fn measure(
            &self,
            text: &str,
            style: &ninocut_html::TextStyle,
        ) -> ninocut_html::TextMetrics {
            self.calls.set(self.calls.get() + 1);
            self.inner.measure(text, style)
        }
    }
    let token = "a".repeat(4096);
    let html = format!(
        "<div id=\"anywhere\">{token}</div><div id=\"breakall\">{token}</div>"
    );
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #anywhere { width: 30px; overflow-wrap: anywhere; }
        #breakall { width: 30px; word-break: break-all; }
    "#;
    let measurer = CountingMeasurer {
        inner: ninocut_html::DeterministicTextMeasurer::default(),
        calls: Cell::new(0),
    };
    let compilation = ninocut_html::compile_with_measurer(&html, &[css], &options(), &measurer)
        .expect("compile");
    for id in ["anywhere", "breakall"] {
        let run = text_run(&compilation, id);
        assert_eq!(run.lines.len(), 683, "{id} line count");
        assert_eq!(run.lines.iter().map(|line| line.text.as_str()).collect::<String>(), token);
        for line in &run.lines[..run.lines.len() - 1] {
            assert_eq!(line.text.len(), 6, "{id} full line");
            approx(line.rect.width, 30.0);
        }
        assert_eq!(run.lines.last().map(|line| line.text.len()), Some(4));
    }
    let calls = measurer.calls.get();
    assert!(calls < 120_000, "expected bounded measure calls, got {calls}");
}

#[test]
fn pre_tabs_expand_from_measured_spans_without_per_character_measures() {
    use std::cell::Cell;
    struct CountingMeasurer {
        inner: ninocut_html::DeterministicTextMeasurer,
        calls: Cell<usize>,
    }
    impl ninocut_html::TextMeasurer for CountingMeasurer {
        fn measure(
            &self,
            text: &str,
            style: &ninocut_html::TextStyle,
        ) -> ninocut_html::TextMetrics {
            self.calls.set(self.calls.get() + 1);
            self.inner.measure(text, style)
        }
    }
    let prefix = "x".repeat(80);
    let html = format!("<pre id=\"pre\">{prefix}a\tb</pre>");
    let css = "body { margin: 0; font-size: 10px; line-height: 12px; }";
    let measurer = CountingMeasurer {
        inner: ninocut_html::DeterministicTextMeasurer::default(),
        calls: Cell::new(0),
    };
    let compilation = ninocut_html::compile_with_measurer(&html, &[css], &options(), &measurer)
        .expect("compile");
    let run = text_run(&compilation, "pre");
    assert_eq!(run.lines.len(), 1);
    assert_eq!(run.lines[0].text, format!("{prefix}a       b"));
    approx(run.lines[0].rect.width, 445.0);
    let calls = measurer.calls.get();
    assert!(calls < 60, "expected span-based tab measurement, got {calls} calls");
}

#[test]
fn break_spaces_preserves_trailing_spaces_and_wraps_at_spaces() {
    let html = "<div id=\"spaces\">aa   bb</div>\
        <div id=\"lines\">aa  \nbb</div>";
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #spaces, #lines { width: 30px; white-space: break-spaces; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedValue)
            .all(|diagnostic| !diagnostic.message.contains("break-spaces"))
    );
    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space"))
    );

    let spaces = text_run(&compilation, "spaces");
    assert_eq!(spaces.lines.len(), 2);
    assert_eq!(spaces.lines[0].text, "aa   ");
    assert_eq!(spaces.lines[1].text, "bb");
    approx(spaces.lines[0].rect.width, 25.0);
    approx(spaces.lines[1].rect.width, 10.0);
    approx(layout_box(&compilation, "spaces").content.height, 32.0);

    let lines = text_run(&compilation, "lines");
    assert_eq!(lines.lines.len(), 2);
    assert_eq!(lines.lines[0].text, "aa  ");
    assert_eq!(lines.lines[1].text, "bb");
    approx(layout_box(&compilation, "lines").content.height, 32.0);
}

#[test]
fn pre_elements_default_to_pre_white_space_and_author_rules_override_it() {
    let html = r#"
        <pre id="default">aa   bb
cc	dd</pre>
        <pre id="inline-normal" style="white-space: normal">aa   bb cc</pre>
        <pre id="css-pre-line">aa   bb cc</pre>
        <pre id="parent"><span id="child">aa   bb</span></pre>
        <div id="plain">aa   bb</div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        #default, #inline-normal, #css-pre-line, #parent, #plain { width: 30px; }
        #css-pre-line { white-space: pre-line; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let style = |id: &str| compilation.style(element(&compilation, id)).expect("style");

    assert_eq!(style("default").white_space, ninocut_html::WhiteSpace::Pre);
    assert_eq!(style("parent").white_space, ninocut_html::WhiteSpace::Pre);
    assert_eq!(style("child").white_space, ninocut_html::WhiteSpace::Pre);
    assert_eq!(style("inline-normal").white_space, ninocut_html::WhiteSpace::Normal);
    assert_eq!(style("css-pre-line").white_space, ninocut_html::WhiteSpace::PreLine);
    assert_eq!(style("plain").white_space, ninocut_html::WhiteSpace::Normal);

    let default_pre = text_run(&compilation, "default");
    assert_eq!(default_pre.lines.len(), 2);
    assert_eq!(default_pre.lines[0].text, "aa   bb");
    assert_eq!(default_pre.lines[1].text, "cc      dd");
    approx(default_pre.lines[0].rect.width, 35.0);
    approx(default_pre.lines[1].rect.width, 50.0);
    approx(layout_box(&compilation, "default").content.height, 32.0);

    let inline_normal = text_run(&compilation, "inline-normal");
    assert_eq!(inline_normal.lines.len(), 2);
    assert_eq!(inline_normal.lines[0].text, "aa bb");
    assert_eq!(inline_normal.lines[1].text, "cc");
    approx(layout_box(&compilation, "inline-normal").content.height, 32.0);

    let css_pre_line = text_run(&compilation, "css-pre-line");
    assert_eq!(css_pre_line.lines.len(), 2);
    assert_eq!(css_pre_line.lines[0].text, "aa bb");
    assert_eq!(css_pre_line.lines[1].text, "cc");

    assert!(
        compilation
            .diagnostics
            .with_code(DiagnosticCode::UnsupportedProperty)
            .all(|diagnostic| !diagnostic.message.contains("white-space"))
    );
}

#[test]
fn text_flow_breaking_applies_to_flex_grid_and_inline_block_intrinsic_sizing() {
    let html = r#"
        <span id="ib-normal" class="ib">abcdefghij</span>
        <span id="ib-breakword" class="ib">abcdefghij</span>
        <span id="ib-anywhere" class="ib">abcdefghij</span>
        <span id="ib-breakall" class="ib">abcdefghij</span>
        <div id="flex-normal"><div id="flex-normal-item">abcdefghij</div></div>
        <div id="flex-breakword"><div id="flex-breakword-item">abcdefghij</div></div>
        <div id="flex-anywhere"><div id="flex-anywhere-item">abcdefghij</div></div>
        <div id="flex-breakall"><div id="flex-breakall-item">abcdefghij</div></div>
        <div id="flex-spaces"><div id="flex-spaces-item">aa   bb</div></div>
        <div id="grid-breakword"><div id="grid-breakword-item">abcdefghij</div></div>
        <div id="grid-anywhere"><div id="grid-anywhere-item">abcdefghij</div></div>
    "#;
    let css = r#"
        body { margin: 0; font-size: 10px; line-height: 12px; }
        .ib { display: inline-block; }
        #ib-breakword { overflow-wrap: break-word; }
        #ib-anywhere { overflow-wrap: anywhere; }
        #ib-breakall { word-break: break-all; }
        #flex-normal, #flex-breakword, #flex-anywhere, #flex-breakall {
            display: flex; width: 30px;
        }
        #flex-spaces { display: flex; width: 200px; }
        #flex-spaces-item { white-space: break-spaces; flex: none; }
        #flex-breakword-item { overflow-wrap: break-word; }
        #flex-anywhere-item { overflow-wrap: anywhere; }
        #flex-breakall-item { word-break: break-all; }
        #grid-breakword, #grid-anywhere { display: grid; grid-template-columns: 30px; width: 30px; }
        #grid-breakword-item { overflow-wrap: break-word; }
        #grid-anywhere-item { overflow-wrap: anywhere; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    approx(layout_box(&compilation, "ib-normal").content.width, 50.0);
    approx(layout_box(&compilation, "ib-breakword").content.width, 50.0);
    approx(layout_box(&compilation, "ib-anywhere").content.width, 5.0);
    approx(layout_box(&compilation, "ib-breakall").content.width, 5.0);
    approx(layout_box(&compilation, "ib-normal").content.height, 16.0);
    approx(layout_box(&compilation, "ib-anywhere").content.height, 160.0);
    approx(layout_box(&compilation, "ib-breakall").content.height, 160.0);

    approx(layout_box(&compilation, "flex-normal-item").content.width, 30.0);
    approx(layout_box(&compilation, "flex-normal-item").content.height, 12.0);
    approx(layout_box(&compilation, "flex-breakword-item").content.width, 30.0);
    approx(layout_box(&compilation, "flex-breakword-item").content.height, 24.0);
    approx(layout_box(&compilation, "flex-anywhere-item").content.height, 24.0);
    approx(layout_box(&compilation, "flex-breakall-item").content.height, 24.0);
    let flex_spaces = layout_box(&compilation, "flex-spaces-item");
    approx(flex_spaces.content.width, 35.0);
    let flex_spaces_run = text_run(&compilation, "flex-spaces-item");
    assert_eq!(flex_spaces_run.lines.len(), 1);
    assert_eq!(flex_spaces_run.lines[0].text, "aa   bb");

    approx(layout_box(&compilation, "grid-breakword").content.height, 24.0);
    approx(layout_box(&compilation, "grid-breakword-item").content.height, 24.0);
    approx(layout_box(&compilation, "grid-anywhere").content.height, 24.0);
    approx(layout_box(&compilation, "grid-anywhere-item").content.height, 24.0);
}

#[test]
fn transform_skew_functions_map_angles_to_css_axes() {
    let compilation = compile(
        "<div id=\"sk\"></div>",
        &["#sk { transform: skewX(10deg) skewY(20deg) skew(30deg, 40deg); }"],
        &options(),
    )
    .expect("compile");
    let style = compilation.style(element(&compilation, "sk")).expect("style");
    assert_eq!(style.transform.len(), 3);
    match &style.transform[0] {
        ninocut_html::TransformOp::Skew { x, y } => {
            approx(*x, 10.0);
            approx(*y, 0.0);
        }
        other => panic!("unexpected skewX transform: {other:?}"),
    }
    match &style.transform[1] {
        ninocut_html::TransformOp::Skew { x, y } => {
            approx(*x, 0.0);
            approx(*y, 20.0);
        }
        other => panic!("unexpected skewY transform: {other:?}"),
    }
    match &style.transform[2] {
        ninocut_html::TransformOp::Skew { x, y } => {
            approx(*x, 30.0);
            approx(*y, 40.0);
        }
        other => panic!("unexpected skew transform: {other:?}"),
    }
}

#[test]
fn parses_per_side_border_longhands_shorthands_and_styles() {
    use ninocut_html::style::BorderStyle;

    let html = r#"
        <div id="long"></div>
        <div id="four"></div>
        <div id="partial"></div>
        <div id="reset"></div>
        <div id="hidden"></div>
        <div id="default-solid"></div>
        <div id="inherit-parent"><div id="inherit-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #long {
            border-top: 6px solid rgb(255, 0, 0);
            border-right: 4px dashed #00ff00;
            border-bottom: 2px dotted rgb(0, 0, 255);
            border-left: 8px solid rgb(255, 255, 0);
        }
        #four {
            border-style: solid dashed dotted none;
            border-width: 1px 2px 3px 4px;
            border-color: #ff0000 #00ff00 #0000ff #ffffff;
        }
        #partial {
            border: 4px dashed rgb(255, 0, 0);
            border-left-color: rgb(0, 255, 0);
            border-top-width: 2px;
            border-bottom-style: dotted;
        }
        #reset { border: 5px solid rgb(255, 0, 0); border: none; }
        #hidden { border: 5px solid rgb(255, 0, 0); border-style: hidden; }
        #default-solid { border-style: solid; color: rgb(12, 34, 56); }
        #inherit-parent { border: 2px solid rgb(255, 0, 0); color: rgb(1, 2, 3); }
        #inherit-child { width: 10px; height: 10px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    let long = compilation.style(element(&compilation, "long")).expect("style");
    assert_eq!(long.border_width.top, 6.0);
    assert_eq!(long.border_width.right, 4.0);
    assert_eq!(long.border_width.bottom, 2.0);
    assert_eq!(long.border_width.left, 8.0);
    assert_eq!(long.border_style.top, BorderStyle::Solid);
    assert_eq!(long.border_style.right, BorderStyle::Dashed);
    assert_eq!(long.border_style.bottom, BorderStyle::Dotted);
    assert_eq!(long.border_style.left, BorderStyle::Solid);
    assert_eq!(long.border_color.top.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(long.border_color.right.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(long.border_color.bottom.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(long.border_color.left.to_srgba8(), [255, 255, 0, 255]);
    assert_eq!(long.effective_border_width().top, 6.0);
    assert_eq!(long.effective_border_width().left, 8.0);

    let four = compilation.style(element(&compilation, "four")).expect("style");
    assert_eq!(four.border_width.top, 1.0);
    assert_eq!(four.border_width.right, 2.0);
    assert_eq!(four.border_width.bottom, 3.0);
    assert_eq!(four.border_width.left, 4.0);
    assert_eq!(four.border_style.top, BorderStyle::Solid);
    assert_eq!(four.border_style.right, BorderStyle::Dashed);
    assert_eq!(four.border_style.bottom, BorderStyle::Dotted);
    assert_eq!(four.border_style.left, BorderStyle::None);
    assert_eq!(four.effective_border_width().left, 0.0);
    assert_eq!(four.border_color.top.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(four.border_color.right.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(four.border_color.bottom.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(four.border_color.left.to_srgba8(), [255, 255, 255, 255]);

    let partial = compilation.style(element(&compilation, "partial")).expect("style");
    assert_eq!(partial.border_width.top, 2.0);
    assert_eq!(partial.border_width.right, 4.0);
    assert_eq!(partial.border_width.bottom, 4.0);
    assert_eq!(partial.border_width.left, 4.0);
    assert_eq!(partial.border_style.top, BorderStyle::Dashed);
    assert_eq!(partial.border_style.right, BorderStyle::Dashed);
    assert_eq!(partial.border_style.bottom, BorderStyle::Dotted);
    assert_eq!(partial.border_style.left, BorderStyle::Dashed);
    assert_eq!(partial.border_color.top.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(partial.border_color.left.to_srgba8(), [0, 255, 0, 255]);

    let reset = compilation.style(element(&compilation, "reset")).expect("style");
    assert_eq!(reset.border_style.top, BorderStyle::None);
    assert_eq!(reset.border_style.right, BorderStyle::None);
    assert_eq!(reset.border_style.bottom, BorderStyle::None);
    assert_eq!(reset.border_style.left, BorderStyle::None);
    assert_eq!(reset.border_width.top, 3.0);
    assert_eq!(reset.effective_border_width().top, 0.0);

    let hidden = compilation.style(element(&compilation, "hidden")).expect("style");
    assert_eq!(hidden.border_style.top, BorderStyle::None);
    assert_eq!(hidden.border_style.left, BorderStyle::None);
    assert_eq!(hidden.effective_border_width().right, 0.0);

    let default_solid = compilation
        .style(element(&compilation, "default-solid"))
        .expect("style");
    assert_eq!(default_solid.border_style.top, BorderStyle::Solid);
    assert_eq!(default_solid.border_width.top, 3.0);
    assert_eq!(default_solid.border_color.top.to_srgba8(), [12, 34, 56, 255]);
    assert_eq!(default_solid.effective_border_width().top, 3.0);

    let child = compilation
        .style(element(&compilation, "inherit-child"))
        .expect("style");
    assert_eq!(child.border_style.top, BorderStyle::None);
    assert_eq!(child.effective_border_width().top, 0.0);
    assert_eq!(child.border_color.top.to_srgba8(), [1, 2, 3, 255]);
}

#[test]
fn differing_border_widths_preserve_box_sizing() {
    let html = r#"<div id="content"></div><div id="border"></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #content {
            width: 100px; height: 50px; padding: 10px;
            border-top: 6px solid; border-right: 4px solid;
            border-bottom: 2px solid; border-left: 8px solid;
            box-sizing: content-box;
        }
        #border {
            width: 100px; height: 50px; padding: 10px;
            border-top: 6px solid; border-right: 4px solid;
            border-bottom: 2px solid; border-left: 8px solid;
            box-sizing: border-box;
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let content = layout_box(&compilation, "content");
    approx(content.content.x, 18.0);
    approx(content.content.y, 16.0);
    approx(content.border_box().x, 0.0);
    approx(content.border_box().width, 132.0);
    approx(content.border_box().height, 78.0);
    assert_eq!(content.border.top, 6.0);
    assert_eq!(content.border.right, 4.0);
    assert_eq!(content.border.bottom, 2.0);
    assert_eq!(content.border.left, 8.0);

    let border = layout_box(&compilation, "border");
    approx(border.border_box().x, 0.0);
    approx(border.border_box().y, 78.0);
    approx(border.border_box().width, 100.0);
    approx(border.border_box().height, 50.0);
    approx(border.content.width, 68.0);
    approx(border.content.height, 22.0);
    approx(border.content.x, 18.0);
    approx(border.content.y, 94.0);
}

#[test]
fn unsupported_and_invalid_border_values_emit_typed_diagnostics() {
    let html = r#"
        <div id="double"></div>
        <div id="groove"></div>
        <div id="ridge"></div>
        <div id="inset"></div>
        <div id="outset"></div>
        <div id="wavy"></div>
        <div id="negative"></div>
        <div id="negative-long"></div>
        <div id="fallback"></div>
    "#;
    let css = r#"
        #double { border-style: double; }
        #groove { border: 4px groove red; }
        #ridge { border-top: 1px ridge red; }
        #inset { border-bottom-style: inset; }
        #outset { border-left: 2px outset; }
        #wavy { border-style: wavy; }
        #negative { border-width: 1px -2px; }
        #negative-long { border-top-width: -3px; }
        #fallback { border: 2px solid #ff0000; border-top-style: double; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    for selector in [
        "#double", "#groove", "#ridge", "#inset", "#outset", "#wavy", "#fallback",
    ] {
        assert!(
            compilation.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::UnsupportedValue
                    && diagnostic.selector.as_deref() == Some(selector)
            }),
            "missing unsupported_value diagnostic for {selector}: {:?}",
            compilation.diagnostics
        );
    }
    for selector in ["#negative", "#negative-long"] {
        assert!(
            compilation.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::InvalidValue
                    && diagnostic.selector.as_deref() == Some(selector)
            }),
            "missing invalid_value diagnostic for {selector}: {:?}",
            compilation.diagnostics
        );
    }
    use ninocut_html::style::BorderStyle;
    let double = compilation.style(element(&compilation, "double")).expect("style");
    assert_eq!(double.border_style.top, BorderStyle::None);
    assert_eq!(double.effective_border_width().top, 0.0);
    let negative = compilation.style(element(&compilation, "negative")).expect("style");
    assert_eq!(negative.border_width.top, 3.0);
    let fallback = compilation.style(element(&compilation, "fallback")).expect("style");
    assert_eq!(fallback.border_style.top, BorderStyle::Solid);
    assert_eq!(fallback.border_width.top, 2.0);
    assert_eq!(fallback.border_color.top.to_srgba8(), [255, 0, 0, 255]);
}


#[test]
fn outline_parses_longhands_shorthand_defaults_non_inheritance_current_color_and_calc() {
    use ninocut_html::style::OutlineStyle;

    let html = r#"
        <div id="long"></div>
        <div id="shorthand"></div>
        <div id="order"></div>
        <div id="reset"></div>
        <div id="offset-kept"></div>
        <div id="default-solid"></div>
        <div id="none"></div>
        <div id="current"></div>
        <div id="calc"></div>
        <div id="em"></div>
        <div id="negative-offset"></div>
        <div id="parent"><div id="child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #long {
            outline-color: rgb(255, 0, 0);
            outline-style: dashed;
            outline-width: 5px;
            outline-offset: 4px;
        }
        #shorthand { outline: 4px dotted rgb(0, 255, 0); outline-offset: -3px; }
        #order { outline: #0000ff solid 2px; }
        #reset {
            color: rgb(12, 34, 56);
            outline-color: red;
            outline-style: solid;
            outline-width: 7px;
            outline-offset: 5px;
            outline: 2px dashed;
        }
        #offset-kept { outline-offset: 6px; outline: 2px solid red; }
        #default-solid { outline-style: solid; color: rgb(10, 20, 30); }
        #none { outline: 6px solid red; outline: none; }
        #current { color: rgb(9, 8, 7); outline: 2px solid currentColor; }
        #calc {
            outline-style: solid;
            outline-width: calc(1px + 2px);
            outline-offset: calc(10px - 4px);
        }
        #em { font-size: 10px; outline-style: dotted; outline-width: 0.5em; outline-offset: -1em; }
        #negative-offset { outline: 2px solid #ff0000; outline-offset: -4px; }
        #parent { outline: 4px solid #ff0000; color: rgb(5, 6, 7); }
        #child { width: 10px; height: 10px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    assert!(
        compilation.diagnostics.is_empty(),
        "valid outline declarations must not diagnose: {:?}",
        compilation.diagnostics
    );

    let long = compilation.style(element(&compilation, "long")).expect("style");
    assert_eq!(long.outline_width, 5.0);
    assert_eq!(long.outline_style, OutlineStyle::Dashed);
    assert_eq!(long.outline_color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(long.outline_offset, 4.0);

    let shorthand = compilation.style(element(&compilation, "shorthand")).expect("style");
    assert_eq!(shorthand.outline_width, 4.0);
    assert_eq!(shorthand.outline_style, OutlineStyle::Dotted);
    assert_eq!(shorthand.outline_color.to_srgba8(), [0, 255, 0, 255]);
    assert_eq!(shorthand.outline_offset, -3.0);

    let order = compilation.style(element(&compilation, "order")).expect("style");
    assert_eq!(order.outline_width, 2.0);
    assert_eq!(order.outline_style, OutlineStyle::Solid);
    assert_eq!(order.outline_color.to_srgba8(), [0, 0, 255, 255]);
    assert_eq!(order.outline_offset, 0.0);

    let reset = compilation.style(element(&compilation, "reset")).expect("style");
    assert_eq!(reset.outline_width, 2.0);
    assert_eq!(reset.outline_style, OutlineStyle::Dashed);
    assert_eq!(reset.outline_color.to_srgba8(), [12, 34, 56, 255]);
    assert_eq!(reset.outline_offset, 5.0);

    let offset_kept = compilation
        .style(element(&compilation, "offset-kept"))
        .expect("style");
    assert_eq!(offset_kept.outline_width, 2.0);
    assert_eq!(offset_kept.outline_style, OutlineStyle::Solid);
    assert_eq!(offset_kept.outline_color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(offset_kept.outline_offset, 6.0);

    let default_solid = compilation
        .style(element(&compilation, "default-solid"))
        .expect("style");
    assert_eq!(default_solid.outline_width, 3.0);
    assert_eq!(default_solid.outline_style, OutlineStyle::Solid);
    assert_eq!(default_solid.outline_color.to_srgba8(), [10, 20, 30, 255]);
    assert_eq!(default_solid.outline_offset, 0.0);

    let none = compilation.style(element(&compilation, "none")).expect("style");
    assert_eq!(none.outline_width, 3.0);
    assert_eq!(none.outline_style, OutlineStyle::None);
    assert_eq!(none.outline_color.to_srgba8(), [0, 0, 0, 255]);
    assert_eq!(none.outline_offset, 0.0);

    let current = compilation.style(element(&compilation, "current")).expect("style");
    assert_eq!(current.outline_width, 2.0);
    assert_eq!(current.outline_style, OutlineStyle::Solid);
    assert_eq!(current.outline_color.to_srgba8(), [9, 8, 7, 255]);

    let calc = compilation.style(element(&compilation, "calc")).expect("style");
    assert_eq!(calc.outline_width, 3.0);
    assert_eq!(calc.outline_offset, 6.0);

    let em = compilation.style(element(&compilation, "em")).expect("style");
    assert_eq!(em.outline_width, 5.0);
    assert_eq!(em.outline_style, OutlineStyle::Dotted);
    assert_eq!(em.outline_offset, -10.0);

    let negative_offset = compilation
        .style(element(&compilation, "negative-offset"))
        .expect("style");
    assert_eq!(negative_offset.outline_offset, -4.0);
    assert_eq!(negative_offset.outline_style, OutlineStyle::Solid);

    let child = compilation.style(element(&compilation, "child")).expect("style");
    assert_eq!(child.outline_style, OutlineStyle::None);
    assert_eq!(child.outline_width, 3.0);
    assert_eq!(child.outline_color.to_srgba8(), [5, 6, 7, 255]);
    assert_eq!(child.outline_offset, 0.0);
}

#[test]
fn outline_does_not_affect_layout_or_box_bounds() {
    let html = r#"<div id="plain"></div><div id="outlined"></div>"#;
    let css = r#"
        html, body { margin: 0; }
        #plain, #outlined {
            position: absolute;
            left: 10px;
            top: 10px;
            width: 40px;
            height: 20px;
            padding: 5px;
            border: 2px solid #ffffff;
            box-sizing: content-box;
        }
        #outlined { outline: 8px solid #ff0000; outline-offset: 12px; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    let plain = layout_box(&compilation, "plain");
    let outlined = layout_box(&compilation, "outlined");
    approx(outlined.border_box().x, plain.border_box().x);
    approx(outlined.border_box().y, plain.border_box().y);
    approx(outlined.border_box().width, 54.0);
    approx(outlined.border_box().height, 34.0);
    approx(outlined.content.x, plain.content.x);
    approx(outlined.content.y, plain.content.y);
    approx(outlined.content.width, 40.0);
    approx(outlined.content.height, 20.0);
    assert_eq!(outlined.children.len(), plain.children.len());
}

#[test]
fn unsupported_and_invalid_outline_values_emit_typed_diagnostics() {
    use ninocut_html::style::OutlineStyle;

    let html = r#"
        <div id="auto"></div>
        <div id="double"></div>
        <div id="groove"></div>
        <div id="ridge"></div>
        <div id="inset"></div>
        <div id="outset"></div>
        <div id="wavy"></div>
        <div id="invert"></div>
        <div id="badunit"></div>
        <div id="offsetpercent"></div>
        <div id="calcpercent"></div>
        <div id="negwidth"></div>
        <div id="negshorthand"></div>
        <div id="duplicate"></div>
        <div id="fallback"></div>
    "#;
    let css = r#"
        #auto { outline-style: auto; }
        #double { outline-style: double; }
        #groove { outline: 4px groove red; }
        #ridge { outline-style: ridge; }
        #inset { outline-style: inset; }
        #outset { outline-style: outset; }
        #wavy { outline-style: wavy; }
        #invert { color: rgb(1, 2, 3); outline-color: invert; }
        #badunit { outline-width: 2pt; }
        #offsetpercent { outline-offset: 10%; }
        #calcpercent { outline-width: calc(2px + 10%); }
        #negwidth { outline-width: -2px; }
        #negshorthand { outline: -1px solid red; }
        #duplicate { outline: 2px 3px red; }
        #fallback {
            outline: 2px solid #ff0000;
            outline-width: -3px;
            outline-style: auto;
            outline-color: invert;
        }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");
    for selector in [
        "#auto",
        "#double",
        "#groove",
        "#ridge",
        "#inset",
        "#outset",
        "#wavy",
        "#invert",
        "#badunit",
        "#fallback",
    ] {
        assert!(
            compilation.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::UnsupportedValue
                    && diagnostic.selector.as_deref() == Some(selector)
            }),
            "missing unsupported_value diagnostic for {selector}: {:?}",
            compilation.diagnostics
        );
    }
    for selector in [
        "#offsetpercent",
        "#calcpercent",
        "#negwidth",
        "#negshorthand",
        "#duplicate",
        "#fallback",
    ] {
        assert!(
            compilation.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::InvalidValue
                    && diagnostic.selector.as_deref() == Some(selector)
            }),
            "missing invalid_value diagnostic for {selector}: {:?}",
            compilation.diagnostics
        );
    }
    assert!(
        !compilation
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == DiagnosticCode::UnsupportedProperty),
        "supported outline properties must not emit unsupported_property: {:?}",
        compilation.diagnostics
    );
    let auto = compilation.style(element(&compilation, "auto")).expect("style");
    assert_eq!(auto.outline_style, OutlineStyle::None);
    assert_eq!(auto.outline_width, 3.0);
    let double = compilation.style(element(&compilation, "double")).expect("style");
    assert_eq!(double.outline_style, OutlineStyle::None);
    let invert = compilation.style(element(&compilation, "invert")).expect("style");
    assert_eq!(invert.outline_color.to_srgba8(), [1, 2, 3, 255]);
    assert_eq!(invert.outline_style, OutlineStyle::None);
    let negwidth = compilation.style(element(&compilation, "negwidth")).expect("style");
    assert_eq!(negwidth.outline_width, 3.0);
    let negshorthand = compilation
        .style(element(&compilation, "negshorthand"))
        .expect("style");
    assert_eq!(negshorthand.outline_width, 3.0);
    assert_eq!(negshorthand.outline_style, OutlineStyle::None);
    let duplicate = compilation.style(element(&compilation, "duplicate")).expect("style");
    assert_eq!(duplicate.outline_width, 3.0);
    assert_eq!(duplicate.outline_style, OutlineStyle::None);
    let fallback = compilation.style(element(&compilation, "fallback")).expect("style");
    assert_eq!(fallback.outline_width, 2.0);
    assert_eq!(fallback.outline_style, OutlineStyle::Solid);
    assert_eq!(fallback.outline_color.to_srgba8(), [255, 0, 0, 255]);
}

#[test]
fn box_shadow_parses_inset_lists_current_color_variables_and_invalid_values() {
    let html = r#"
        <div id="mixed"></div>
        <div id="vars"></div>
        <div id="current"></div>
        <div id="trailing-inset"></div>
        <div id="negative-blur"></div>
        <div id="negative-spread"></div>
        <div id="duplicate-inset"></div>
        <div id="bad-lengths"></div>
        <div id="percent"></div>
        <div id="bad-component"></div>
        <div id="fallback"></div>
    "#;
    let css = r#"
        #mixed { box-shadow: inset 0 1px 2px 3px rgb(255, 0, 0), 4px 5px 6px 7px rgba(0, 0, 255, 0.5); }
        #vars { --shadow: inset -2px 3px 4px 1px rgb(1, 2, 3); box-shadow: var(--shadow); }
        #current { color: rgb(255, 0, 0); box-shadow: inset 0 1px 0 currentColor; }
        #trailing-inset { box-shadow: 0 1px 0 rgb(0, 255, 0) inset; }
        #negative-blur { box-shadow: 0 1px -2px black; }
        #negative-spread { box-shadow: inset 0 1px 2px -3px black; }
        #duplicate-inset { box-shadow: inset inset 0 1px 0 black; }
        #bad-lengths { box-shadow: 0; }
        #percent { box-shadow: inset 0 10% 0 red; }
        #bad-component { box-shadow: inset 0 1px 0 blur(2px); }
        #fallback { box-shadow: inset 0 0 0 4px #ff0000; box-shadow: inset 0 0 -1px #0000ff; }
    "#;
    let compilation = compile(html, &[css], &options()).expect("compile");

    let mixed = compilation.style(element(&compilation, "mixed")).expect("style");
    assert_eq!(mixed.box_shadows.len(), 2);
    assert!(mixed.box_shadows[0].inset);
    approx(mixed.box_shadows[0].offset_x, 0.0);
    approx(mixed.box_shadows[0].offset_y, 1.0);
    approx(mixed.box_shadows[0].blur, 2.0);
    approx(mixed.box_shadows[0].spread, 3.0);
    assert_eq!(mixed.box_shadows[0].color.to_srgba8(), [255, 0, 0, 255]);
    assert!(!mixed.box_shadows[1].inset);
    approx(mixed.box_shadows[1].offset_x, 4.0);
    approx(mixed.box_shadows[1].offset_y, 5.0);
    approx(mixed.box_shadows[1].blur, 6.0);
    approx(mixed.box_shadows[1].spread, 7.0);
    assert_eq!(mixed.box_shadows[1].color.to_srgba8(), [0, 0, 255, 128]);

    let vars = compilation.style(element(&compilation, "vars")).expect("style");
    assert_eq!(vars.box_shadows.len(), 1);
    assert!(vars.box_shadows[0].inset);
    approx(vars.box_shadows[0].offset_x, -2.0);
    approx(vars.box_shadows[0].offset_y, 3.0);
    approx(vars.box_shadows[0].blur, 4.0);
    approx(vars.box_shadows[0].spread, 1.0);
    assert_eq!(vars.box_shadows[0].color.to_srgba8(), [1, 2, 3, 255]);

    let current = compilation.style(element(&compilation, "current")).expect("style");
    assert_eq!(current.box_shadows.len(), 1);
    assert!(current.box_shadows[0].inset);
    assert_eq!(current.box_shadows[0].color.to_srgba8(), [255, 0, 0, 255]);

    let trailing = compilation
        .style(element(&compilation, "trailing-inset"))
        .expect("style");
    assert_eq!(trailing.box_shadows.len(), 1);
    assert!(trailing.box_shadows[0].inset);
    approx(trailing.box_shadows[0].offset_y, 1.0);
    assert_eq!(trailing.box_shadows[0].color.to_srgba8(), [0, 255, 0, 255]);

    let negative_spread = compilation
        .style(element(&compilation, "negative-spread"))
        .expect("style");
    assert_eq!(negative_spread.box_shadows.len(), 1);
    assert!(negative_spread.box_shadows[0].inset);
    approx(negative_spread.box_shadows[0].spread, -3.0);
    assert!(
        !compilation
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.selector.as_deref() == Some("#negative-spread")),
        "negative spread is valid for inset shadows: {:?}",
        compilation.diagnostics
    );

    for selector in ["#negative-blur", "#duplicate-inset", "#bad-lengths", "#percent"] {
        assert!(
            compilation.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::InvalidValue
                    && diagnostic.selector.as_deref() == Some(selector)
            }),
            "missing invalid_value diagnostic for {selector}: {:?}",
            compilation.diagnostics
        );
        let style = compilation.style(element(&compilation, &selector[1..])).expect("style");
        assert!(
            style.box_shadows.is_empty(),
            "invalid box-shadow for {selector} must be rejected: {:?}",
            style.box_shadows
        );
    }
    assert!(
        compilation.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UnsupportedValue
                && diagnostic.selector.as_deref() == Some("#bad-component")
        }),
        "missing unsupported_value diagnostic for #bad-component: {:?}",
        compilation.diagnostics
    );
    let bad_component = compilation
        .style(element(&compilation, "bad-component"))
        .expect("style");
    assert!(bad_component.box_shadows.is_empty());

    let fallback = compilation.style(element(&compilation, "fallback")).expect("style");
    assert_eq!(fallback.box_shadows.len(), 1);
    assert!(fallback.box_shadows[0].inset);
    approx(fallback.box_shadows[0].spread, 4.0);
    assert_eq!(fallback.box_shadows[0].color.to_srgba8(), [255, 0, 0, 255]);
}
