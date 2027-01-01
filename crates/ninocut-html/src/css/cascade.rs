//! Cascade, inheritance, custom properties, and computed styles.

use std::collections::BTreeMap;

use crate::css::selector::{
    match_selector_with_states, MatchOutcome, Specificity, MAX_SELECTOR_MATCH_STEPS,
};
use crate::css::values::{
    self, expand_shorthand, parse_property, PropertyId, PropertyValue, ResolveContext,
};
use crate::css::{
    describe_value_error, parse_inline_style, CustomPropertyDeclaration, Declaration, ParsedDeclarations,
    Stylesheet,
};
use crate::diagnostics::{
    Diagnostic, DiagnosticCode, Diagnostics, Severity, SourceLocation,
};
use crate::dom::{Dom, NodeId};
use crate::state::ResolvedStates;
use crate::style::{
    AnimationDirection, AnimationFillMode, AnimationSpec, BorderStyle, ComputedStyle, Dimension,
    Display, Easing, FontStyle, IterationCount, ListStyleType, TransitionSpec, WhiteSpace,
};

/// A rule flattened for matching, keeping its stylesheet for diagnostics.
struct FlatRule<'a> {
    selectors: &'a [crate::css::selector::Selector],
    declarations: &'a [Declaration],
    custom_properties: &'a [CustomPropertyDeclaration],
    selector_text: &'a str,
    sheet: usize,
    order: u32,
    location: SourceLocation,
}

#[derive(Clone, Copy)]
struct Matched<'a> {
    declaration: &'a Declaration,
    important: bool,
    specificity: crate::css::selector::Specificity,
    order: u32,
    tie: usize,
    sheet: Option<usize>,
    selector: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct MatchedCustom<'a> {
    declaration: &'a CustomPropertyDeclaration,
    important: bool,
    specificity: crate::css::selector::Specificity,
    order: u32,
    tie: usize,
}

fn priority_key(
    important: bool,
    specificity: crate::css::selector::Specificity,
    order: u32,
    tie: usize,
) -> (bool, crate::css::selector::Specificity, u32, usize) {
    (important, specificity, order, tie)
}

/// Longhand animation lists collected before the final specs are built.
#[derive(Default)]
struct PendingAnimation {
    transition_properties: Option<Vec<String>>,
    transition_durations: Option<Vec<f64>>,
    transition_timings: Option<Vec<Easing>>,
    transition_delays: Option<Vec<f64>>,
    animation_names: Option<Vec<String>>,
    animation_durations: Option<Vec<f64>>,
    animation_timings: Option<Vec<Easing>>,
    animation_delays: Option<Vec<f64>>,
    animation_iterations: Option<Vec<IterationCount>>,
    animation_directions: Option<Vec<AnimationDirection>>,
    animation_fills: Option<Vec<AnimationFillMode>>,
}

fn cycle<T: Clone>(values: &[T], index: usize, fallback: &T) -> T {
    if values.is_empty() {
        fallback.clone()
    } else {
        values
            .get(index % values.len())
            .unwrap_or(fallback)
            .clone()
    }
}

fn finalize_animations(style: &mut ComputedStyle, pending: &PendingAnimation) {
    let has_transitions = pending.transition_properties.is_some()
        || pending.transition_durations.is_some()
        || pending.transition_timings.is_some()
        || pending.transition_delays.is_some();
    if !has_transitions {
        style.transitions = Vec::new();
    }
    let names = pending
        .transition_properties
        .clone()
        .unwrap_or_else(|| vec!["all".to_owned()]);
    let durations = pending
        .transition_durations
        .clone()
        .unwrap_or_else(|| vec![0.0]);
    let timings = pending
        .transition_timings
        .clone()
        .unwrap_or_else(|| vec![Easing::Ease]);
    let delays = pending
        .transition_delays
        .clone()
        .unwrap_or_else(|| vec![0.0]);
    let mut transitions = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if name == "none" {
            continue;
        }
        transitions.push(TransitionSpec {
            property: name.clone(),
            duration_ms: cycle(&durations, index, &0.0),
            delay_ms: cycle(&delays, index, &0.0),
            easing: cycle(&timings, index, &Easing::Ease),
        });
    }
    if has_transitions {
        style.transitions = transitions;
    }

    let names = pending
        .animation_names
        .clone()
        .unwrap_or_else(|| vec!["none".to_owned()]);
    let durations = pending
        .animation_durations
        .clone()
        .unwrap_or_else(|| vec![0.0]);
    let timings = pending
        .animation_timings
        .clone()
        .unwrap_or_else(|| vec![Easing::Ease]);
    let delays = pending
        .animation_delays
        .clone()
        .unwrap_or_else(|| vec![0.0]);
    let iterations = pending
        .animation_iterations
        .clone()
        .unwrap_or_else(|| vec![IterationCount::Finite(1.0)]);
    let directions = pending
        .animation_directions
        .clone()
        .unwrap_or_else(|| vec![AnimationDirection::Normal]);
    let fills = pending
        .animation_fills
        .clone()
        .unwrap_or_else(|| vec![AnimationFillMode::None]);
    let mut animations = Vec::new();
    for (index, name) in names.iter().enumerate() {
        if name == "none" {
            continue;
        }
        animations.push(AnimationSpec {
            name: name.clone(),
            duration_ms: cycle(&durations, index, &0.0),
            delay_ms: cycle(&delays, index, &0.0),
            easing: cycle(&timings, index, &Easing::Ease),
            iterations: cycle(&iterations, index, &IterationCount::Finite(1.0)),
            direction: cycle(&directions, index, &AnimationDirection::Normal),
            fill_mode: cycle(&fills, index, &AnimationFillMode::None),
        });
    }
    style.animations = animations;
}

