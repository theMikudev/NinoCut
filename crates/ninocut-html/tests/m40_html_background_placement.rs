//! M40 HTML gradient background-position / background-size /
//! background-repeat v1 parsing, cascade, shorthand, and diagnostics.

use ninocut_html::style::{
    BackgroundEdge, BackgroundPosition, BackgroundPositionComponent, BackgroundRepeat,
    BackgroundSize, Dimension,
};
use ninocut_html::{compile, Compilation, CompileOptions, DiagnosticCode, NodeId, Size};

fn options() -> CompileOptions {
    CompileOptions {
        viewport: Size::new(400.0, 300.0),
        root_font_size: 16.0,
        include_document_styles: true,
        max_elements: 10_000,
    }
}

fn compile_with(html: &str, css: &str) -> Compilation {
    compile(html, &[css], &options()).expect("compile")
}

fn element(compilation: &Compilation, id: &str) -> NodeId {
    compilation
        .element_by_scene_id(&format!("html:{id}"))
        .unwrap_or_else(|| panic!("missing element html:{id}"))
}

fn style(compilation: &Compilation, id: &str) -> ninocut_html::ComputedStyle {
    compilation
        .style(element(compilation, id))
        .expect("style")
        .clone()
}

fn approx(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= 1.0e-4,
        "expected {expected}, got {actual}"
    );
}

fn relative_percent(position: BackgroundPosition, x: f32, y: f32) {
    match (position.x, position.y) {
        (
            BackgroundPositionComponent::Relative(Dimension::Percent(px)),
            BackgroundPositionComponent::Relative(Dimension::Percent(py)),
        ) => {
            approx(px, x);
            approx(py, y);
        }
        other => panic!("expected relative percentages, got {other:?}"),
    }
}

fn has_code(compilation: &Compilation, code: DiagnosticCode) -> bool {
    compilation.diagnostics.iter().any(|diagnostic| diagnostic.code == code)
}

#[test]
fn background_placement_defaults_and_non_inheritance() {
    let compilation = compile_with(
        r#"<div id="parent" style="background-color:#112233;background-image:linear-gradient(#ff0000,#0000ff);background-position:right 10px bottom 20px;background-size:30px 20px;background-repeat:repeat-x"><div id="child" style="width:10px;height:10px"></div></div>"#,
        "",
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    let parent = style(&compilation, "parent");
    assert_eq!(parent.background_repeat, BackgroundRepeat::RepeatX);
    match parent.background_position.x {
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Right,
            offset: Dimension::Px(value),
        } => approx(value, 10.0),
        other => panic!("unexpected x {other:?}"),
    }
    match parent.background_position.y {
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Bottom,
            offset: Dimension::Px(value),
        } => approx(value, 20.0),
        other => panic!("unexpected y {other:?}"),
    }
    assert_eq!(
        parent.background_size,
        BackgroundSize::Explicit {
            width: Some(Dimension::Px(30.0)),
            height: Some(Dimension::Px(20.0)),
        }
    );
    let child = style(&compilation, "child");
    assert_eq!(child.background_position, BackgroundPosition::default());
    assert_eq!(child.background_size, BackgroundSize::Auto);
    assert_eq!(child.background_repeat, BackgroundRepeat::Repeat);
    assert_eq!(
        child.background_image,
        ninocut_html::BackgroundImage::None
    );
    assert_eq!(child.background_color.to_srgba8(), [0, 0, 0, 0]);
    relative_percent(BackgroundPosition::default(), 0.0, 0.0);
}

