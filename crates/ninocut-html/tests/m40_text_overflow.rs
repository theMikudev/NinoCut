//! M40 CSS `text-overflow` v1: non-inherited `clip`/`ellipsis` keyword parsing
//! and typed diagnostics, cascade/specificity/!important/var()/forced states,
//! computed serde compatibility, unchanged layout geometry, and deterministic
//! single-line `plan_text_overflow` fitting, truncation, tolerance, multi-fragment,
//! UTF-8 boundary, and non-finite fallbacks.

use ninocut_core::Rect;
use ninocut_html::layout::{
    plan_text_overflow, DeterministicTextMeasurer, TextMeasurer, TextMetrics,
    TextOverflowEllipsis, TextOverflowFragment, TEXT_OVERFLOW_ELLIPSIS,
};
use ninocut_html::style::{
    BackgroundEdge, BackgroundPosition, BackgroundPositionComponent, Dimension, TextStyle as HtmlTextStyle,
};
use ninocut_html::{
    compile, compile_with_states, is_supported_property, parse_declared_value, BoxId, BoxKind,
    Compilation, CompileOptions, ComputedStyle, Diagnostic, DiagnosticCode, ForcedStates,
    InteractionState, LayoutBox, NodeId, PropertyId, PropertyValue, Size, TextOverflow,
    ValueContext, ValueErrorKind,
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

fn parse_text_overflow(input: &str, context: ValueContext) -> TextOverflow {
    match parse_declared_value(PropertyId::TextOverflow, input, context) {
        Ok(PropertyValue::TextOverflow(value)) => value,
        Ok(other) => panic!("expected text-overflow for {input:?}, got {other:?}"),
        Err(error) => panic!("expected valid text-overflow {input:?}, got {error}"),
    }
}

fn assert_text_overflow(compilation: &Compilation, id: &str, expected: TextOverflow) {
    let actual = style(compilation, id).text_overflow;
    assert_eq!(actual, expected, "html:{id}");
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
            let lines = layout_box
                .text
                .as_ref()
                .map(|run| {
                    run.lines
                        .iter()
                        .map(|line| format!("{}@{:?}", line.text, line.rect))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            format!(
                "{label}|{kind}|content={:?}|padding={:?}|border={:?}|margin={:?}|fragments={:?}|text={:?}|lines={lines:?}",
                layout_box.content,
                layout_box.padding,
                layout_box.border,
                layout_box.margin,
                layout_box.fragments,
                layout_box.text.as_ref().map(|run| run.text.as_str()),
            )
        })
        .collect()
}

fn plan_style() -> HtmlTextStyle {
    let mut style = ComputedStyle::initial().text_style();
    style.font_size = 10.0;
    style.line_height = 12.0;
    style.letter_spacing = 0.0;
    style.word_spacing = 0.0;
    style.text_indent = 0.0;
    style
}

fn fragment<'a>(text: &'a str, x: f32, style: &'a HtmlTextStyle) -> TextOverflowFragment<'a> {
    TextOverflowFragment { text, x, style }
}

fn content_rect(width: f32) -> Rect {
    Rect::new(0.0, 0.0, width, 12.0)
}

struct WideEllipsisMeasurer;

impl TextMeasurer for WideEllipsisMeasurer {
    fn measure(&self, text: &str, style: &HtmlTextStyle) -> TextMetrics {
        let width = if text == TEXT_OVERFLOW_ELLIPSIS {
            10.0
        } else {
            text.chars().count() as f32 * 2.0
        };
        TextMetrics {
            width,
            height: style.font_size * 1.2,
            ascent: style.font_size * 0.8,
            descent: style.font_size * 0.2,
        }
    }
}

#[test]
fn text_overflow_parses_keywords_and_reports_typed_diagnostics() {
    assert!(is_supported_property("text-overflow"));
    assert_eq!(
        PropertyId::from_name("text-overflow"),
        Some(PropertyId::TextOverflow)
    );
    assert_eq!(PropertyId::TextOverflow.as_str(), "text-overflow");

    let default = ValueContext::default();
    for (input, expected) in [
        ("clip", TextOverflow::Clip),
        ("CLIP", TextOverflow::Clip),
        ("Clip", TextOverflow::Clip),
        ("  clip  ", TextOverflow::Clip),
        ("ellipsis", TextOverflow::Ellipsis),
        ("ELLIPSIS", TextOverflow::Ellipsis),
        ("Ellipsis", TextOverflow::Ellipsis),
        ("  eLlIpSiS  ", TextOverflow::Ellipsis),
    ] {
        assert_eq!(parse_text_overflow(input, default), expected, "{input:?}");
    }

    for input in [
        "",
        "   ",
        "12px",
        "clip / ellipsis",
        "clip ellipsis extra",
        "clip !important",
    ] {
        let error = parse_declared_value(PropertyId::TextOverflow, input, default)
            .expect_err(&format!("expected invalid text-overflow {input:?}"));
        assert_eq!(error.kind, ValueErrorKind::Invalid, "{input:?}: {error}");
        assert_eq!(error.property, "text-overflow", "{input:?}");
        assert!(
            error.message.contains("text-overflow keyword"),
            "{input:?}: {:?}",
            error.message
        );
    }

    for (input, message_part) in [
        (
            "clip ellipsis",
            "two-value text-overflow is outside the supported subset",
        ),
        (
            "ellipsis clip",
            "two-value text-overflow is outside the supported subset",
        ),
        (
            "inherit",
            "text-overflow: inherit CSS-wide keyword is outside the supported subset",
        ),
        ("initial", "CSS-wide keyword is outside the supported subset"),
        ("unset", "CSS-wide keyword is outside the supported subset"),
        ("revert", "CSS-wide keyword is outside the supported subset"),
        (
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        ("fade", "text-overflow: fade is outside the supported subset"),
        ("calc(1px)", "() is outside the supported subset"),
        ("min(1px, 2px)", "() is outside the supported subset"),
        ("var(--x)", "() is outside the supported subset"),
    ] {
        let error = parse_declared_value(PropertyId::TextOverflow, input, default)
            .expect_err(&format!("expected unsupported text-overflow {input:?}"));
        assert_eq!(
            error.kind,
            ValueErrorKind::Unsupported,
            "{input:?}: {error}"
        );
        assert_eq!(error.property, "text-overflow", "{input:?}");
        assert!(
            error.message.contains(message_part),
            "{input:?}: expected message containing {message_part:?}, got {:?}",
            error.message
        );
    }
}

#[test]
fn text_overflow_diagnostics_are_typed_and_fall_back_to_prior_values() {
    let invalid_cases = [
        ("invalid-number", "12px", "expected a text-overflow keyword"),
        (
            "invalid-multi",
            "clip ellipsis extra",
            "expected a single text-overflow keyword",
        ),
        (
            "invalid-slash",
            "clip / ellipsis",
            "expected a single text-overflow keyword",
        ),
    ];
    let unsupported_cases = [
        (
            "unsupported-two",
            "clip ellipsis",
            "two-value text-overflow is outside the supported subset",
        ),
        (
            "unsupported-two-reverse",
            "ellipsis clip",
            "two-value text-overflow is outside the supported subset",
        ),
        (
            "unsupported-inherit",
            "inherit",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-initial",
            "initial",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-unset",
            "unset",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-revert",
            "revert",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-revert-layer",
            "revert-layer",
            "CSS-wide keyword is outside the supported subset",
        ),
        (
            "unsupported-fade",
            "fade",
            "text-overflow: fade is outside the supported subset",
        ),
        (
            "unsupported-calc",
            "calc(1px)",
            "() is outside the supported subset",
        ),
        (
            "unsupported-min",
            "min(1px, 2px)",
            "() is outside the supported subset",
        ),
    ];
    let mut markup = String::from(
        "<div id=\"inline-bad\" style=\"text-overflow: ellipsis; text-overflow: 2px\"></div>\n",
    );
    let mut css = String::from("html, body { margin: 0; }\n");
    for (id, value, _) in invalid_cases.iter().chain(unsupported_cases.iter()) {
        markup.push_str(&format!("<div id=\"{id}\"></div>\n"));
        css.push_str(&format!(
            "#{id} {{ text-overflow: ellipsis; text-overflow: {value}; }}\n"
        ));
    }
    css.push_str(
        "#fallthrough { text-overflow: ellipsis; text-overflow: inherit; text-overflow: clip; }\n",
    );
    markup.push_str("<div id=\"fallthrough\"></div>\n");
    let compilation = compile_html(&markup, &css);
    assert!(
        !compilation
            .diagnostics
            .contains_code(DiagnosticCode::UnsupportedProperty),
        "text-overflow must be recognized as supported: {:?}",
        compilation.diagnostics.as_slice()
    );

    for (id, _, message_part) in invalid_cases.iter() {
        let selector = format!("#{id}");
        let diagnostic = diagnostic_for(&compilation, &selector);
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::InvalidValue,
            "{diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains(message_part),
            "{selector}: expected message containing {message_part:?}, got {:?}",
            diagnostic.message
        );
        assert!(diagnostic.location.is_some(), "{diagnostic:?}");
        assert!(diagnostic.element.is_some(), "{diagnostic:?}");
        assert_text_overflow(&compilation, id, TextOverflow::Ellipsis);
    }
    for (id, _, message_part) in unsupported_cases.iter() {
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
        assert_text_overflow(&compilation, id, TextOverflow::Ellipsis);
    }

    let inline = diagnostic_for(&compilation, "inline style");
    assert_eq!(inline.code, DiagnosticCode::InvalidValue, "{inline:?}");
    assert!(
        inline.message.contains("expected a text-overflow keyword"),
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
    assert_text_overflow(&compilation, "inline-bad", TextOverflow::Ellipsis);

    let fallthrough = diagnostic_for(&compilation, "#fallthrough");
    assert_eq!(
        fallthrough.code,
        DiagnosticCode::UnsupportedValue,
        "{fallthrough:?}"
    );
    assert_text_overflow(&compilation, "fallthrough", TextOverflow::Clip);
}

#[test]
fn text_overflow_is_non_inherited_cascades_and_uses_forced_states() {
    let html = r#"
        <div id="parent"><div id="child"></div></div>
        <div id="duplicate"></div>
        <div id="important"></div>
        <div id="specificity"></div>
        <div id="var-ellipsis"></div>
        <div id="var-fallback"></div>
        <div id="inline" style="text-overflow: ellipsis"></div>
        <div id="state"><div id="state-child"></div></div>
    "#;
    let css = r#"
        html, body { margin: 0; }
        #parent { text-overflow: ellipsis; }
        #duplicate { text-overflow: ellipsis; text-overflow: clip; }
        #important { text-overflow: clip !important; }
        #important { text-overflow: ellipsis; }
        #specificity { text-overflow: ellipsis; }
        div#specificity { text-overflow: clip; }
        #var-ellipsis { --v: ellipsis; text-overflow: var(--v); }
        #var-fallback { text-overflow: var(--missing, ellipsis); }
        #inline { text-overflow: clip; }
        #state { text-overflow: clip; }
        #state:hover { text-overflow: ellipsis; }
        #state:focus { text-overflow: ellipsis; }
        #state:active { text-overflow: clip; }
    "#;
    let compilation = compile_html(html, css);
    assert!(
        compilation.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        compilation.diagnostics.as_slice()
    );

    assert_eq!(ComputedStyle::initial().text_overflow, TextOverflow::Clip);
    assert_eq!(ComputedStyle::default().text_overflow, TextOverflow::Clip);
    assert_text_overflow(&compilation, "parent", TextOverflow::Ellipsis);
    assert_text_overflow(&compilation, "child", TextOverflow::Clip);
    assert_text_overflow(&compilation, "duplicate", TextOverflow::Clip);
    assert_text_overflow(&compilation, "important", TextOverflow::Clip);
    assert_text_overflow(&compilation, "specificity", TextOverflow::Clip);
    assert_text_overflow(&compilation, "var-ellipsis", TextOverflow::Ellipsis);
    assert_text_overflow(&compilation, "var-fallback", TextOverflow::Ellipsis);
    assert_text_overflow(&compilation, "inline", TextOverflow::Ellipsis);
    assert_text_overflow(&compilation, "state", TextOverflow::Clip);
    assert_text_overflow(&compilation, "state-child", TextOverflow::Clip);

    let inherited = ComputedStyle::inherited_from(style(&compilation, "parent"));
    assert_eq!(inherited.text_overflow, TextOverflow::Clip);

    for (state, expected) in [
        (InteractionState::Hover, TextOverflow::Ellipsis),
        (InteractionState::Focus, TextOverflow::Ellipsis),
        (InteractionState::Active, TextOverflow::Clip),
    ] {
        let mut forced = ForcedStates::new();
        forced.insert_state("state", state);
        let forced_compilation = compile_html_states(html, css, &forced);
        assert!(
            forced_compilation.diagnostics.is_empty(),
            "unexpected {state:?} diagnostics: {:?}",
            forced_compilation.diagnostics.as_slice()
        );
        assert_text_overflow(&forced_compilation, "state", expected);
        assert_text_overflow(&forced_compilation, "state-child", TextOverflow::Clip);
        assert_text_overflow(&forced_compilation, "parent", TextOverflow::Ellipsis);
    }
}

#[test]
fn text_overflow_computed_style_serde_defaults_missing_field_to_clip() {
    let initial = ComputedStyle::initial();
    assert_eq!(initial.text_overflow, TextOverflow::Clip);
    for (value, expected) in [
        (TextOverflow::Clip, "\"clip\""),
        (TextOverflow::Ellipsis, "\"ellipsis\""),
    ] {
        let json = serde_json::to_string(&value).expect("serialize text-overflow");
        assert_eq!(json, expected);
        let roundtrip: TextOverflow =
            serde_json::from_str(&json).expect("deserialize text-overflow");
        assert_eq!(roundtrip, value);
    }

    let mut ellipsis = initial.clone();
    ellipsis.text_overflow = TextOverflow::Ellipsis;
    // Use edge background-position components so the full ComputedStyle JSON
    // roundtrip is not masked by the pre-existing internally tagged
    // BackgroundPosition/Dimension "kind" key collision.
    ellipsis.background_position = BackgroundPosition {
        x: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Left,
            offset: Dimension::Px(0.0),
        },
        y: BackgroundPositionComponent::Edge {
            edge: BackgroundEdge::Top,
            offset: Dimension::Px(0.0),
        },
    };
    let value = serde_json::to_value(&ellipsis).expect("serialize ellipsis style");
    assert_eq!(
        value.get("text_overflow").and_then(serde_json::Value::as_str),
        Some("ellipsis")
    );
    let mut object = value
        .as_object()
        .expect("computed style serializes as an object")
        .clone();
    object.remove("text_overflow");
    let restored: ComputedStyle = serde_json::from_value(serde_json::Value::Object(object))
        .expect("deserialize style without text_overflow");
    assert_eq!(restored.text_overflow, TextOverflow::Clip);
    let mut expected = ellipsis.clone();
    expected.text_overflow = TextOverflow::Clip;
    assert_eq!(restored, expected);
}

#[test]
fn text_overflow_ellipsis_keeps_layout_geometry_and_text_unchanged() {
    let html = r#"
        <div id="target" class="box"><span id="lead">lead</span><span id="tail">tail-text-overflow</span></div>
        <div id="after"></div>
    "#;
    let base_css = r#"
        html, body { margin: 0; }
        .box { width: 76px; height: 30px; padding: 4px; border: 2px solid #000000; font-family: 'Noto Sans'; font-size: 16px; line-height: 22px; overflow: hidden; white-space: nowrap; }
        #after { width: 76px; height: 20px; }
    "#;
    let default = compile_html(html, base_css);
    let clip = compile_html(html, &format!("{base_css}\n.box {{ text-overflow: clip; }}\n"));
    let ellipsis = compile_html(
        html,
        &format!("{base_css}\n.box {{ text-overflow: ellipsis; }}\n"),
    );
    for compilation in [&default, &clip, &ellipsis] {
        assert!(
            compilation.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            compilation.diagnostics.as_slice()
        );
    }

    assert_text_overflow(&default, "target", TextOverflow::Clip);
    assert_text_overflow(&clip, "target", TextOverflow::Clip);
    assert_text_overflow(&ellipsis, "target", TextOverflow::Ellipsis);
    assert_text_overflow(&ellipsis, "lead", TextOverflow::Clip);
    assert_text_overflow(&ellipsis, "tail", TextOverflow::Clip);

    assert_eq!(layout_box(&ellipsis, "target").content.width, 76.0);
    assert_eq!(layout_box(&ellipsis, "target").content.height, 30.0);
    assert_eq!(
        layout_signature(&default),
        layout_signature(&clip),
        "explicit clip must keep identical layout geometry"
    );
    assert_eq!(
        layout_signature(&clip),
        layout_signature(&ellipsis),
        "ellipsis must keep identical layout geometry and untruncated layout lines"
    );
    let tail_run = ellipsis
        .layout
        .iter()
        .filter_map(|(_, layout_box)| layout_box.text.as_ref())
        .find(|run| run.text.contains("tail-text-overflow"))
        .expect("tail text run");
    assert!(
        tail_run
            .lines
            .iter()
            .any(|line| line.text.contains("tail-text-overflow")),
        "layout line text must stay untruncated: {:?}",
        tail_run.lines
    );
}

#[test]
fn plan_text_overflow_keeps_fitting_text_and_truncates_longest_prefix() {
    let style = plan_style();
    let measurer = DeterministicTextMeasurer::default();
    let ellipsis = TextOverflowEllipsis {
        fragment_index: 0,
        x: 15.0,
        width: 5.0,
    };

    let fits = plan_text_overflow(
        &[fragment("abcdef", 0.0, &style)],
        content_rect(30.0),
        &measurer,
    );
    assert_eq!(fits.kept_bytes, vec![6]);
    assert!(!fits.overflowing);
    assert!(fits.ellipsis.is_none());

    let tolerance_fit = plan_text_overflow(
        &[fragment("abcde", 0.0, &style)],
        content_rect(25.005),
        &measurer,
    );
    assert_eq!(tolerance_fit.kept_bytes, vec![5]);
    assert!(!tolerance_fit.overflowing);
    assert!(tolerance_fit.ellipsis.is_none());

    let tolerance_overflow = plan_text_overflow(
        &[fragment("abcde", 0.0, &style)],
        content_rect(24.98),
        &measurer,
    );
    assert_eq!(tolerance_overflow.kept_bytes, vec![3]);
    assert!(tolerance_overflow.overflowing);
    assert_eq!(tolerance_overflow.ellipsis, Some(ellipsis));

    let truncated = plan_text_overflow(
        &[fragment("abcdef", 0.0, &style)],
        content_rect(20.0),
        &measurer,
    );
    assert_eq!(truncated.kept_bytes, vec![3]);
    assert!(truncated.overflowing);
    assert_eq!(truncated.ellipsis, Some(ellipsis));

    let utf8 = plan_text_overflow(
        &[fragment("ééé", 0.0, &style)],
        content_rect(12.0),
        &measurer,
    );
    assert_eq!(utf8.kept_bytes, vec![2]);
    assert!(utf8.overflowing);
    assert_eq!(
        utf8.ellipsis,
        Some(TextOverflowEllipsis {
            fragment_index: 0,
            x: 5.0,
            width: 5.0,
        })
    );

    let empty = plan_text_overflow(&[], content_rect(0.0), &measurer);
    assert!(empty.kept_bytes.is_empty());
    assert!(!empty.overflowing);
    assert!(empty.ellipsis.is_none());
}

#[test]
fn plan_text_overflow_falls_back_when_ellipsis_does_not_fit() {
    let style = plan_style();
    let measurer = DeterministicTextMeasurer::default();

    let none = plan_text_overflow(
        &[fragment("abcdef", 0.0, &style)],
        content_rect(4.0),
        &measurer,
    );
    assert_eq!(none.kept_bytes, vec![0]);
    assert!(none.overflowing);
    assert!(none.ellipsis.is_none());

    let wide = WideEllipsisMeasurer;
    let prefix_only = plan_text_overflow(
        &[fragment("abcdef", 0.0, &style)],
        content_rect(5.0),
        &wide,
    );
    assert_eq!(prefix_only.kept_bytes, vec![2]);
    assert!(prefix_only.overflowing);
    assert!(prefix_only.ellipsis.is_none());

    let past_right = plan_text_overflow(
        &[fragment("abcdef", 10.0, &style)],
        content_rect(5.0),
        &measurer,
    );
    assert_eq!(past_right.kept_bytes, vec![0]);
    assert!(past_right.overflowing);
    assert!(past_right.ellipsis.is_none());
}

#[test]
fn plan_text_overflow_handles_multiple_fragments_in_order() {
    let style = plan_style();
    let measurer = DeterministicTextMeasurer::default();

    let multi = plan_text_overflow(
        &[
            fragment("ab", 0.0, &style),
            fragment("cdef", 15.0, &style),
        ],
        content_rect(25.0),
        &measurer,
    );
    assert_eq!(multi.kept_bytes, vec![2, 1]);
    assert!(multi.overflowing);
    assert_eq!(
        multi.ellipsis,
        Some(TextOverflowEllipsis {
            fragment_index: 1,
            x: 20.0,
            width: 5.0,
        })
    );

    let later = plan_text_overflow(
        &[
            fragment("abcdef", 0.0, &style),
            fragment("gh", 30.0, &style),
        ],
        content_rect(20.0),
        &measurer,
    );
    assert_eq!(later.kept_bytes, vec![3, 0]);
    assert!(later.overflowing);
    assert_eq!(
        later.ellipsis,
        Some(TextOverflowEllipsis {
            fragment_index: 0,
            x: 15.0,
            width: 5.0,
        })
    );
}

#[test]
fn plan_text_overflow_leaves_fragments_unchanged_on_non_finite_inputs() {
    let style = plan_style();
    let measurer = DeterministicTextMeasurer::default();

    for fragments in [
        [fragment("abcdef", f32::NAN, &style)],
        [fragment("abcdef", f32::INFINITY, &style)],
        [fragment("abcdef", f32::NEG_INFINITY, &style)],
    ] {
        let plan = plan_text_overflow(&fragments, content_rect(10.0), &measurer);
        assert_eq!(plan.kept_bytes, vec![6]);
        assert!(!plan.overflowing);
        assert!(plan.ellipsis.is_none());
    }

    for content in [
        Rect::new(0.0, 0.0, f32::NAN, 12.0),
        Rect::new(0.0, 0.0, f32::INFINITY, 12.0),
        Rect::new(0.0, f32::NAN, 10.0, 12.0),
        Rect::new(0.0, 0.0, 10.0, f32::INFINITY),
    ] {
        let plan = plan_text_overflow(&[fragment("abcdef", 0.0, &style)], content, &measurer);
        assert_eq!(plan.kept_bytes, vec![6]);
        assert!(!plan.overflowing);
        assert!(plan.ellipsis.is_none());
    }
}