fn apply_value(
    style: &mut ComputedStyle,
    pending: &mut PendingAnimation,
    property: PropertyId,
    value: PropertyValue,
) -> Result<(), &'static str> {
    match (property, value) {
        (PropertyId::Display, PropertyValue::Display(value)) => style.display = value,
        (PropertyId::Visibility, PropertyValue::Visibility(value)) => style.visibility = value,
        (PropertyId::ZIndex, PropertyValue::ZIndex(value)) => style.z_index = value,
        (PropertyId::Order, PropertyValue::Order(value)) => style.order = value,
        (PropertyId::Float, PropertyValue::Float(value)) => style.float = value,
        (PropertyId::Clear, PropertyValue::Clear(value)) => style.clear = value,
        (PropertyId::Position, PropertyValue::Position(value)) => style.position = value,
        (PropertyId::BoxSizing, PropertyValue::BoxSizing(value)) => style.box_sizing = value,
        (PropertyId::Width, PropertyValue::Dimension(value)) => style.width = value,
        (PropertyId::Height, PropertyValue::Dimension(value)) => style.height = value,
        (PropertyId::MinWidth, PropertyValue::Dimension(value)) => style.min_width = value,
        (PropertyId::MinHeight, PropertyValue::Dimension(value)) => style.min_height = value,
        (PropertyId::MaxWidth, PropertyValue::Dimension(value)) => style.max_width = value,
        (PropertyId::MaxHeight, PropertyValue::Dimension(value)) => style.max_height = value,
        (PropertyId::MarginTop, PropertyValue::Dimension(value)) => style.margin.top = value,
        (PropertyId::MarginRight, PropertyValue::Dimension(value)) => style.margin.right = value,
        (PropertyId::MarginBottom, PropertyValue::Dimension(value)) => style.margin.bottom = value,
        (PropertyId::MarginLeft, PropertyValue::Dimension(value)) => style.margin.left = value,
        (PropertyId::PaddingTop, PropertyValue::Dimension(value)) => style.padding.top = value,
        (PropertyId::PaddingRight, PropertyValue::Dimension(value)) => style.padding.right = value,
        (PropertyId::PaddingBottom, PropertyValue::Dimension(value)) => style.padding.bottom = value,
        (PropertyId::PaddingLeft, PropertyValue::Dimension(value)) => style.padding.left = value,
        (PropertyId::BorderTopWidth, PropertyValue::BorderWidth(value)) => {
            style.border_width.top = value
        }
        (PropertyId::BorderRightWidth, PropertyValue::BorderWidth(value)) => {
            style.border_width.right = value
        }
        (PropertyId::BorderBottomWidth, PropertyValue::BorderWidth(value)) => {
            style.border_width.bottom = value
        }
        (PropertyId::BorderLeftWidth, PropertyValue::BorderWidth(value)) => {
            style.border_width.left = value
        }
        (PropertyId::BorderTopStyle, PropertyValue::BorderStyle(value)) => {
            style.border_style.top = value
        }
        (PropertyId::BorderRightStyle, PropertyValue::BorderStyle(value)) => {
            style.border_style.right = value
        }
        (PropertyId::BorderBottomStyle, PropertyValue::BorderStyle(value)) => {
            style.border_style.bottom = value
        }
        (PropertyId::BorderLeftStyle, PropertyValue::BorderStyle(value)) => {
            style.border_style.left = value
        }
        (PropertyId::BorderTopColor, PropertyValue::Color(value)) => style.border_color.top = value,
        (PropertyId::BorderRightColor, PropertyValue::Color(value)) => style.border_color.right = value,
        (PropertyId::BorderBottomColor, PropertyValue::Color(value)) => {
            style.border_color.bottom = value
        }
        (PropertyId::BorderLeftColor, PropertyValue::Color(value)) => style.border_color.left = value,
        (PropertyId::OutlineColor, PropertyValue::Color(value)) => style.outline_color = value,
        (PropertyId::OutlineStyle, PropertyValue::OutlineStyle(value)) => style.outline_style = value,
        (PropertyId::OutlineWidth, PropertyValue::OutlineWidth(value)) => style.outline_width = value,
        (PropertyId::OutlineOffset, PropertyValue::OutlineOffset(value)) => {
            style.outline_offset = value
        }
        (PropertyId::BorderTopLeftRadius, PropertyValue::Radius(value)) => {
            style.border_radius.top_left = value
        }
        (PropertyId::BorderTopRightRadius, PropertyValue::Radius(value)) => {
            style.border_radius.top_right = value
        }
        (PropertyId::BorderBottomRightRadius, PropertyValue::Radius(value)) => {
            style.border_radius.bottom_right = value
        }
        (PropertyId::BorderBottomLeftRadius, PropertyValue::Radius(value)) => {
            style.border_radius.bottom_left = value
        }
        (PropertyId::Color, PropertyValue::Color(value)) => style.color = value,
        (PropertyId::BackgroundColor, PropertyValue::Color(value)) => {
            style.background_color = value
        }
        (PropertyId::BackgroundImage, PropertyValue::BackgroundImage(value)) => {
            style.background_image = value
        }
        (PropertyId::BackgroundPosition, PropertyValue::BackgroundPosition(value)) => {
            style.background_position = value
        }
        (PropertyId::BackgroundSize, PropertyValue::BackgroundSize(value)) => {
            style.background_size = value
        }
        (PropertyId::BackgroundRepeat, PropertyValue::BackgroundRepeat(value)) => {
            style.background_repeat = value
        }
        (PropertyId::BackgroundOrigin, PropertyValue::BackgroundOrigin(value)) => {
            style.background_origin = value
        }
        (PropertyId::BackgroundClip, PropertyValue::BackgroundClip(value)) => {
            style.background_clip = value
        }
        (PropertyId::FontFamily, PropertyValue::FontFamily(value)) => style.font_family = value,
        (PropertyId::FontSize, PropertyValue::FontSize(value)) => {
            style.font_size = bounded_font_size(value.max(0.1))
        }
        (PropertyId::FontWeight, PropertyValue::FontWeight(value)) => style.font_weight = value,
        (PropertyId::FontStyle, PropertyValue::FontStyle(value)) => style.font_style = value,
        (PropertyId::LineHeight, PropertyValue::LineHeight(value)) => style.line_height = value,
        (PropertyId::LetterSpacing, PropertyValue::LetterSpacing(value)) => {
            style.letter_spacing = value
        }
        (PropertyId::WordSpacing, PropertyValue::WordSpacing(value)) => {
            style.word_spacing = value
        }
        (PropertyId::TextIndent, PropertyValue::TextIndent(value)) => {
            style.text_indent = value
        }
        (PropertyId::TextAlign, PropertyValue::TextAlign(value)) => style.text_align = value,
        (PropertyId::VerticalAlign, PropertyValue::VerticalAlign(value)) => {
            style.vertical_align = value
        }
        (PropertyId::TextDecorationLine, PropertyValue::TextDecorationLine(value)) => {
            style.text_decoration_line = value
        }
        (PropertyId::TextDecorationColor, PropertyValue::Color(value)) => {
            style.text_decoration_color = value
        }
        (PropertyId::TextDecorationStyle, PropertyValue::TextDecorationStyle(value)) => {
            style.text_decoration_style = value
        }
        (PropertyId::TextDecorationThickness, PropertyValue::TextDecorationThickness(value)) => {
            style.text_decoration_thickness = value
        }
        (PropertyId::TextUnderlineOffset, PropertyValue::TextUnderlineOffset(value)) => {
            style.text_underline_offset = value
        }
        (PropertyId::TextTransform, PropertyValue::TextTransform(value)) => {
            style.text_transform = value
        }
        (PropertyId::WhiteSpace, PropertyValue::WhiteSpace(value)) => style.white_space = value,
        (PropertyId::OverflowWrap, PropertyValue::OverflowWrap(value)) => {
            style.overflow_wrap = value
        }
        (PropertyId::WordBreak, PropertyValue::WordBreak(value)) => style.word_break = value,
        (PropertyId::Opacity, PropertyValue::Opacity(value)) => style.opacity = value,
        (PropertyId::Overflow, PropertyValue::Overflow(value)) => style.overflow = value,
        (PropertyId::TextOverflow, PropertyValue::TextOverflow(value)) => {
            style.text_overflow = value
        }
        (PropertyId::ListStyleType, PropertyValue::ListStyleType(value)) => {
            style.list_style_type = value
        }
        (PropertyId::ListStylePosition, PropertyValue::ListStylePosition(value)) => {
            style.list_style_position = value
        }
        (PropertyId::Transform, PropertyValue::Transform(value)) => style.transform = value,
        (PropertyId::BoxShadow, PropertyValue::BoxShadow(value)) => style.box_shadows = value,
        (PropertyId::TextShadow, PropertyValue::TextShadow(value)) => style.text_shadows = value,
        (PropertyId::FlexDirection, PropertyValue::FlexDirection(value)) => {
            style.flex_direction = value
        }
        (PropertyId::FlexWrap, PropertyValue::FlexWrap(value)) => style.flex_wrap = value,
        (PropertyId::JustifyContent, PropertyValue::JustifyContent(value)) => {
            style.justify_content = value
        }
        (PropertyId::AlignItems, PropertyValue::AlignItems(value)) => style.align_items = value,
        (PropertyId::AlignContent, PropertyValue::AlignContent(value)) => style.align_content = value,
        (PropertyId::AlignSelf, PropertyValue::AlignSelf(value)) => style.align_self = value,
        (PropertyId::JustifyItems, PropertyValue::JustifyItems(value)) => {
            style.justify_items = value
        }
        (PropertyId::JustifySelf, PropertyValue::JustifySelf(value)) => style.justify_self = value,
        (PropertyId::FlexGrow, PropertyValue::Number(value)) => style.flex_grow = value,
        (PropertyId::FlexShrink, PropertyValue::Number(value)) => style.flex_shrink = value,
        (PropertyId::FlexBasis, PropertyValue::Dimension(value)) => style.flex_basis = value,
        (PropertyId::RowGap, PropertyValue::Dimension(value)) => style.row_gap = value,
        (PropertyId::ColumnGap, PropertyValue::Dimension(value)) => style.column_gap = value,
        (PropertyId::GridTemplateColumns, PropertyValue::TrackList(value)) => {
            style.grid_template_columns = value
        }
        (PropertyId::GridTemplateRows, PropertyValue::TrackList(value)) => {
            style.grid_template_rows = value
        }
        (PropertyId::GridAutoColumns, PropertyValue::TrackList(value)) => {
            style.grid_auto_columns = value
        }
        (PropertyId::GridAutoRows, PropertyValue::TrackList(value)) => style.grid_auto_rows = value,
        (PropertyId::GridAutoFlow, PropertyValue::GridAutoFlow(value)) => style.grid_auto_flow = value,
        (PropertyId::GridTemplateAreas, PropertyValue::GridTemplateAreas(value)) => {
            style.grid_template_areas = value
        }
        (PropertyId::GridColumnStart, PropertyValue::GridPlacement(value)) => {
            style.grid_column.start = value
        }
        (PropertyId::GridColumnEnd, PropertyValue::GridPlacement(value)) => {
            style.grid_column.end = value
        }
        (PropertyId::GridRowStart, PropertyValue::GridPlacement(value)) => {
            style.grid_row.start = value
        }
        (PropertyId::GridRowEnd, PropertyValue::GridPlacement(value)) => style.grid_row.end = value,
        (PropertyId::TransitionProperty, PropertyValue::StringList(value)) => {
            pending.transition_properties = Some(value)
        }
        (PropertyId::TransitionDuration, PropertyValue::DurationList(value)) => {
            pending.transition_durations = Some(value)
        }
        (PropertyId::TransitionTimingFunction, PropertyValue::EasingList(value)) => {
            pending.transition_timings = Some(value)
        }
        (PropertyId::TransitionDelay, PropertyValue::DurationList(value)) => {
            pending.transition_delays = Some(value)
        }
        (PropertyId::AnimationName, PropertyValue::StringList(value)) => {
            pending.animation_names = Some(value)
        }
        (PropertyId::AnimationDuration, PropertyValue::DurationList(value)) => {
            pending.animation_durations = Some(value)
        }
        (PropertyId::AnimationTimingFunction, PropertyValue::EasingList(value)) => {
            pending.animation_timings = Some(value)
        }
        (PropertyId::AnimationDelay, PropertyValue::DurationList(value)) => {
            pending.animation_delays = Some(value)
        }
        (PropertyId::AnimationIterationCount, PropertyValue::IterationList(value)) => {
            pending.animation_iterations = Some(value)
        }
        (PropertyId::AnimationDirection, PropertyValue::DirectionList(value)) => {
            pending.animation_directions = Some(value)
        }
        (PropertyId::AnimationFillMode, PropertyValue::FillModeList(value)) => {
            pending.animation_fills = Some(value)
        }
        (PropertyId::Top, PropertyValue::Dimension(value)) => style.inset_top = value,
        (PropertyId::Right, PropertyValue::Dimension(value)) => style.inset_right = value,
        (PropertyId::Bottom, PropertyValue::Dimension(value)) => style.inset_bottom = value,
        (PropertyId::Left, PropertyValue::Dimension(value)) => style.inset_left = value,
        _ => return Err("value type does not match the property"),
    }
    Ok(())
}