#[test]
fn background_position_longhand_supports_keywords_lengths_percentages_and_calc() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div><div id="e"></div><div id="f"></div>"#,
        r#"
        #a { background-position: left top; }
        #b { background-position: right 10px bottom 20px; }
        #c { background-position: center; }
        #d { background-position: 10% 20px; }
        #e { background-position: calc(50% + 4px) center; }
        #f { background-position: top left; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    relative_percent(style(&compilation, "a").background_position, 0.0, 0.0);
    relative_percent(style(&compilation, "c").background_position, 0.5, 0.5);
    relative_percent(style(&compilation, "f").background_position, 0.0, 0.0);

    let b = style(&compilation, "b").background_position;
    assert!(matches!(
        b.x,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Right,
            offset: Dimension::Px(value)
        } if (value - 10.0).abs() <= 1.0e-4
    ));
    assert!(matches!(
        b.y,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Bottom,
            offset: Dimension::Px(value)
        } if (value - 20.0).abs() <= 1.0e-4
    ));

    let d = style(&compilation, "d").background_position;
    match (d.x, d.y) {
        (
            BackgroundPositionComponent::Relative(Dimension::Percent(px)),
            BackgroundPositionComponent::Relative(Dimension::Px(py)),
        ) => {
            approx(px, 0.1);
            approx(py, 20.0);
        }
        other => panic!("unexpected d {other:?}"),
    }
    let e = style(&compilation, "e").background_position;
    match (e.x, e.y) {
        (
            BackgroundPositionComponent::Relative(Dimension::Calc { px, percent }),
            BackgroundPositionComponent::Relative(Dimension::Percent(py)),
        ) => {
            approx(px, 4.0);
            approx(percent, 0.5);
            approx(py, 0.5);
        }
        other => panic!("unexpected e {other:?}"),
    }
}

#[test]
fn background_position_edge_offsets_support_percentages_calc_and_three_values() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div>"#,
        r#"
        #a { background-position: left 10% top calc(20% + 2px); }
        #b { background-position: right 10px bottom; }
        #c { background-position: 10px left; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    let a = style(&compilation, "a").background_position;
    assert!(matches!(
        a.x,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Left,
            offset: Dimension::Percent(fraction)
        } if (fraction - 0.1).abs() <= 1.0e-4
    ));
    assert!(matches!(
        a.y,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Top,
            offset: Dimension::Calc { px, percent }
        } if (px - 2.0).abs() <= 1.0e-4 && (percent - 0.2).abs() <= 1.0e-4
    ));
    let b = style(&compilation, "b").background_position;
    assert!(matches!(
        b.x,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Right,
            offset: Dimension::Px(value)
        } if (value - 10.0).abs() <= 1.0e-4
    ));
    assert!(matches!(
        b.y,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Bottom,
            offset: Dimension::Px(value)
        } if value.abs() <= 1.0e-4
    ));
    // Two-value syntax: a value followed by a horizontal keyword is the
    // vertical coordinate, with the keyword assigned to the horizontal axis.
    let c = style(&compilation, "c").background_position;
    match (c.x, c.y) {
        (
            BackgroundPositionComponent::Relative(Dimension::Percent(px)),
            BackgroundPositionComponent::Relative(Dimension::Px(py)),
        ) => {
            approx(px, 0.0);
            approx(py, 10.0);
        }
        other => panic!("unexpected c {other:?}"),
    }
}

#[test]
fn background_size_longhand_supports_keywords_explicit_dimensions_and_calc() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div><div id="e"></div><div id="f"></div>"#,
        r#"
        #a { background-size: cover; }
        #b { background-size: contain; }
        #c { background-size: 50% 25px; }
        #d { background-size: 100px; }
        #e { background-size: auto 40px; }
        #f { background-size: calc(50% - 4px) auto; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    assert_eq!(style(&compilation, "a").background_size, BackgroundSize::Cover);
    assert_eq!(style(&compilation, "b").background_size, BackgroundSize::Contain);
    assert_eq!(
        style(&compilation, "c").background_size,
        BackgroundSize::Explicit {
            width: Some(Dimension::Percent(0.5)),
            height: Some(Dimension::Px(25.0)),
        }
    );
    assert_eq!(
        style(&compilation, "d").background_size,
        BackgroundSize::Explicit {
            width: Some(Dimension::Px(100.0)),
            height: None,
        }
    );
    assert_eq!(
        style(&compilation, "e").background_size,
        BackgroundSize::Explicit {
            width: None,
            height: Some(Dimension::Px(40.0)),
        }
    );
    match style(&compilation, "f").background_size {
        BackgroundSize::Explicit {
            width: Some(Dimension::Calc { px, percent }),
            height: None,
        } => {
            approx(px, -4.0);
            approx(percent, 0.5);
        }
        other => panic!("unexpected f size {other:?}"),
    }
    let auto = compile_with(
        r#"<div id="auto" style="background-size:auto"></div>"#,
        "",
    );
    assert_eq!(style(&auto, "auto").background_size, BackgroundSize::Auto);
}

#[test]
fn background_repeat_longhand_keywords_and_defaults() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div><div id="e"></div>"#,
        r#"
        #a { background-repeat: repeat; }
        #b { background-repeat: repeat-x; }
        #c { background-repeat: repeat-y; }
        #d { background-repeat: no-repeat; }
        #e { background-repeat: repeat-x; background: #112233; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    assert_eq!(style(&compilation, "a").background_repeat, BackgroundRepeat::Repeat);
    assert_eq!(style(&compilation, "b").background_repeat, BackgroundRepeat::RepeatX);
    assert_eq!(style(&compilation, "c").background_repeat, BackgroundRepeat::RepeatY);
    assert_eq!(style(&compilation, "d").background_repeat, BackgroundRepeat::NoRepeat);
    let reset = style(&compilation, "e");
    assert_eq!(reset.background_repeat, BackgroundRepeat::Repeat);
    assert_eq!(reset.background_position, BackgroundPosition::default());
    assert_eq!(reset.background_size, BackgroundSize::Auto);
}

#[test]
fn background_shorthand_parses_position_size_repeat_and_color_fallback() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div>"#,
        r#"
        #a { background: linear-gradient(90deg,#ff0000,#0000ff) center / cover no-repeat #112233; }
        #b { background: #112233 right 10px bottom 20px / 50% 20px repeat-x; }
        #c { background: radial-gradient(circle at 0% 42%, rgba(185,200,235,0.55) 0%, rgba(0,0,0,0) 62%), #050608; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    let a = style(&compilation, "a");
    relative_percent(a.background_position, 0.5, 0.5);
    assert_eq!(a.background_size, BackgroundSize::Cover);
    assert_eq!(a.background_repeat, BackgroundRepeat::NoRepeat);
    assert_eq!(a.background_color.to_srgba8(), [17, 34, 51, 255]);
    assert!(matches!(
        a.background_image,
        ninocut_html::BackgroundImage::LinearGradient(_)
    ));

    let b = style(&compilation, "b");
    assert!(matches!(
        b.background_position.x,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Right,
            offset: Dimension::Px(_)
        }
    ));
    assert_eq!(
        b.background_size,
        BackgroundSize::Explicit {
            width: Some(Dimension::Percent(0.5)),
            height: Some(Dimension::Px(20.0)),
        }
    );
    assert_eq!(b.background_repeat, BackgroundRepeat::RepeatX);
    assert_eq!(b.background_color.to_srgba8(), [17, 34, 51, 255]);
    assert_eq!(b.background_image, ninocut_html::BackgroundImage::None);

    let c = style(&compilation, "c");
    assert_eq!(c.background_position, BackgroundPosition::default());
    assert_eq!(c.background_size, BackgroundSize::Auto);
    assert_eq!(c.background_repeat, BackgroundRepeat::Repeat);
    assert_eq!(c.background_color.to_srgba8(), [5, 6, 8, 255]);
    assert!(matches!(
        c.background_image,
        ninocut_html::BackgroundImage::RadialGradient(_)
    ));
}

#[test]
fn background_shorthand_compact_slash_and_order_variants() {
    let compilation = compile_with(
        r#"<div id="a"></div><div id="b"></div><div id="c"></div>"#,
        r#"
        #a { background: #ff0000 center/cover; }
        #b { background: no-repeat right 4px bottom 6px / 40px 20px linear-gradient(90deg,#ff0000,#0000ff); }
        #c { background: linear-gradient(90deg,#ff0000,#0000ff) 10px 20px / calc(50% + 2px) auto repeat-y; }
        "#,
    );
    assert!(
        compilation.diagnostics.is_empty(),
        "{:?}",
        compilation.diagnostics
    );
    let a = style(&compilation, "a");
    assert_eq!(a.background_color.to_srgba8(), [255, 0, 0, 255]);
    assert_eq!(a.background_size, BackgroundSize::Cover);
    relative_percent(a.background_position, 0.5, 0.5);

    let b = style(&compilation, "b");
    assert_eq!(b.background_repeat, BackgroundRepeat::NoRepeat);
    assert!(matches!(
        b.background_image,
        ninocut_html::BackgroundImage::LinearGradient(_)
    ));
    assert!(matches!(
        b.background_position.x,
        BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Right,
            offset: Dimension::Px(4.0)
        }
    ));
    assert_eq!(
        b.background_size,
        BackgroundSize::Explicit {
            width: Some(Dimension::Px(40.0)),
            height: Some(Dimension::Px(20.0)),
        }
    );

    let c = style(&compilation, "c");
    assert_eq!(c.background_repeat, BackgroundRepeat::RepeatY);
    match (c.background_position.x, c.background_size) {
        (
            BackgroundPositionComponent::Relative(Dimension::Px(px)),
            BackgroundSize::Explicit {
                width: Some(Dimension::Calc { px: size_px, percent }),
                height: None,
            },
        ) => {
            approx(px, 10.0);
            approx(size_px, 2.0);
            approx(percent, 0.5);
        }
        other => panic!("unexpected c {other:?}"),
    }
}