/// Keep computed font sizes finite and within the HTML/native maximum.
///
/// Parsing already rejects invalid authored sizes; this defends computed
/// values produced by user-agent scaling or direct value application.
fn bounded_font_size(size: f32) -> f32 {
    if size.is_finite() {
        size.min(values::MAX_FONT_SIZE)
    } else if size.is_nan() || size < 0.0 {
        0.1
    } else {
        values::MAX_FONT_SIZE
    }
}

fn ancestor_ul_depth(dom: &Dom, node: &crate::dom::DomNode) -> usize {
    let mut depth = 0usize;
    let mut current = node.parent;
    while let Some(id) = current {
        let Some(parent) = dom.node(id) else {
            break;
        };
        if parent
            .local_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("ul"))
        {
            depth += 1;
            if depth >= 2 {
                break;
            }
        }
        current = parent.parent;
    }
    depth
}

fn apply_ua_defaults(
    style: &mut ComputedStyle,
    tag: &str,
    parent_font_size: f32,
    ul_depth: usize,
) {
    let tag = tag.to_ascii_lowercase();
    let display = match tag.as_str() {
        "html" | "body" | "div" | "p" | "section" | "article" | "header" | "footer"
        | "main" | "nav" | "aside" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul"
        | "ol" | "li" | "dl" | "dt" | "dd" | "blockquote" | "pre" | "figure"
        | "figcaption" | "form" | "fieldset" | "address" | "hr" => Display::Block,
        "head" | "title" | "meta" | "link" | "base" | "style" | "script" | "noscript"
        | "template" => Display::None,
        "button" | "input" => Display::InlineBlock,
        _ => Display::Inline,
    };
    style.display = display;
    match tag.as_str() {
        "body" => {
            style.margin = crate::style::Edges::all(Dimension::Px(8.0));
        }
        "p" => {
            style.margin.top = Dimension::Px(parent_font_size);
            style.margin.bottom = Dimension::Px(parent_font_size);
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let (factor, margin) = match tag.as_str() {
                "h1" => (2.0, 0.67),
                "h2" => (1.5, 0.83),
                "h3" => (1.17, 1.0),
                "h4" => (1.0, 1.33),
                "h5" => (0.83, 1.67),
                _ => (0.67, 2.33),
            };
            style.font_size = bounded_font_size(parent_font_size * factor);
            style.font_weight = 700;
            style.margin.top = Dimension::Px(style.font_size * margin);
            style.margin.bottom = Dimension::Px(style.font_size * margin);
        }
        "ul" => {
            style.margin.top = Dimension::Px(parent_font_size);
            style.margin.bottom = Dimension::Px(parent_font_size);
            style.padding.left = Dimension::Px(40.0);
            style.list_style_type = match ul_depth {
                0 => ListStyleType::Disc,
                1 => ListStyleType::Circle,
                _ => ListStyleType::Square,
            };
        }
        "ol" => {
            style.margin.top = Dimension::Px(parent_font_size);
            style.margin.bottom = Dimension::Px(parent_font_size);
            style.padding.left = Dimension::Px(40.0);
            style.list_style_type = ListStyleType::Decimal;
        }
        "blockquote" => {
            style.margin.top = Dimension::Px(parent_font_size);
            style.margin.bottom = Dimension::Px(parent_font_size);
            style.margin.left = Dimension::Px(40.0);
            style.margin.right = Dimension::Px(40.0);
        }
        "pre" | "code" => {
            style.font_family = vec!["monospace".to_owned()];
            if tag == "pre" {
                style.margin.top = Dimension::Px(parent_font_size);
                style.margin.bottom = Dimension::Px(parent_font_size);
                // The HTML UA stylesheet gives <pre> white-space: pre; author
                // declarations applied afterwards override it as usual.
                style.white_space = WhiteSpace::Pre;
            }
        }
        "strong" | "b" => style.font_weight = 700,
        "em" | "i" => style.font_style = FontStyle::Italic,
        "small" => style.font_size = bounded_font_size(parent_font_size * 0.83),
        "big" => style.font_size = bounded_font_size(parent_font_size * 1.17),
        "hr" => {
            style.margin.top = Dimension::Px(parent_font_size * 0.5);
            style.margin.bottom = Dimension::Px(parent_font_size * 0.5);
            style.border_width.top = 1.0;
            style.border_style.top = BorderStyle::Solid;
        }
        _ => {}
    }
}