#[test]
fn background_placement_invalid_and_unsupported_values_are_typed() {
    let compilation = compile_with(
        r#"<div id="a"></div>"#,
        r#"
        #a { background-position: left right; }
        "#,
    );
    assert!(has_code(&compilation, DiagnosticCode::InvalidValue));
    assert!(!has_code(&compilation, DiagnosticCode::UnsupportedValue));

    let compilation = compile_with(
        r#"<div id="a"></div>"#,
        r#"
        #a { background-position: diagonal; }
        "#,
    );
    assert!(has_code(&compilation, DiagnosticCode::UnsupportedValue));

    for css in [
        "#a { background-size: -10px; }",
        "#a { background-size: 50% -5px; }",
        "#a { background-size: -50%; }",
        "#a { background-size: calc(-10px); }",
        "#a { background-size: cover 50%; }",
        "#a { background-position: 1px 2px 3px 4px 5px; }",
        "#a { background-position: left 10px right 20px; }",
    ] {
        let compilation = compile_with(r#"<div id="a"></div>"#, css);
        assert!(
            has_code(&compilation, DiagnosticCode::InvalidValue),
            "expected invalid value for {css}: {:?}",
            compilation.diagnostics
        );
    }

    for css in [
        "#a { background-size: stretch; }",
        "#a { background-position: beyond; }",
        "#a { background-repeat: space; }",
        "#a { background-repeat: round; }",
        "#a { background-repeat: repeat no-repeat; }",
        "#a { background: url(image.png); }",
        "#a { background: linear-gradient(#ff0000,#0000ff) url(image.png); }",
    ] {
        let compilation = compile_with(r#"<div id="a"></div>"#, css);
        assert!(
            has_code(&compilation, DiagnosticCode::UnsupportedValue),
            "expected unsupported value for {css}: {:?}",
            compilation.diagnostics
        );
    }

    let multiple = compile_with(
        r#"<div id="a"></div>"#,
        "#a { background: linear-gradient(#ff0000,#0000ff), radial-gradient(#ff0000,#0000ff); }",
    );
    assert!(has_code(&multiple, DiagnosticCode::UnsupportedValue));
    assert!(multiple
        .diagnostics
        .with_code(DiagnosticCode::UnsupportedValue)
        .any(|diagnostic| diagnostic
            .message
            .contains("multiple background image layers")));

    let early_color = compile_with(
        r#"<div id="a"></div>"#,
        "#a { background: #112233, radial-gradient(#ff0000,#0000ff); }",
    );
    assert!(has_code(&early_color, DiagnosticCode::InvalidValue));
    assert!(early_color
        .diagnostics
        .with_code(DiagnosticCode::InvalidValue)
        .any(|diagnostic| diagnostic.message.contains("final layer")));

    let bad_slash = compile_with(
        r#"<div id="a"></div>"#,
        "#a { background: linear-gradient(#ff0000,#0000ff) center /; }",
    );
    assert!(has_code(&bad_slash, DiagnosticCode::InvalidValue));
    let missing_position = compile_with(
        r#"<div id="a"></div>"#,
        "#a { background: linear-gradient(#ff0000,#0000ff) / cover; }",
    );
    assert!(has_code(&missing_position, DiagnosticCode::InvalidValue));
}