fn apply_ua_font_margins(style: &mut ComputedStyle, tag: &str) {
    match tag.to_ascii_lowercase().as_str() {
        "p" => {
            style.margin.top = Dimension::Px(style.font_size);
            style.margin.bottom = Dimension::Px(style.font_size);
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let factor = match tag.to_ascii_lowercase().as_str() {
                "h1" => 0.67,
                "h2" => 0.83,
                "h3" => 1.0,
                "h4" => 1.33,
                "h5" => 1.67,
                _ => 2.33,
            };
            style.margin.top = Dimension::Px(style.font_size * factor);
            style.margin.bottom = Dimension::Px(style.font_size * factor);
        }
        _ => {}
    }
}

fn collect_matched<'a>(
    dom: &Dom,
    node: NodeId,
    flat: &'a [FlatRule<'a>],
    inline: Option<&'a ParsedDeclarations>,
    element_path: &str,
    states: &ResolvedStates,
    diagnostics: &mut Diagnostics,
) -> (Vec<Matched<'a>>, Vec<MatchedCustom<'a>>) {
    let mut matched = Vec::new();
    let mut custom = Vec::new();
    for rule in flat {
        let mut best: Option<Specificity> = None;
        for selector in rule.selectors {
            match match_selector_with_states(dom, node, selector, states) {
                MatchOutcome::Matched => {
                    if best.is_none_or(|current| selector.specificity > current) {
                        best = Some(selector.specificity);
                    }
                }
                MatchOutcome::NoMatch => {}
                MatchOutcome::BudgetExceeded => {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::ComplexityLimit,
                            format!(
                                "selector matching exceeded {MAX_SELECTOR_MATCH_STEPS} steps; selector treated as non-matching for this element"
                            ),
                        )
                        .with_stylesheet(rule.sheet)
                        .with_selector(rule.selector_text)
                        .with_location(rule.location)
                        .with_element(element_path),
                    );
                }
            }
        }
        let Some(specificity) = best else {
            continue;
        };
        for (tie, declaration) in rule.declarations.iter().enumerate() {
            matched.push(Matched {
                declaration,
                important: declaration.important,
                specificity,
                order: rule.order,
                tie,
                sheet: Some(rule.sheet),
                selector: Some(rule.selector_text),
            });
        }
        for (tie, declaration) in rule.custom_properties.iter().enumerate() {
            custom.push(MatchedCustom {
                declaration,
                important: declaration.important,
                specificity,
                order: rule.order,
                tie,
            });
        }
    }
    if let Some(inline) = inline {
        for (tie, declaration) in inline.declarations.iter().enumerate() {
            matched.push(Matched {
                declaration,
                important: declaration.important,
                specificity: crate::css::selector::Specificity::INLINE,
                order: u32::MAX,
                tie,
                sheet: None,
                selector: None,
            });
        }
        for (tie, declaration) in inline.custom_properties.iter().enumerate() {
            custom.push(MatchedCustom {
                declaration,
                important: declaration.important,
                specificity: crate::css::selector::Specificity::INLINE,
                order: u32::MAX,
                tie,
            });
        }
    }
    matched.sort_by_key(|item| {
        priority_key(
            item.important,
            item.specificity,
            item.order,
            item.tie,
        )
    });
    custom.sort_by_key(|item| {
        priority_key(
            item.important,
            item.specificity,
            item.order,
            item.tie,
        )
    });
    (matched, custom)
}

fn variable_error_code(kind: values::VariableErrorKind) -> DiagnosticCode {
    match kind {
        values::VariableErrorKind::Undefined => DiagnosticCode::UndefinedCustomProperty,
        values::VariableErrorKind::Invalid => DiagnosticCode::InvalidValue,
        values::VariableErrorKind::Complexity => DiagnosticCode::ComplexityLimit,
    }
}

fn style_for_parent(styles: &[Option<ComputedStyle>], parent: Option<NodeId>) -> ComputedStyle {
    parent
        .and_then(|id| styles.get(id.index()))
        .and_then(|style| style.clone())
        .unwrap_or_else(ComputedStyle::initial)
}

fn replace_style(styles: &mut [Option<ComputedStyle>], node: NodeId, style: ComputedStyle) {
    if let Some(entry) = styles.get_mut(node.index()) {
        *entry = Some(style);
    }
}

fn compute_with_root(
    dom: &Dom,
    flat: &[FlatRule<'_>],
    inline: &[Option<ParsedDeclarations>],
    initial_root_font_size: f32,
    descendant_rem_reference: f32,
    viewport: crate::style::Size,
    states: &ResolvedStates,
    diagnostics: &mut Diagnostics,
) -> Vec<Option<ComputedStyle>> {
    let mut styles: Vec<Option<ComputedStyle>> = vec![None; dom.nodes().len()];
    let root_parent_font = initial_root_font_size;
    for element in dom.elements() {
        let node = match dom.node(element) {
            Some(node) => node,
            None => continue,
        };
        let Some(tag) = node.local_name() else {
            continue;
        };
        let is_root_element = node.parent == Some(dom.root());
        let parent_style = if is_root_element {
            let mut initial = ComputedStyle::initial();
            initial.font_size = root_parent_font;
            initial
        } else {
            style_for_parent(&styles, node.parent)
        };
        let parent_font_size = if is_root_element {
            root_parent_font
        } else {
            parent_style.font_size
        };
        let rem_reference = if is_root_element {
            initial_root_font_size
        } else {
            descendant_rem_reference
        };
        let mut style = ComputedStyle::inherited_from(&parent_style);
        let ul_depth = ancestor_ul_depth(dom, node);
        apply_ua_defaults(&mut style, tag, parent_font_size, ul_depth);
        style.font_size = bounded_font_size(style.font_size);

        let inline_style = inline
            .get(element.index())
            .and_then(|entry| entry.as_ref());
        let element_path = node.path.as_str().to_owned();
        let (matched, matched_custom) = collect_matched(
            dom,
            element,
            flat,
            inline_style,
            &element_path,
            states,
            diagnostics,
        );

        let mut custom_properties: BTreeMap<String, String> =
            parent_style.custom_properties.clone();
        for item in &matched_custom {
            custom_properties.insert(
                item.declaration.name.clone(),
                item.declaration.value.clone(),
            );
        }
        style.custom_properties = custom_properties.clone();

        // Resolve font-size first so em lengths in every other declaration use it.
        for item in &matched {
            let declaration = item.declaration;
            let mut errors = Vec::new();
            let components = match crate::css::syntax::components(&declaration.value) {
                Ok(components) => components,
                Err(error) => {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            error.to_string(),
                        )
                        .with_location(declaration.location)
                        .with_selector(item.selector.unwrap_or("inline style"))
                        .with_element(element_path.clone()),
                    );
                    continue;
                }
            };
            let components =
                values::substitute_variables(&components, &custom_properties, &mut errors);
            if declaration.property == "font-size" {
                if let Some(property) = PropertyId::from_name("font-size") {
                    let context = ResolveContext {
                        font_size: parent_style.font_size,
                        parent_font_size,
                        root_font_size: rem_reference,
                        current_color: style.color,
                        viewport_width: viewport.width,
                        viewport_height: viewport.height,
                    };
                    if let Ok(value) = parse_property(property, &components, context) {
                        let _ = apply_value(&mut style, &mut PendingAnimation::default(), property, value);
                    }
                }
            } else if declaration.property == "font" {
                if let Some(kind) = crate::css::values::shorthand("font") {
                    let context = ResolveContext {
                        font_size: parent_style.font_size,
                        parent_font_size,
                        root_font_size: rem_reference,
                        current_color: style.color,
                        viewport_width: viewport.width,
                        viewport_height: viewport.height,
                    };
                    if let Ok(expanded) = expand_shorthand(kind, &components, context) {
                        for (property, value) in expanded {
                            if matches!(property, PropertyId::FontSize) {
                                let _ = apply_value(
                                    &mut style,
                                    &mut PendingAnimation::default(),
                                    property,
                                    value,
                                );
                            }
                        }
                    }
                }
            }
        }

        let font_size = style.font_size.max(0.1);
        apply_ua_font_margins(&mut style, tag);
        // currentColor always resolves against the element's final cascaded
        // color, not whichever color declaration was applied so far. Resolve
        // the color property first; a currentColor color value itself refers
        // to the inherited parent color.
        let mut final_color = parent_style.color;
        for item in &matched {
            let declaration = item.declaration;
            if declaration.property != "color" {
                continue;
            }
            let mut errors = Vec::new();
            let components = match crate::css::syntax::components(&declaration.value) {
                Ok(components) => components,
                Err(error) => {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            error.to_string(),
                        )
                        .with_location(declaration.location)
                        .with_selector(item.selector.unwrap_or("inline style"))
                        .with_element(element_path.clone()),
                    );
                    continue;
                }
            };
            let components =
                values::substitute_variables(&components, &custom_properties, &mut errors);
            let context = ResolveContext {
                font_size,
                parent_font_size,
                root_font_size: rem_reference,
                current_color: parent_style.color,
                viewport_width: viewport.width,
                viewport_height: viewport.height,
            };
            if let Ok(PropertyValue::Color(color)) =
                parse_property(PropertyId::Color, &components, context)
            {
                final_color = color;
            }
        }
        style.color = final_color;
        // CSS initial border-color is currentColor: when no border-color or
        // border shorthand declaration overrides it, borders use the
        // element's final cascaded color.
        style.border_color = crate::style::Edges::all(final_color);
        // CSS outline-color initial is currentColor; resolve it against the
        // element's final cascaded color like border-color.
        style.outline_color = final_color;
        // CSS text-decoration-color initial is currentColor; resolve it
        // against the element's final cascaded color as well.
        style.text_decoration_color = final_color;
        let mut pending = PendingAnimation::default();
        for item in &matched {
            let declaration = item.declaration;
            let mut errors = Vec::new();
            let components = match crate::css::syntax::components(&declaration.value) {
                Ok(components) => components,
                Err(error) => {
                    diagnostics.push(
                        Diagnostic::new(
                            Severity::Warning,
                            DiagnosticCode::MalformedCss,
                            error.to_string(),
                        )
                        .with_location(declaration.location)
                        .with_selector(item.selector.unwrap_or("inline style"))
                        .with_element(element_path.clone()),
                    );
                    continue;
                }
            };
            let components =
                values::substitute_variables(&components, &custom_properties, &mut errors);
            let complexity_failed = errors
                .iter()
                .any(|error| error.kind == values::VariableErrorKind::Complexity);
            for error in errors {
                let mut diagnostic = Diagnostic::new(
                    Severity::Warning,
                    variable_error_code(error.kind),
                    error.message,
                )
                .with_location(declaration.location)
                .with_selector(item.selector.unwrap_or("inline style"))
                .with_element(element_path.clone());
                if let Some(sheet) = item.sheet {
                    diagnostic = diagnostic.with_stylesheet(sheet);
                }
                diagnostics.push(diagnostic);
            }
            if complexity_failed {
                continue;
            }
            let context = ResolveContext {
                font_size,
                parent_font_size,
                root_font_size: rem_reference,
                current_color: if declaration.property == "color" {
                    parent_style.color
                } else {
                    final_color
                },
                viewport_width: viewport.width,
                viewport_height: viewport.height,
            };
            let property = crate::css::values::PropertyId::from_name(&declaration.property);
            let shorthand = crate::css::values::shorthand(&declaration.property);
            let result = if let Some(property) = property {
                parse_property(property, &components, context)
                    .and_then(|value| {
                        apply_value(&mut style, &mut pending, property, value)
                            .map_err(|message| crate::error::ValueError::invalid(property.as_str(), message))
                    })
            } else if let Some(kind) = shorthand {
                expand_shorthand(kind, &components, context).and_then(|expanded| {
                    for (property, value) in expanded {
                        apply_value(&mut style, &mut pending, property, value)
                            .map_err(|message| crate::error::ValueError::invalid(property.as_str(), message))?;
                    }
                    Ok(())
                })
            } else {
                Ok(())
            };
            if let Err(error) = result {
                let (message, code) = describe_value_error(&error);
                let mut diagnostic = Diagnostic::new(Severity::Warning, code, message.to_owned())
                    .with_location(declaration.location)
                    .with_element(element_path.clone());
                if let Some(selector) = item.selector {
                    diagnostic = diagnostic.with_selector(selector);
                } else {
                    diagnostic = diagnostic.with_selector("inline style");
                }
                if let Some(sheet) = item.sheet {
                    diagnostic = diagnostic.with_stylesheet(sheet);
                }
                diagnostics.push(diagnostic);
            }
        }
        finalize_animations(&mut style, &pending);
        style.custom_properties = custom_properties;
        replace_style(&mut styles, element, style);
    }
    styles
}

/// Compute styles for every element in document order.
pub(crate) fn compute_styles(
    dom: &Dom,
    stylesheets: &[Stylesheet],
    root_font_size: f32,
    viewport: crate::style::Size,
    states: &ResolvedStates,
    diagnostics: &mut Diagnostics,
) -> Vec<Option<ComputedStyle>> {
    let mut flat = Vec::new();
    for (sheet_index, stylesheet) in stylesheets.iter().enumerate() {
        for rule in &stylesheet.rules {
            flat.push(FlatRule {
                selectors: &rule.selectors,
                declarations: &rule.declarations,
                custom_properties: &rule.custom_properties,
                selector_text: &rule.selector_text,
                sheet: sheet_index,
                order: rule.source_order,
                location: rule.location,
            });
        }
    }

    let mut inline: Vec<Option<ParsedDeclarations>> = vec![None; dom.nodes().len()];
    for element in dom.elements() {
        let Some(node) = dom.node(element) else {
            continue;
        };
        if let Some(text) = node.attribute("style") {
            let parsed = parse_inline_style(text, node.path.as_str(), diagnostics);
            if let Some(slot) = inline.get_mut(element.index()) {
                *slot = Some(parsed);
            }
        }
    }
    // The root element's font-size always resolves against the configured
    // initial root font size. If that produces a different used root size,
    // descendants' rem units must resolve against the used root size, so run a
    // second pass with the same root basis but the computed rem reference.
    let mut scratch = Diagnostics::default();
    let first = compute_with_root(
        dom,
        &flat,
        &inline,
        root_font_size,
        root_font_size,
        viewport,
        states,
        &mut scratch,
    );
    let actual_root = dom
        .elements()
        .find(|id| {
            dom.node(*id)
                .and_then(|node| node.local_name())
                .is_some_and(|name| name.eq_ignore_ascii_case("html"))
        })
        .and_then(|id| first.get(id.index()).cloned().flatten())
        .map_or(root_font_size, |style| style.font_size);
    if (actual_root - root_font_size).abs() < f32::EPSILON {
        for diagnostic in scratch.iter() {
            diagnostics.push(diagnostic.clone());
        }
        first
    } else {
        compute_with_root(
            dom,
            &flat,
            &inline,
            root_font_size,
            actual_root,
            viewport,
            states,
            diagnostics,
        )
    }
}
