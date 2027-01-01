//! Typed parsing of CSS property values, shorthands, and animation lists.

use std::collections::BTreeMap;

use ninocut_core::Color;
use serde::{Deserialize, Serialize};

use crate::error::ValueError;
use crate::style::{
    AlignContent, AlignItems, AlignSelf, AnimationDirection, AnimationFillMode, BackgroundClip,
    BackgroundEdge, BackgroundImage, BackgroundOrigin, BackgroundPosition,
    BackgroundPositionComponent, BackgroundRepeat, BackgroundRepeatAxis, BackgroundSize,
    BorderStyle, BoxShadow, BoxSizing, Clear, Dimension, Display, Easing, FlexDirection, Float,
    FlexWrap, FontStyle, GradientStop, GridAutoFlow, GridLine, GridPlacement, GridTemplateAreas,
    IterationCount,
    JustifyContent, JustifyItems, JustifySelf, LineHeight, LinearGradient, ListStylePosition,
    ListStyleType, OutlineStyle,
    Overflow, OverflowWrap, Position, RadialGradient, RadialShape, Radius, TextAlign,
    TextDecorationLine, TextDecorationStyle, TextDecorationThickness, TextOverflow, TextTransform,
    TextShadow, TextUnderlineOffset, TrackSize, TransformOp, VerticalAlign, Visibility, WhiteSpace,
    WordBreak, ZIndex,
};

use super::calc::{self, CalcValue};
use super::syntax::{
    integer, is_ident, number, split_commas, split_whitespace, strict_integer, trim, Component,
};

/// Maximum computed CSS font size in pixels accepted by the compiler.
///
/// This matches the native text shaper limit in `ninocut-text`
/// (`MAX_FONT_SIZE`) so computed HTML font sizes stay within the range the
/// renderer can rasterize safely for untrusted documents.
pub const MAX_FONT_SIZE: f32 = 4_096.0;

/// A supported longhand property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PropertyId {
    Display,
    Visibility,
    ZIndex,
    Order,
    Float,
    Clear,
    Position,
    BoxSizing,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    BorderTopStyle,
    BorderRightStyle,
    BorderBottomStyle,
    BorderLeftStyle,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    OutlineColor,
    OutlineStyle,
    OutlineWidth,
    OutlineOffset,
    BorderTopLeftRadius,
    BorderTopRightRadius,
    BorderBottomRightRadius,
    BorderBottomLeftRadius,
    Color,
    BackgroundColor,
    BackgroundImage,
    BackgroundPosition,
    BackgroundSize,
    BackgroundRepeat,
    BackgroundOrigin,
    BackgroundClip,
    FontFamily,
    FontSize,
    FontWeight,
    FontStyle,
    LineHeight,
    LetterSpacing,
    WordSpacing,
    TextIndent,
    TextAlign,
    VerticalAlign,
    TextDecorationLine,
    TextDecorationColor,
    TextDecorationStyle,
    TextDecorationThickness,
    TextUnderlineOffset,
    TextTransform,
    WhiteSpace,
    OverflowWrap,
    WordBreak,
    Opacity,
    Overflow,
    TextOverflow,
    ListStyleType,
    ListStylePosition,
    Transform,
    BoxShadow,
    TextShadow,
    FlexDirection,
    FlexWrap,
    JustifyContent,
    AlignItems,
    AlignContent,
    AlignSelf,
    JustifyItems,
    JustifySelf,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    RowGap,
    ColumnGap,
    GridTemplateColumns,
    GridTemplateRows,
    GridAutoColumns,
    GridAutoRows,
    GridAutoFlow,
    GridTemplateAreas,
    GridColumnStart,
    GridColumnEnd,
    GridRowStart,
    GridRowEnd,
    TransitionProperty,
    TransitionDuration,
    TransitionTimingFunction,
    TransitionDelay,
    AnimationName,
    AnimationDuration,
    AnimationTimingFunction,
    AnimationDelay,
    AnimationIterationCount,
    AnimationDirection,
    AnimationFillMode,
    Top,
    Right,
    Bottom,
    Left,
}

impl PropertyId {
    /// Canonical CSS name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Visibility => "visibility",
            Self::ZIndex => "z-index",
            Self::Order => "order",
            Self::Float => "float",
            Self::Clear => "clear",
            Self::Position => "position",
            Self::BoxSizing => "box-sizing",
            Self::Width => "width",
            Self::Height => "height",
            Self::MinWidth => "min-width",
            Self::MinHeight => "min-height",
            Self::MaxWidth => "max-width",
            Self::MaxHeight => "max-height",
            Self::MarginTop => "margin-top",
            Self::MarginRight => "margin-right",
            Self::MarginBottom => "margin-bottom",
            Self::MarginLeft => "margin-left",
            Self::PaddingTop => "padding-top",
            Self::PaddingRight => "padding-right",
            Self::PaddingBottom => "padding-bottom",
            Self::PaddingLeft => "padding-left",
            Self::BorderTopWidth => "border-top-width",
            Self::BorderRightWidth => "border-right-width",
            Self::BorderBottomWidth => "border-bottom-width",
            Self::BorderLeftWidth => "border-left-width",
            Self::BorderTopStyle => "border-top-style",
            Self::BorderRightStyle => "border-right-style",
            Self::BorderBottomStyle => "border-bottom-style",
            Self::BorderLeftStyle => "border-left-style",
            Self::BorderTopColor => "border-top-color",
            Self::BorderRightColor => "border-right-color",
            Self::BorderBottomColor => "border-bottom-color",
            Self::BorderLeftColor => "border-left-color",
            Self::OutlineColor => "outline-color",
            Self::OutlineStyle => "outline-style",
            Self::OutlineWidth => "outline-width",
            Self::OutlineOffset => "outline-offset",
            Self::BorderTopLeftRadius => "border-top-left-radius",
            Self::BorderTopRightRadius => "border-top-right-radius",
            Self::BorderBottomRightRadius => "border-bottom-right-radius",
            Self::BorderBottomLeftRadius => "border-bottom-left-radius",
            Self::Color => "color",
            Self::BackgroundColor => "background-color",
            Self::BackgroundImage => "background-image",
            Self::BackgroundPosition => "background-position",
            Self::BackgroundSize => "background-size",
            Self::BackgroundRepeat => "background-repeat",
            Self::BackgroundOrigin => "background-origin",
            Self::BackgroundClip => "background-clip",
            Self::FontFamily => "font-family",
            Self::FontSize => "font-size",
            Self::FontWeight => "font-weight",
            Self::FontStyle => "font-style",
            Self::LineHeight => "line-height",
            Self::LetterSpacing => "letter-spacing",
            Self::WordSpacing => "word-spacing",
            Self::TextIndent => "text-indent",
            Self::TextAlign => "text-align",
            Self::VerticalAlign => "vertical-align",
            Self::TextDecorationLine => "text-decoration-line",
            Self::TextDecorationColor => "text-decoration-color",
            Self::TextDecorationStyle => "text-decoration-style",
            Self::TextDecorationThickness => "text-decoration-thickness",
            Self::TextUnderlineOffset => "text-underline-offset",
            Self::TextTransform => "text-transform",
            Self::WhiteSpace => "white-space",
            Self::OverflowWrap => "overflow-wrap",
            Self::WordBreak => "word-break",
            Self::Opacity => "opacity",
            Self::Overflow => "overflow",
            Self::TextOverflow => "text-overflow",
            Self::ListStyleType => "list-style-type",
            Self::ListStylePosition => "list-style-position",
            Self::Transform => "transform",
            Self::BoxShadow => "box-shadow",
            Self::TextShadow => "text-shadow",
            Self::FlexDirection => "flex-direction",
            Self::FlexWrap => "flex-wrap",
            Self::JustifyContent => "justify-content",
            Self::AlignItems => "align-items",
            Self::AlignContent => "align-content",
            Self::AlignSelf => "align-self",
            Self::JustifyItems => "justify-items",
            Self::JustifySelf => "justify-self",
            Self::FlexGrow => "flex-grow",
            Self::FlexShrink => "flex-shrink",
            Self::FlexBasis => "flex-basis",
            Self::RowGap => "row-gap",
            Self::ColumnGap => "column-gap",
            Self::GridTemplateColumns => "grid-template-columns",
            Self::GridTemplateRows => "grid-template-rows",
            Self::GridAutoColumns => "grid-auto-columns",
            Self::GridAutoRows => "grid-auto-rows",
            Self::GridAutoFlow => "grid-auto-flow",
            Self::GridTemplateAreas => "grid-template-areas",
            Self::GridColumnStart => "grid-column-start",
            Self::GridColumnEnd => "grid-column-end",
            Self::GridRowStart => "grid-row-start",
            Self::GridRowEnd => "grid-row-end",
            Self::TransitionProperty => "transition-property",
            Self::TransitionDuration => "transition-duration",
            Self::TransitionTimingFunction => "transition-timing-function",
            Self::TransitionDelay => "transition-delay",
            Self::AnimationName => "animation-name",
            Self::AnimationDuration => "animation-duration",
            Self::AnimationTimingFunction => "animation-timing-function",
            Self::AnimationDelay => "animation-delay",
            Self::AnimationIterationCount => "animation-iteration-count",
            Self::AnimationDirection => "animation-direction",
            Self::AnimationFillMode => "animation-fill-mode",
            Self::Top => "top",
            Self::Right => "right",
            Self::Bottom => "bottom",
            Self::Left => "left",
        }
    }

    /// Parse a canonical longhand name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let property = match name {
            "display" => Self::Display,
            "visibility" => Self::Visibility,
            "z-index" => Self::ZIndex,
            "order" => Self::Order,
            "float" => Self::Float,
            "clear" => Self::Clear,
            "position" => Self::Position,
            "box-sizing" => Self::BoxSizing,
            "width" => Self::Width,
            "height" => Self::Height,
            "min-width" => Self::MinWidth,
            "min-height" => Self::MinHeight,
            "max-width" => Self::MaxWidth,
            "max-height" => Self::MaxHeight,
            "margin-top" => Self::MarginTop,
            "margin-right" => Self::MarginRight,
            "margin-bottom" => Self::MarginBottom,
            "margin-left" => Self::MarginLeft,
            "padding-top" => Self::PaddingTop,
            "padding-right" => Self::PaddingRight,
            "padding-bottom" => Self::PaddingBottom,
            "padding-left" => Self::PaddingLeft,
            "border-top-width" => Self::BorderTopWidth,
            "border-right-width" => Self::BorderRightWidth,
            "border-bottom-width" => Self::BorderBottomWidth,
            "border-left-width" => Self::BorderLeftWidth,
            "border-top-style" => Self::BorderTopStyle,
            "border-right-style" => Self::BorderRightStyle,
            "border-bottom-style" => Self::BorderBottomStyle,
            "border-left-style" => Self::BorderLeftStyle,
            "border-top-color" => Self::BorderTopColor,
            "border-right-color" => Self::BorderRightColor,
            "border-bottom-color" => Self::BorderBottomColor,
            "border-left-color" => Self::BorderLeftColor,
            "outline-color" => Self::OutlineColor,
            "outline-style" => Self::OutlineStyle,
            "outline-width" => Self::OutlineWidth,
            "outline-offset" => Self::OutlineOffset,
            "border-top-left-radius" => Self::BorderTopLeftRadius,
            "border-top-right-radius" => Self::BorderTopRightRadius,
            "border-bottom-right-radius" => Self::BorderBottomRightRadius,
            "border-bottom-left-radius" => Self::BorderBottomLeftRadius,
            "color" => Self::Color,
            "background-color" => Self::BackgroundColor,
            "background-image" => Self::BackgroundImage,
            "background-position" => Self::BackgroundPosition,
            "background-size" => Self::BackgroundSize,
            "background-repeat" => Self::BackgroundRepeat,
            "background-origin" => Self::BackgroundOrigin,
            "background-clip" => Self::BackgroundClip,
            "font-family" => Self::FontFamily,
            "font-size" => Self::FontSize,
            "font-weight" => Self::FontWeight,
            "font-style" => Self::FontStyle,
            "line-height" => Self::LineHeight,
            "letter-spacing" => Self::LetterSpacing,
            "word-spacing" => Self::WordSpacing,
            "text-indent" => Self::TextIndent,
            "text-align" => Self::TextAlign,
            "vertical-align" => Self::VerticalAlign,
            "text-decoration-line" => Self::TextDecorationLine,
            "text-decoration-color" => Self::TextDecorationColor,
            "text-decoration-style" => Self::TextDecorationStyle,
            "text-decoration-thickness" => Self::TextDecorationThickness,
            "text-underline-offset" => Self::TextUnderlineOffset,
            "text-transform" => Self::TextTransform,
            "white-space" => Self::WhiteSpace,
            "overflow-wrap" | "word-wrap" => Self::OverflowWrap,
            "word-break" => Self::WordBreak,
            "opacity" => Self::Opacity,
            "overflow" => Self::Overflow,
            "text-overflow" => Self::TextOverflow,
            "list-style-type" => Self::ListStyleType,
            "list-style-position" => Self::ListStylePosition,
            "transform" => Self::Transform,
            "box-shadow" => Self::BoxShadow,
            "text-shadow" => Self::TextShadow,
            "flex-direction" => Self::FlexDirection,
            "flex-wrap" => Self::FlexWrap,
            "justify-content" => Self::JustifyContent,
            "align-items" => Self::AlignItems,
            "align-content" => Self::AlignContent,
            "align-self" => Self::AlignSelf,
            "justify-items" => Self::JustifyItems,
            "justify-self" => Self::JustifySelf,
            "flex-grow" => Self::FlexGrow,
            "flex-shrink" => Self::FlexShrink,
            "flex-basis" => Self::FlexBasis,
            "row-gap" => Self::RowGap,
            "column-gap" => Self::ColumnGap,
            "grid-template-columns" => Self::GridTemplateColumns,
            "grid-template-rows" => Self::GridTemplateRows,
            "grid-auto-columns" => Self::GridAutoColumns,
            "grid-auto-rows" => Self::GridAutoRows,
            "grid-auto-flow" => Self::GridAutoFlow,
            "grid-template-areas" => Self::GridTemplateAreas,
            "grid-column-start" => Self::GridColumnStart,
            "grid-column-end" => Self::GridColumnEnd,
            "grid-row-start" => Self::GridRowStart,
            "grid-row-end" => Self::GridRowEnd,
            "transition-property" => Self::TransitionProperty,
            "transition-duration" => Self::TransitionDuration,
            "transition-timing-function" => Self::TransitionTimingFunction,
            "transition-delay" => Self::TransitionDelay,
            "animation-name" => Self::AnimationName,
            "animation-duration" => Self::AnimationDuration,
            "animation-timing-function" => Self::AnimationTimingFunction,
            "animation-delay" => Self::AnimationDelay,
            "animation-iteration-count" => Self::AnimationIterationCount,
            "animation-direction" => Self::AnimationDirection,
            "animation-fill-mode" => Self::AnimationFillMode,
            "top" => Self::Top,
            "right" => Self::Right,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            _ => return None,
        };
        Some(property)
    }
}

/// Supported shorthand properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shorthand {
    Margin,
    Padding,
    Inset,
    BorderWidth,
    BorderStyle,
    BorderColor,
    Border,
    BorderTop,
    BorderRight,
    BorderBottom,
    BorderLeft,
    Outline,
    TextDecoration,
    BorderRadius,
    Background,
    Font,
    Flex,
    FlexFlow,
    Gap,
    GridColumn,
    GridRow,
    GridArea,
    Transition,
    Animation,
    ListStyle,
    PlaceItems,
    PlaceSelf,
    PlaceContent,
}

/// Map a shorthand name.
#[must_use]
pub(crate) fn shorthand(name: &str) -> Option<Shorthand> {
    match name {
        "margin" => Some(Shorthand::Margin),
        "padding" => Some(Shorthand::Padding),
        "inset" => Some(Shorthand::Inset),
        "border-width" => Some(Shorthand::BorderWidth),
        "border-style" => Some(Shorthand::BorderStyle),
        "border-color" => Some(Shorthand::BorderColor),
        "border" => Some(Shorthand::Border),
        "border-top" => Some(Shorthand::BorderTop),
        "border-right" => Some(Shorthand::BorderRight),
        "border-bottom" => Some(Shorthand::BorderBottom),
        "border-left" => Some(Shorthand::BorderLeft),
        "outline" => Some(Shorthand::Outline),
        "text-decoration" => Some(Shorthand::TextDecoration),
        "border-radius" => Some(Shorthand::BorderRadius),
        "background" => Some(Shorthand::Background),
        "font" => Some(Shorthand::Font),
        "flex" => Some(Shorthand::Flex),
        "flex-flow" => Some(Shorthand::FlexFlow),
        "gap" => Some(Shorthand::Gap),
        "grid-column" => Some(Shorthand::GridColumn),
        "grid-row" => Some(Shorthand::GridRow),
        "grid-area" => Some(Shorthand::GridArea),
        "transition" => Some(Shorthand::Transition),
        "animation" => Some(Shorthand::Animation),
        "list-style" => Some(Shorthand::ListStyle),
        "place-items" => Some(Shorthand::PlaceItems),
        "place-self" => Some(Shorthand::PlaceSelf),
        "place-content" => Some(Shorthand::PlaceContent),
        _ => None,
    }
}

/// Whether a property name is supported (longhand or shorthand).
#[must_use]
pub fn is_supported_property(name: &str) -> bool {
    PropertyId::from_name(name).is_some() || shorthand(name).is_some()
}

/// A typed value for one longhand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PropertyValue {
    Display(Display),
    Visibility(Visibility),
    ZIndex(ZIndex),
    Order(i32),
    Float(Float),
    Clear(Clear),
    Position(Position),
    BoxSizing(BoxSizing),
    Dimension(Dimension),
    Radius(Radius),
    BorderWidth(f32),
    BorderStyle(BorderStyle),
    OutlineWidth(f32),
    OutlineStyle(OutlineStyle),
    OutlineOffset(f32),
    Color(Color),
    BackgroundImage(BackgroundImage),
    BackgroundPosition(BackgroundPosition),
    BackgroundSize(BackgroundSize),
    BackgroundRepeat(BackgroundRepeat),
    BackgroundOrigin(BackgroundOrigin),
    BackgroundClip(BackgroundClip),
    FontFamily(Vec<String>),
    FontSize(f32),
    FontWeight(u16),
    FontStyle(FontStyle),
    LineHeight(LineHeight),
    LetterSpacing(f32),
    WordSpacing(f32),
    TextIndent(f32),
    TextAlign(TextAlign),
    VerticalAlign(VerticalAlign),
    TextDecorationLine(TextDecorationLine),
    TextDecorationStyle(TextDecorationStyle),
    TextDecorationThickness(TextDecorationThickness),
    TextUnderlineOffset(TextUnderlineOffset),
    TextTransform(TextTransform),
    WhiteSpace(WhiteSpace),
    OverflowWrap(OverflowWrap),
    WordBreak(WordBreak),
    Opacity(f32),
    Overflow(Overflow),
    TextOverflow(TextOverflow),
    ListStyleType(ListStyleType),
    ListStylePosition(ListStylePosition),
    Transform(Vec<TransformOp>),
    BoxShadow(Vec<BoxShadow>),
    TextShadow(Vec<TextShadow>),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    JustifyContent(JustifyContent),
    AlignItems(AlignItems),
    AlignContent(AlignContent),
    AlignSelf(AlignSelf),
    JustifyItems(JustifyItems),
    JustifySelf(JustifySelf),
    Number(f32),
    TrackList(Vec<TrackSize>),
    GridAutoFlow(GridAutoFlow),
    GridTemplateAreas(GridTemplateAreas),
    GridPlacement(GridPlacement),
    StringList(Vec<String>),
    DurationList(Vec<f64>),
    EasingList(Vec<Easing>),
    IterationList(Vec<IterationCount>),
    DirectionList(Vec<AnimationDirection>),
    FillModeList(Vec<AnimationFillMode>),
}

/// Font, color, and viewport context for parsing authored values outside the cascade.
#[derive(Debug, Clone, Copy)]
pub struct ValueContext {
    /// Element font size in pixels, used for `em`.
    pub font_size: f32,
    /// Parent font size in pixels, used when parsing `font-size`.
    pub parent_font_size: f32,
    /// Root font size in pixels, used for `rem`.
    pub root_font_size: f32,
    /// Inherited text color, used for `currentColor`.
    pub current_color: Color,
    /// Viewport width in pixels, used for `vw` inside `calc()`.
    pub viewport_width: f32,
    /// Viewport height in pixels, used for `vh` inside `calc()`.
    pub viewport_height: f32,
}

impl Default for ValueContext {
    fn default() -> Self {
        Self {
            font_size: 16.0,
            parent_font_size: 16.0,
            root_font_size: 16.0,
            current_color: Color::BLACK,
            viewport_width: 800.0,
            viewport_height: 600.0,
        }
    }
}

/// Parse one supported longhand value from authored CSS text.
pub fn parse_declared_value(
    property: PropertyId,
    value: &str,
    context: ValueContext,
) -> Result<PropertyValue, ValueError> {
    let components = super::syntax::components(value)
        .map_err(|error| ValueError::invalid(property.as_str(), error.to_string()))?;
    parse_property(
        property,
        &components,
        ResolveContext {
            font_size: context.font_size,
            parent_font_size: context.parent_font_size,
            root_font_size: context.root_font_size,
            current_color: context.current_color,
            viewport_width: context.viewport_width,
            viewport_height: context.viewport_height,
        },
    )
}

/// Context needed to resolve relative units during the cascade.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResolveContext {
    /// Element font size in pixels.
    pub font_size: f32,
    /// Parent font size in pixels.
    pub parent_font_size: f32,
    /// Root element font size in pixels.
    pub root_font_size: f32,
    /// Inherited text color, used for `currentColor`.
    pub current_color: Color,
    /// Viewport width in pixels, used for `vw` inside `calc()`.
    pub viewport_width: f32,
    /// Viewport height in pixels, used for `vh` inside `calc()`.
    pub viewport_height: f32,
}

impl ResolveContext {
    fn calc_context(self) -> calc::CalcContext {
        calc::CalcContext {
            font_size: self.font_size,
            root_font_size: self.root_font_size,
            viewport_width: self.viewport_width,
            viewport_height: self.viewport_height,
        }
    }
}

/// A length token before unit resolution.
#[derive(Debug, Clone, Copy)]
enum LengthToken {
    Px(f32),
    Em(f32),
    Rem(f32),
    Percent(f32),
}

fn length_token(component: &Component) -> Option<LengthToken> {
    match component {
        Component::Number(value, _) if *value == 0.0 => Some(LengthToken::Px(0.0)),
        Component::Dimension(value, unit) => {
            let unit = unit.to_ascii_lowercase();
            match unit.as_str() {
                "px" => Some(LengthToken::Px(*value)),
                "em" => Some(LengthToken::Em(*value)),
                "rem" => Some(LengthToken::Rem(*value)),
                _ => None,
            }
        }
        Component::Percentage(fraction) => Some(LengthToken::Percent(*fraction)),
        _ => None,
    }
}

fn resolve_length(token: LengthToken, context: ResolveContext) -> Dimension {
    match token {
        LengthToken::Px(value) => Dimension::Px(value),
        LengthToken::Em(value) => Dimension::Px(value * context.font_size),
        LengthToken::Rem(value) => Dimension::Px(value * context.root_font_size),
        LengthToken::Percent(fraction) => Dimension::Percent(fraction),
    }
}

fn resolve_absolute(token: LengthToken, context: ResolveContext, property: &str) -> Result<f32, ValueError> {
    match resolve_length(token, context) {
        Dimension::Px(value) => Ok(value),
        Dimension::Percent(_) | Dimension::Calc { .. } | Dimension::Math(_) => Err(ValueError::invalid(
            property,
            "percentage is not supported for this property",
        )),
        _ => Err(ValueError::invalid(property, "expected a length")),
    }
}

fn calc_value(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<Option<CalcValue>, ValueError> {
    if calc::is_math_function(component) {
        Ok(Some(calc::evaluate(
            component,
            context.calc_context(),
            property,
        )?))
    } else {
        Ok(None)
    }
}

fn calc_dimension(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<Option<Dimension>, ValueError> {
    match calc_value(component, context, property)? {
        Some(value) => Ok(Some(value.into_dimension(property)?)),
        None => Ok(None),
    }
}

fn calc_invalid_value(property: &str, detail: impl AsRef<str>) -> ValueError {
    ValueError::invalid(
        property,
        format!("calc() in {property}: {}", detail.as_ref()),
    )
}

fn non_negative_calc_dimension(dimension: Dimension, property: &str) -> Result<Dimension, ValueError> {
    if dimension.is_definitely_negative() {
        Err(calc_invalid_value(
            property,
            "negative values are not supported for this property",
        ))
    } else {
        Ok(dimension)
    }
}

fn calc_absolute(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<Option<f32>, ValueError> {
    let Some(value) = calc_value(component, context, property)? else {
        return Ok(None);
    };
    if value.has_percentage() {
        return Err(ValueError::invalid(
            property,
            format!("calc() in {property}: percentage is not supported for this property"),
        ));
    }
    match value.into_dimension(property)? {
        Dimension::Px(value) => Ok(Some(value)),
        Dimension::Percent(_) | Dimension::Calc { .. } => Err(ValueError::invalid(
            property,
            format!("calc() in {property}: percentage is not supported for this property"),
        )),
        Dimension::Math(function) => Ok(Some(function.resolve(0.0).ok_or_else(|| {
            calc_invalid_value(property, "result is out of range")
        })?)),
        Dimension::Auto | Dimension::None => Err(ValueError::invalid(
            property,
            format!("calc() in {property}: expected a length"),
        )),
    }
}

fn dimension_value(components: &[Component], context: ResolveContext) -> Option<Dimension> {
    match trim(components) {
        [component] => match component {
            Component::Ident(value) if value.eq_ignore_ascii_case("auto") => Some(Dimension::Auto),
            Component::Ident(value) if value.eq_ignore_ascii_case("none") => Some(Dimension::None),
            _ => length_token(component).map(|token| resolve_length(token, context)),
        },
        _ => None,
    }
}

fn single<'a>(components: &'a [Component]) -> Option<&'a Component> {
    match trim(components) {
        [component] => Some(component),
        _ => None,
    }
}

fn keyword(components: &[Component], expected: &str) -> bool {
    matches!(single(components), Some(Component::Ident(value)) if value.eq_ignore_ascii_case(expected))
}

fn parse_display(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let value = match single(components) {
        Some(Component::Ident(value)) => value.to_ascii_lowercase(),
        _ => return Err(ValueError::invalid(property, "expected a display keyword")),
    };
    let display = match value.as_str() {
        "block" => Display::Block,
        "inline" => Display::Inline,
        "inline-block" => Display::InlineBlock,
        "flex" => Display::Flex,
        "grid" => Display::Grid,
        "none" => Display::None,
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("display: {other} is outside the supported subset"),
            ))
        }
    };
    Ok(PropertyValue::Display(display))
}

fn parse_visibility(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let value = match single(components) {
        Some(Component::Ident(value)) => value.to_ascii_lowercase(),
        _ => return Err(ValueError::invalid(property, "expected a visibility keyword")),
    };
    let visibility = match value.as_str() {
        "visible" => Visibility::Visible,
        "hidden" => Visibility::Hidden,
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("visibility: {other} is outside the supported subset"),
            ))
        }
    };
    Ok(PropertyValue::Visibility(visibility))
}

fn parse_z_index(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let component = match single(components) {
        Some(component) => component,
        None => return Err(ValueError::invalid(property, "expected a z-index value")),
    };
    match component {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            if keyword == "auto" {
                return Ok(PropertyValue::ZIndex(ZIndex::Auto));
            }
            if matches!(
                keyword.as_str(),
                "inherit" | "initial" | "unset" | "revert" | "revert-layer"
            ) {
                return Err(ValueError::unsupported(
                    property,
                    format!("z-index: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            Err(ValueError::invalid(
                property,
                "expected auto or a signed integer for z-index",
            ))
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("z-index: {name}() is outside the supported subset"),
        )),
        Component::Number(_, _) => match strict_integer(component) {
            Some(value) => Ok(PropertyValue::ZIndex(ZIndex::Integer(value))),
            None => Err(ValueError::invalid(
                property,
                "z-index requires a signed integer within the i32 range",
            )),
        },
        Component::Percentage(_) | Component::Dimension(_, _) => Err(ValueError::invalid(
            property,
            "z-index does not accept percentages or units",
        )),
        _ => Err(ValueError::invalid(
            property,
            "expected auto or a signed integer for z-index",
        )),
    }
}

fn parse_order(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(
            property,
            "expected a signed integer for order",
        ));
    }
    if split_whitespace(components).len() > 1 {
        return Err(ValueError::invalid(
            property,
            "order accepts a single signed integer",
        ));
    }
    let component = match single(tokens) {
        Some(component) => component,
        None => {
            return Err(ValueError::invalid(
                property,
                "expected a signed integer for order",
            ))
        }
    };
    match component {
        Component::Number(_, _) => match strict_integer(component) {
            Some(value) => Ok(PropertyValue::Order(value)),
            None => Err(ValueError::invalid(
                property,
                "order requires a signed integer within the i32 range",
            )),
        },
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            if is_css_wide_keyword(&keyword) {
                return Err(ValueError::unsupported(
                    property,
                    format!("order: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            Err(ValueError::unsupported(
                property,
                format!("order: {value} is outside the supported subset"),
            ))
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("order: {name}() is outside the supported subset"),
        )),
        Component::Percentage(_) | Component::Dimension(_, _) => Err(ValueError::invalid(
            property,
            "order does not accept percentages or units",
        )),
        _ => Err(ValueError::invalid(
            property,
            "expected a signed integer for order",
        )),
    }
}

fn parse_position(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components) {
        Some("static") => Ok(PropertyValue::Position(Position::Static)),
        Some("relative") => Ok(PropertyValue::Position(Position::Relative)),
        Some("absolute") => Ok(PropertyValue::Position(Position::Absolute)),
        Some("fixed") => Ok(PropertyValue::Position(Position::Fixed)),
        Some(other) => Err(ValueError::unsupported(
            property,
            format!("position: {other} is outside the supported subset"),
        )),
        None => Err(ValueError::invalid(property, "expected a position keyword")),
    }
}

fn keyword_value(components: &[Component]) -> Option<&str> {
    match single(components) {
        Some(Component::Ident(value)) => Some(value.as_str()),
        _ => None,
    }
}

fn expected_keyword_error(property: &str) -> ValueError {
    let article = if matches!(property, "align-items" | "align-self" | "align-content") {
        "an"
    } else {
        "a"
    };
    ValueError::invalid(
        property,
        format!("expected {article} {property} keyword"),
    )
}

fn parse_box_sizing(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components) {
        Some("content-box") => Ok(PropertyValue::BoxSizing(BoxSizing::ContentBox)),
        Some("border-box") => Ok(PropertyValue::BoxSizing(BoxSizing::BorderBox)),
        _ => Err(ValueError::unsupported(
            property,
            "expected content-box or border-box",
        )),
    }
}

fn parse_dimension(
    components: &[Component],
    context: ResolveContext,
    property: &str,
    allow_none: bool,
) -> Result<PropertyValue, ValueError> {
    let (dimension, from_calc) = if let [component] = trim(components) {
        match calc_dimension(component, context, property)? {
            Some(dimension) => (dimension, true),
            None => (
                dimension_value(components, context)
                    .ok_or_else(|| ValueError::unsupported(property, "expected px, em, rem, % or auto"))?,
                false,
            ),
        }
    } else {
        (
            dimension_value(components, context)
                .ok_or_else(|| ValueError::unsupported(property, "expected px, em, rem, % or auto"))?,
            false,
        )
    };
    if dimension.is_none() && !allow_none {
        return Err(ValueError::invalid(property, "none is not valid here"));
    }
    let dimension = if from_calc {
        non_negative_calc_dimension(dimension, property)?
    } else {
        dimension.non_negative_for_property(property)?
    };
    Ok(PropertyValue::Dimension(dimension))
}

trait NonNegativeDimension {
    fn non_negative_for_property(self, property: &str) -> Result<Dimension, ValueError>;
}

impl NonNegativeDimension for Dimension {
    fn non_negative_for_property(self, property: &str) -> Result<Dimension, ValueError> {
        match &self {
            Dimension::Px(value) if *value < 0.0 => Err(ValueError::invalid(
                property,
                "negative lengths are not supported here",
            )),
            Dimension::Percent(fraction) if *fraction < 0.0 => Err(ValueError::invalid(
                property,
                "negative percentages are not supported here",
            )),
            Dimension::Calc { .. } | Dimension::Math(_) if self.is_definitely_negative() => {
                Err(calc_invalid_value(
                    property,
                    "negative values are not supported for this property",
                ))
            }
            _ => Ok(self),
        }
    }
}

fn parse_margin(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::unsupported(property, "expected a length or auto"))?;
    if let Some(dimension) = calc_dimension(component, context, property)? {
        return Ok(PropertyValue::Dimension(dimension));
    }
    let dimension = margin_token(component, context)
        .ok_or_else(|| ValueError::unsupported(property, "expected a length or auto"))?;
    Ok(PropertyValue::Dimension(dimension))
}

fn parse_border_width(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    if let Some(word) = keyword_value(components) {
        let width = match word.to_ascii_lowercase().as_str() {
            "thin" => 1.0,
            "medium" => 3.0,
            "thick" => 5.0,
            _ => return Err(ValueError::invalid(property, "expected a border width")),
        };
        return Ok(PropertyValue::BorderWidth(width));
    }
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected a border width"))?;
    let width = if let Some(width) = calc_absolute(component, context, property)? {
        if width < 0.0 {
            return Err(calc_invalid_value(
                property,
                "border width must not be negative",
            ));
        }
        width
    } else {
        let token = length_token(component)
            .ok_or_else(|| ValueError::unsupported(property, "expected a pixel, em, or rem width"))?;
        let width = resolve_absolute(token, context, property)?;
        if width < 0.0 {
            return Err(ValueError::invalid(property, "border width must not be negative"));
        }
        width
    };
    Ok(PropertyValue::BorderWidth(width))
}

fn parse_border_style(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let style = match keyword_value(components).map(str::to_ascii_lowercase) {
        Some(value) => match value.as_str() {
            "none" | "hidden" => BorderStyle::None,
            "solid" => BorderStyle::Solid,
            "dashed" => BorderStyle::Dashed,
            "dotted" => BorderStyle::Dotted,
            other => {
                return Err(ValueError::unsupported(
                    property,
                    format!("border style \"{other}\" is not supported"),
                ))
            }
        },
        None => return Err(ValueError::invalid(property, "expected a border style")),
    };
    Ok(PropertyValue::BorderStyle(style))
}

fn parse_outline_width(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    if let Some(word) = keyword_value(components) {
        let width = match word.to_ascii_lowercase().as_str() {
            "thin" => 1.0,
            "medium" => 3.0,
            "thick" => 5.0,
            _ => return Err(ValueError::invalid(property, "expected an outline width")),
        };
        return Ok(PropertyValue::OutlineWidth(width));
    }
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected an outline width"))?;
    let width = if let Some(width) = calc_absolute(component, context, property)? {
        if width < 0.0 {
            return Err(calc_invalid_value(
                property,
                "outline width must not be negative",
            ));
        }
        width
    } else {
        let token = length_token(component).ok_or_else(|| {
            ValueError::unsupported(property, "expected a pixel, em, or rem width")
        })?;
        let width = resolve_absolute(token, context, property)?;
        if width < 0.0 {
            return Err(ValueError::invalid(
                property,
                "outline width must not be negative",
            ));
        }
        width
    };
    if !width.is_finite() {
        return Err(ValueError::invalid(property, "outline width must be finite"));
    }
    Ok(PropertyValue::OutlineWidth(width))
}

fn parse_outline_style(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let style = match keyword_value(components).map(str::to_ascii_lowercase) {
        Some(value) => match value.as_str() {
            "none" | "hidden" => OutlineStyle::None,
            "solid" => OutlineStyle::Solid,
            "dashed" => OutlineStyle::Dashed,
            "dotted" => OutlineStyle::Dotted,
            other => {
                return Err(ValueError::unsupported(
                    property,
                    format!(
                        "outline style \"{other}\" is not supported (supported: none, solid, dashed, dotted)"
                    ),
                ))
            }
        },
        None => return Err(ValueError::invalid(property, "expected an outline style")),
    };
    Ok(PropertyValue::OutlineStyle(style))
}

fn parse_outline_color(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Color, ValueError> {
    if let Some(word) = keyword_value(components) {
        if word.eq_ignore_ascii_case("invert") {
            return Err(ValueError::unsupported(
                property,
                "outline color \"invert\" is not supported; use currentColor or a color",
            ));
        }
    }
    parse_color(components, context, property)
}

fn parse_outline_offset(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected an outline offset length"))?;
    let offset = if let Some(offset) = calc_absolute(component, context, property)? {
        offset
    } else {
        let token = length_token(component).ok_or_else(|| {
            ValueError::unsupported(property, "expected a pixel, em, rem, or calc() length")
        })?;
        resolve_absolute(token, context, property)?
    };
    if !offset.is_finite() {
        return Err(ValueError::invalid(property, "outline offset must be finite"));
    }
    Ok(PropertyValue::OutlineOffset(offset))
}

fn font_relative_length(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<f32, ValueError> {
    let dimension = if let Some(dimension) = calc_dimension(component, context, property)? {
        dimension
    } else {
        let token = length_token(component).ok_or_else(|| {
            ValueError::unsupported(
                property,
                "expected a px, em, rem, percentage, or calc() length",
            )
        })?;
        resolve_length(token, context)
    };
    let value = match dimension {
        Dimension::Px(value) => f64::from(value),
        Dimension::Percent(fraction) => f64::from(fraction) * f64::from(context.font_size),
        Dimension::Calc { px, percent } => {
            f64::from(px) + f64::from(percent) * f64::from(context.font_size)
        }
        Dimension::Math(function) => f64::from(function.resolve(context.font_size).ok_or_else(
            || ValueError::invalid(property, "length must be finite"),
        )?),
        Dimension::Auto | Dimension::None => {
            return Err(ValueError::invalid(property, "expected a length"));
        }
    };
    let value = value as f32;
    if !value.is_finite() {
        return Err(ValueError::invalid(property, "length must be finite"));
    }
    Ok(if value == 0.0 { 0.0 } else { value })
}

fn parse_glyph_spacing(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<f32, ValueError> {
    let component = single(components).ok_or_else(|| {
        ValueError::invalid(
            property,
            format!("expected a single {property} length or normal"),
        )
    })?;
    if let Component::Ident(word) = component {
        if word.eq_ignore_ascii_case("normal") {
            return Ok(0.0);
        }
        return Err(ValueError::unsupported(
            property,
            format!(
                "{property} keyword \"{}\" is not supported (supported: normal or a px, em, rem, or calc() length)",
                word.to_ascii_lowercase()
            ),
        ));
    }
    let spacing = if let Some(spacing) = calc_absolute(component, context, property)? {
        if component_contains_percentage(component) {
            return Err(ValueError::invalid(
                property,
                format!("{property} does not accept percentages; use px, em, rem, or calc()"),
            ));
        }
        spacing
    } else {
        match component {
            Component::Percentage(_) => {
                return Err(ValueError::invalid(
                    property,
                    format!("{property} does not accept percentages; use px, em, rem, or calc()"),
                ));
            }
            Component::Number(value, _) if *value != 0.0 => {
                return Err(ValueError::invalid(
                    property,
                    format!("{property} requires a length (only unitless 0 is allowed)"),
                ));
            }
            Component::Function(_, _) => {
                return Err(ValueError::unsupported(
                    property,
                    format!("only calc(), min(), max(), and clamp() are supported as functions in {property}"),
                ));
            }
            _ => {
                let token = length_token(component).ok_or_else(|| {
                    ValueError::unsupported(
                        property,
                        "expected a px, em, rem, or calc() length",
                    )
                })?;
                resolve_absolute(token, context, property)?
            }
        }
    };
    if !spacing.is_finite() {
        return Err(ValueError::invalid(
            property,
            format!("{property} must be finite"),
        ));
    }
    Ok(if spacing == 0.0 { 0.0 } else { spacing })
}

fn component_contains_percentage(component: &Component) -> bool {
    match component {
        Component::Percentage(_) => true,
        Component::Function(_, inner) | Component::Block(_, inner) => {
            inner.iter().any(component_contains_percentage)
        }
        _ => false,
    }
}

fn parse_text_decoration_line(
    components: &[Component],
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "expected a text-decoration-line"));
    }
    let mut line = TextDecorationLine::NONE;
    let mut seen_none = false;
    for group in groups {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "unexpected text-decoration-line component"))?;
        let Component::Ident(word) = component else {
            return Err(ValueError::invalid(
                property,
                "expected none, underline, overline, or line-through",
            ));
        };
        match word.to_ascii_lowercase().as_str() {
            "none" => {
                if seen_none || !line.is_none() {
                    return Err(ValueError::invalid(
                        property,
                        "text-decoration-line none cannot be combined or duplicated",
                    ));
                }
                seen_none = true;
            }
            "underline" => {
                if seen_none || line.underline {
                    return Err(ValueError::invalid(
                        property,
                        if seen_none {
                            "text-decoration-line none cannot be combined with other lines"
                        } else {
                            "duplicate text-decoration-line keyword"
                        },
                    ));
                }
                line.underline = true;
            }
            "overline" => {
                if seen_none || line.overline {
                    return Err(ValueError::invalid(
                        property,
                        if seen_none {
                            "text-decoration-line none cannot be combined with other lines"
                        } else {
                            "duplicate text-decoration-line keyword"
                        },
                    ));
                }
                line.overline = true;
            }
            "line-through" => {
                if seen_none || line.line_through {
                    return Err(ValueError::invalid(
                        property,
                        if seen_none {
                            "text-decoration-line none cannot be combined with other lines"
                        } else {
                            "duplicate text-decoration-line keyword"
                        },
                    ));
                }
                line.line_through = true;
            }
            "blink" => {
                return Err(ValueError::unsupported(
                    property,
                    "text-decoration-line blink is not supported",
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected none, underline, overline, or line-through",
                ));
            }
        }
    }
    Ok(PropertyValue::TextDecorationLine(line))
}

fn parse_text_decoration_style(
    components: &[Component],
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let Some(word) = keyword_value(components) else {
        return Err(ValueError::invalid(property, "expected a text-decoration style"));
    };
    match word.to_ascii_lowercase().as_str() {
        "solid" => Ok(PropertyValue::TextDecorationStyle(TextDecorationStyle::Solid)),
        "dashed" | "dotted" | "double" | "wavy" => Err(ValueError::unsupported(
            property,
            format!(
                "text-decoration style \"{}\" is not supported (supported: solid)",
                word.to_ascii_lowercase()
            ),
        )),
        _ => Err(ValueError::invalid(property, "expected a text-decoration style")),
    }
}

fn parse_text_decoration_thickness(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected a text-decoration thickness"))?;
    if let Some(word) = keyword_value(components) {
        match word.to_ascii_lowercase().as_str() {
            "auto" => return Ok(PropertyValue::TextDecorationThickness(TextDecorationThickness::Auto)),
            "from-font" => {
                return Err(ValueError::unsupported(
                    property,
                    "text-decoration-thickness from-font is not supported; use auto or a length",
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected auto, from-font, or a length",
                ));
            }
        }
    }
    let value = font_relative_length(component, context, property)?;
    if value < 0.0 {
        return Err(ValueError::invalid(
            property,
            "text-decoration-thickness must not be negative",
        ));
    }
    Ok(PropertyValue::TextDecorationThickness(TextDecorationThickness::Px(value)))
}

fn parse_text_underline_offset(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected an underline offset"))?;
    if let Some(word) = keyword_value(components) {
        if word.eq_ignore_ascii_case("auto") {
            return Ok(PropertyValue::TextUnderlineOffset(TextUnderlineOffset::Auto));
        }
        return Err(ValueError::invalid(
            property,
            "expected auto or a length",
        ));
    }
    let value = font_relative_length(component, context, property)?;
    Ok(PropertyValue::TextUnderlineOffset(TextUnderlineOffset::Px(value)))
}

fn parse_text_decoration_shorthand(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "empty text-decoration value"));
    }
    let mut line = TextDecorationLine::NONE;
    let mut style = TextDecorationStyle::Solid;
    let mut color = context.current_color;
    let mut thickness = TextDecorationThickness::Auto;
    let mut seen_none = false;
    let mut seen_style = false;
    let mut seen_color = false;
    let mut seen_thickness = false;
    for group in groups {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "unexpected text-decoration component"))?;
        if let Component::Ident(word) = component {
            let lower = word.to_ascii_lowercase();
            match lower.as_str() {
                "none" => {
                    if seen_none || !line.is_none() {
                        return Err(ValueError::invalid(
                            property,
                            "text-decoration none cannot be combined or duplicated",
                        ));
                    }
                    seen_none = true;
                    continue;
                }
                "underline" | "overline" | "line-through" => {
                    if seen_none {
                        return Err(ValueError::invalid(
                            property,
                            "text-decoration none cannot be combined with other lines",
                        ));
                    }
                    let duplicate = match lower.as_str() {
                        "underline" => line.underline,
                        "overline" => line.overline,
                        _ => line.line_through,
                    };
                    if duplicate {
                        return Err(ValueError::invalid(
                            property,
                            "duplicate text-decoration line keyword",
                        ));
                    }
                    line = line.union(match lower.as_str() {
                        "underline" => TextDecorationLine::UNDERLINE,
                        "overline" => TextDecorationLine::OVERLINE,
                        _ => TextDecorationLine::LINE_THROUGH,
                    });
                    continue;
                }
                "blink" => {
                    return Err(ValueError::unsupported(
                        property,
                        "text-decoration blink is not supported",
                    ));
                }
                "solid" | "dashed" | "dotted" | "double" | "wavy" => {
                    if lower != "solid" {
                        return Err(ValueError::unsupported(
                            property,
                            format!(
                                "text-decoration style \"{lower}\" is not supported (supported: solid)"
                            ),
                        ));
                    }
                    if seen_style {
                        return Err(ValueError::invalid(property, "duplicate text-decoration style"));
                    }
                    style = TextDecorationStyle::Solid;
                    seen_style = true;
                    continue;
                }
                "auto" => {
                    if seen_thickness {
                        return Err(ValueError::invalid(
                            property,
                            "duplicate text-decoration thickness",
                        ));
                    }
                    thickness = TextDecorationThickness::Auto;
                    seen_thickness = true;
                    continue;
                }
                "from-font" => {
                    return Err(ValueError::unsupported(
                        property,
                        "text-decoration-thickness from-font is not supported; use auto or a length",
                    ));
                }
                _ => {}
            }
            if let Some(parsed) = color_from_components(&group, context) {
                if seen_color {
                    return Err(ValueError::invalid(property, "duplicate text-decoration color"));
                }
                color = parsed;
                seen_color = true;
                continue;
            }
            return Err(ValueError::invalid(
                property,
                "unexpected text-decoration component",
            ));
        }
        if let Some(parsed) = color_from_components(&group, context) {
            if seen_color {
                return Err(ValueError::invalid(property, "duplicate text-decoration color"));
            }
            color = parsed;
            seen_color = true;
            continue;
        }
        if calc::is_math_function(component) || length_token(component).is_some() {
            if seen_thickness {
                return Err(ValueError::invalid(property, "duplicate text-decoration thickness"));
            }
            let value = font_relative_length(component, context, property)?;
            if value < 0.0 {
                return Err(ValueError::invalid(
                    property,
                    "text-decoration-thickness must not be negative",
                ));
            }
            thickness = TextDecorationThickness::Px(value);
            seen_thickness = true;
            continue;
        }
        match component {
            Component::Function(name, _)
                if matches!(
                    name.to_ascii_lowercase().as_str(),
                    "rgb" | "rgba" | "hsl" | "hsla"
                ) =>
            {
                return Err(ValueError::unsupported(
                    property,
                    "color syntax is outside the supported subset",
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "unexpected text-decoration component",
                ));
            }
        }
    }
    Ok(vec![
        (PropertyId::TextDecorationLine, PropertyValue::TextDecorationLine(line)),
        (PropertyId::TextDecorationStyle, PropertyValue::TextDecorationStyle(style)),
        (PropertyId::TextDecorationColor, PropertyValue::Color(color)),
        (
            PropertyId::TextDecorationThickness,
            PropertyValue::TextDecorationThickness(thickness),
        ),
    ])
}

fn parse_color(components: &[Component], context: ResolveContext, property: &str) -> Result<Color, ValueError> {
    color_from_components(components, context).ok_or_else(|| {
        ValueError::unsupported(property, "color syntax is outside the supported subset")
    })
}

fn color_from_components(components: &[Component], context: ResolveContext) -> Option<Color> {
    let component = single(components)?;
    match component {
        Component::Hash(value, _) => parse_hex_color(value),
        Component::Ident(value) => named_color(value)
            .or_else(|| {
                if value.eq_ignore_ascii_case("currentcolor") {
                    Some(context.current_color)
                } else if value.eq_ignore_ascii_case("transparent") {
                    Some(Color::TRANSPARENT)
                } else {
                    None
                }
            }),
        Component::Function(name, inner) => {
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                "rgb" | "rgba" => parse_rgb_function(inner),
                "hsl" | "hsla" => parse_hsl_function(inner),
                _ => None,
            }
        }
        _ => None,
    }
}

fn clamp_channel(value: f32) -> u8 {
    let scaled = (value.clamp(0.0, 1.0) * 255.0).round();
    scaled as u8
}

fn parse_hex_color(value: &str) -> Option<Color> {
    let digits: Vec<u8> = value
        .chars()
        .map(|character| character.to_digit(16).map(|digit| digit as u8))
        .collect::<Option<Vec<u8>>>()?;
    let (r, g, b, a) = match digits.len() {
        3 => (digits[0] * 17, digits[1] * 17, digits[2] * 17, 255),
        4 => (
            digits[0] * 17,
            digits[1] * 17,
            digits[2] * 17,
            digits[3] * 17,
        ),
        6 => (
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            255,
        ),
        8 => (
            digits[0] * 16 + digits[1],
            digits[2] * 16 + digits[3],
            digits[4] * 16 + digits[5],
            digits[6] * 16 + digits[7],
        ),
        _ => return None,
    };
    Some(Color::from_srgba8(r, g, b, a))
}

fn channel_token(component: &Component) -> Option<(f32, bool)> {
    match component {
        Component::Number(value, _) => Some((*value, false)),
        Component::Percentage(fraction) => Some((*fraction, true)),
        _ => None,
    }
}

fn parse_rgb_function(inner: &[Component]) -> Option<Color> {
    let mut values = Vec::new();
    for group in split_commas(inner) {
        match trim(&group) {
            [component] => values.push(channel_token(component)?),
            _ => return None,
        }
    }
    if values.len() < 3 {
        return None;
    }
    let component = |index: usize| -> f32 {
        let (value, percent) = values[index];
        if percent {
            value
        } else {
            value / 255.0
        }
    };
    // RGB channels are 0..=255 numbers or percentages, while alpha is a
    // 0..=1 number or a percentage (both already stored as fractions here).
    let alpha = values.get(3).map_or(1.0, |(value, _)| *value);
    let base = Color::from_srgba8(
        clamp_channel(component(0)),
        clamp_channel(component(1)),
        clamp_channel(component(2)),
        255,
    );
    Some(base.with_alpha(alpha.clamp(0.0, 1.0)))
}

fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
    if t < 0.0 {
        t += 1.0;
    }
    if t > 1.0 {
        t -= 1.0;
    }
    if t < 1.0 / 6.0 {
        return p + (q - p) * 6.0 * t;
    }
    if t < 0.5 {
        return q;
    }
    if t < 2.0 / 3.0 {
        return p + (q - p) * (2.0 / 3.0 - t) * 6.0;
    }
    p
}

fn parse_hsl_function(inner: &[Component]) -> Option<Color> {
    let mut values = Vec::new();
    for group in split_commas(inner) {
        match trim(&group) {
            [component] => values.push((
                match component {
                    Component::Number(value, _) => Some(*value),
                    Component::Dimension(value, unit) if unit.eq_ignore_ascii_case("deg") => {
                        Some(*value)
                    }
                    _ => None,
                },
                match component {
                    Component::Percentage(fraction) => Some(*fraction),
                    _ => None,
                },
            )),
            _ => return None,
        }
    }
    if values.len() < 3 {
        return None;
    }
    let hue = values.first()?.0? / 360.0;
    let saturation = values.get(1)?.1?;
    let lightness = values.get(2)?.1?;
    let alpha = values.get(3).and_then(|value| value.0).unwrap_or(1.0);
    let hue = hue.rem_euclid(1.0);
    let q = if lightness < 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let p = 2.0 * lightness - q;
    let base = Color::from_srgba8(
        clamp_channel(hue_to_rgb(p, q, hue + 1.0 / 3.0)),
        clamp_channel(hue_to_rgb(p, q, hue)),
        clamp_channel(hue_to_rgb(p, q, hue - 1.0 / 3.0)),
        255,
    );
    Some(base.with_alpha(alpha.clamp(0.0, 1.0)))
}

fn named_color(name: &str) -> Option<Color> {
    let value = match name.to_ascii_lowercase().as_str() {
        "black" => (0, 0, 0),
        "silver" => (192, 192, 192),
        "gray" => (128, 128, 128),
        "white" => (255, 255, 255),
        "maroon" => (128, 0, 0),
        "red" => (255, 0, 0),
        "purple" => (128, 0, 128),
        "fuchsia" => (255, 0, 255),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "olive" => (128, 128, 0),
        "yellow" => (255, 255, 0),
        "navy" => (0, 0, 128),
        "blue" => (0, 0, 255),
        "teal" => (0, 128, 128),
        "aqua" => (0, 255, 255),
        "orange" => (255, 165, 0),
        "rebeccapurple" => (102, 51, 153),
        "darkgray" => (169, 169, 169),
        "lightgray" => (211, 211, 211),
        _ => return None,
    };
    Some(Color::from_srgba8(value.0, value.1, value.2, 255))
}

fn parse_angle(component: &Component) -> Option<f32> {
    match component {
        Component::Number(value, _) => Some(*value),
        Component::Dimension(value, unit) => match unit.to_ascii_lowercase().as_str() {
            "deg" => Some(*value),
            "grad" => Some(*value * 0.9),
            "rad" => Some(*value * 180.0 / std::f32::consts::PI),
            "turn" => Some(*value * 360.0),
            _ => None,
        },
        _ => None,
    }
}

fn parse_easing(components: &[Component], property: &str) -> Result<Easing, ValueError> {
    match single(components) {
        Some(Component::Ident(value)) => match value.to_ascii_lowercase().as_str() {
            "linear" => Ok(Easing::Linear),
            "ease" => Ok(Easing::Ease),
            "ease-in" => Ok(Easing::EaseIn),
            "ease-out" => Ok(Easing::EaseOut),
            "ease-in-out" => Ok(Easing::EaseInOut),
            other => Err(ValueError::unsupported(
                property,
                format!("timing function \"{other}\" is not supported"),
            )),
        },
        Some(Component::Function(name, inner)) if name.eq_ignore_ascii_case("cubic-bezier") => {
            let values = split_commas(inner);
            let mut numbers = Vec::new();
            for group in values {
                let number = single(&group).and_then(number).ok_or_else(|| {
                    ValueError::invalid(property, "cubic-bezier needs four numbers")
                })?;
                numbers.push(number);
            }
            match numbers.as_slice() {
                [x1, y1, x2, y2] => Ok(Easing::CubicBezier {
                    x1: *x1,
                    y1: *y1,
                    x2: *x2,
                    y2: *y2,
                }),
                _ => Err(ValueError::invalid(property, "cubic-bezier needs four numbers")),
            }
        }
        Some(Component::Function(name, _)) => Err(ValueError::unsupported(
            property,
            format!("timing function {name}() is not supported"),
        )),
        _ => Err(ValueError::invalid(property, "expected a timing function")),
    }
}

fn parse_time(component: &Component, property: &str) -> Result<f64, ValueError> {
    match component {
        Component::Number(value, _) if *value == 0.0 => Ok(0.0),
        Component::Dimension(value, unit) => match unit.to_ascii_lowercase().as_str() {
            "s" => Ok(f64::from(*value) * 1000.0),
            "ms" => Ok(f64::from(*value)),
            _ => Err(ValueError::invalid(
                property,
                "expected a time in s or ms",
            )),
        },
        _ => Err(ValueError::invalid(property, "expected a time in s or ms")),
    }
}

fn parse_gradient_stop(components: &[Component], context: ResolveContext) -> Option<GradientStop> {
    let groups = split_whitespace(components);
    let mut color = None;
    let mut position = None;
    for group in groups {
        let component = single(&group)?;
        if color.is_none() {
            if let Some(parsed) = color_from_components(&group, context) {
                color = Some(parsed);
                continue;
            }
        }
        if position.is_none() {
            if let Component::Percentage(fraction) = component {
                position = Some(fraction.clamp(0.0, 1.0));
                continue;
            }
        }
        return None;
    }
    Some(GradientStop {
        color: color?,
        position,
    })
}

fn parse_linear_gradient(inner: &[Component], context: ResolveContext) -> Option<LinearGradient> {
    let groups = split_commas(inner);
    let mut angle_deg = 180.0;
    let mut start = 0usize;
    if let Some(first) = groups.first() {
        let first = trim(first);
        let words = split_whitespace(first);
        let is_angle = words.len() == 1
            && words
                .first()
                .and_then(|word| single(word))
                .and_then(parse_angle)
                .is_some();
        let is_direction = matches!(words.first().and_then(|word| single(word)), Some(Component::Ident(value)) if value.eq_ignore_ascii_case("to"));
        if is_angle {
            let component = single(first)?;
            angle_deg = parse_angle(component)?;
            start = 1;
        } else if is_direction {
            angle_deg = direction_angle(&words)?;
            start = 1;
        }
    }
    let mut stops = Vec::new();
    for group in groups.iter().skip(start) {
        if trim(group).is_empty() {
            continue;
        }
        stops.push(parse_gradient_stop(group, context)?);
    }
    if stops.len() < 2 {
        return None;
    }
    Some(LinearGradient { angle_deg, stops })
}

fn direction_angle(words: &[Vec<Component>]) -> Option<f32> {
    let mut horizontal = 0i32;
    let mut vertical = 0i32;
    for word in words.iter().skip(1) {
        match single(word)? {
            Component::Ident(value) if value.eq_ignore_ascii_case("left") => horizontal = -1,
            Component::Ident(value) if value.eq_ignore_ascii_case("right") => horizontal = 1,
            Component::Ident(value) if value.eq_ignore_ascii_case("top") => vertical = 1,
            Component::Ident(value) if value.eq_ignore_ascii_case("bottom") => vertical = -1,
            _ => return None,
        }
    }
    let angle = match (horizontal, vertical) {
        (0, 0) => return None,
        (0, 1) => 0.0,
        (1, 1) => 45.0,
        (1, 0) => 90.0,
        (1, -1) => 135.0,
        (0, -1) => 180.0,
        (-1, -1) => 225.0,
        (-1, 0) => 270.0,
        (-1, 1) => 315.0,
        _ => return None,
    };
    Some(angle)
}

fn position_keyword(component: &Component, context: ResolveContext) -> Option<Dimension> {
    if let Some(token) = length_token(component) {
        return Some(resolve_length(token, context));
    }
    match component {
        Component::Ident(value) if value.eq_ignore_ascii_case("center") => {
            Some(Dimension::Percent(0.5))
        }
        Component::Ident(value) if value.eq_ignore_ascii_case("left") => {
            Some(Dimension::Percent(0.0))
        }
        Component::Ident(value) if value.eq_ignore_ascii_case("top") => {
            Some(Dimension::Percent(0.0))
        }
        Component::Ident(value) if value.eq_ignore_ascii_case("right") => {
            Some(Dimension::Percent(1.0))
        }
        Component::Ident(value) if value.eq_ignore_ascii_case("bottom") => {
            Some(Dimension::Percent(1.0))
        }
        _ => None,
    }
}

fn parse_radial_gradient(inner: &[Component], context: ResolveContext) -> Option<RadialGradient> {
    let groups = split_commas(inner);
    let mut shape = RadialShape::Ellipse;
    let mut center_x = Dimension::Percent(0.5);
    let mut center_y = Dimension::Percent(0.5);
    let mut start = 0usize;
    if let Some(first) = groups.first() {
        let first = trim(first);
        let words = split_whitespace(first);
        let has_config = words.iter().any(|word| {
            matches!(
                single(word),
                Some(Component::Ident(value))
                    if value.eq_ignore_ascii_case("circle")
                        || value.eq_ignore_ascii_case("ellipse")
                        || value.eq_ignore_ascii_case("at")
            )
        });
        if has_config {
            let mut at = false;
            let mut positions = Vec::new();
            for word in &words {
                match single(word)? {
                    Component::Ident(value) if value.eq_ignore_ascii_case("circle") => {
                        shape = RadialShape::Circle;
                    }
                    Component::Ident(value) if value.eq_ignore_ascii_case("ellipse") => {
                        shape = RadialShape::Ellipse;
                    }
                    Component::Ident(value) if value.eq_ignore_ascii_case("at") => at = true,
                    component if at => positions.push(position_keyword(component, context)?),
                    _ => {}
                }
            }
            if let Some(x) = positions.first() {
                center_x = x.clone();
            }
            if let Some(y) = positions.get(1) {
                center_y = y.clone();
            }
            start = 1;
        }
    }
    let mut stops = Vec::new();
    for group in groups.iter().skip(start) {
        if trim(group).is_empty() {
            continue;
        }
        stops.push(parse_gradient_stop(group, context)?);
    }
    if stops.len() < 2 {
        return None;
    }
    Some(RadialGradient {
        shape,
        center_x,
        center_y,
        stops,
    })
}

fn parse_background_image(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected an image or none"))?;
    match component {
        Component::Ident(value) if value.eq_ignore_ascii_case("none") => {
            Ok(PropertyValue::BackgroundImage(BackgroundImage::None))
        }
        Component::Function(name, inner) if name.eq_ignore_ascii_case("linear-gradient") => {
            let gradient = parse_linear_gradient(inner, context).ok_or_else(|| {
                ValueError::unsupported(property, "unsupported linear-gradient() syntax")
            })?;
            Ok(PropertyValue::BackgroundImage(BackgroundImage::LinearGradient(gradient)))
        }
        Component::Function(name, inner) if name.eq_ignore_ascii_case("radial-gradient") => {
            let gradient = parse_radial_gradient(inner, context).ok_or_else(|| {
                ValueError::unsupported(property, "unsupported radial-gradient() syntax")
            })?;
            Ok(PropertyValue::BackgroundImage(BackgroundImage::RadialGradient(gradient)))
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("image function {name}() is not supported"),
        )),
        _ => Err(ValueError::unsupported(
            property,
            "only linear-gradient() and radial-gradient() images are supported",
        )),
    }
}

fn background_tokens(components: &[Component]) -> Vec<&Component> {
    components
        .iter()
        .filter(|component| {
            !matches!(component, Component::Whitespace | Component::Comment)
        })
        .collect()
}

fn background_position_dimension(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<Dimension, ValueError> {
    if let Some(dimension) = calc_dimension(component, context, property)? {
        return Ok(dimension);
    }
    let token = length_token(component).ok_or_else(|| {
        ValueError::unsupported(property, "expected a length, percentage, or calc()")
    })?;
    Ok(resolve_length(token, context))
}

#[derive(Debug, Clone)]
enum BackgroundPositionToken {
    Left,
    Right,
    Top,
    Bottom,
    Center,
    Value(Dimension),
}

fn background_position_token(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<BackgroundPositionToken, ValueError> {
    if let Component::Ident(value) = component {
        let lower = value.to_ascii_lowercase();
        return match lower.as_str() {
            "left" => Ok(BackgroundPositionToken::Left),
            "right" => Ok(BackgroundPositionToken::Right),
            "top" => Ok(BackgroundPositionToken::Top),
            "bottom" => Ok(BackgroundPositionToken::Bottom),
            "center" => Ok(BackgroundPositionToken::Center),
            other => Err(ValueError::unsupported(
                property,
                format!("background-position: {other} is outside the supported subset"),
            )),
        };
    }
    if let Some(dimension) = calc_dimension(component, context, property)? {
        return Ok(BackgroundPositionToken::Value(dimension));
    }
    if let Some(token) = length_token(component) {
        return Ok(BackgroundPositionToken::Value(resolve_length(token, context)));
    }
    Err(ValueError::unsupported(
        property,
        "expected background-position keywords, lengths, percentages, or calc()",
    ))
}

fn horizontal_position_component(
    token: &BackgroundPositionToken,
    property: &str,
) -> Result<BackgroundPositionComponent, ValueError> {
    match token {
        BackgroundPositionToken::Left => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(0.0)))
        }
        BackgroundPositionToken::Right => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(1.0)))
        }
        BackgroundPositionToken::Center => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(0.5)))
        }
        BackgroundPositionToken::Value(dimension) => {
            Ok(BackgroundPositionComponent::Relative(dimension.clone()))
        }
        BackgroundPositionToken::Top | BackgroundPositionToken::Bottom => Err(ValueError::invalid(
            property,
            "background-position horizontal axis cannot use top or bottom",
        )),
    }
}

fn vertical_position_component(
    token: &BackgroundPositionToken,
    property: &str,
) -> Result<BackgroundPositionComponent, ValueError> {
    match token {
        BackgroundPositionToken::Top => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(0.0)))
        }
        BackgroundPositionToken::Bottom => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(1.0)))
        }
        BackgroundPositionToken::Center => {
            Ok(BackgroundPositionComponent::Relative(Dimension::Percent(0.5)))
        }
        BackgroundPositionToken::Value(dimension) => {
            Ok(BackgroundPositionComponent::Relative(dimension.clone()))
        }
        BackgroundPositionToken::Left | BackgroundPositionToken::Right => Err(ValueError::invalid(
            property,
            "background-position vertical axis cannot use left or right",
        )),
    }
}

fn parse_background_position_edges(
    tokens: &[BackgroundPositionToken],
    property: &str,
) -> Result<BackgroundPosition, ValueError> {
    let center = BackgroundPositionComponent::Relative(Dimension::Percent(0.5));
    let mut x: Option<BackgroundPositionComponent> = None;
    let mut y: Option<BackgroundPositionComponent> = None;
    let mut index = 0;
    while index < tokens.len() {
        match &tokens[index] {
            BackgroundPositionToken::Center => {
                if matches!(
                    tokens.get(index + 1),
                    Some(BackgroundPositionToken::Value(_))
                ) {
                    return Err(ValueError::invalid(
                        property,
                        "background-position center cannot take an offset",
                    ));
                }
                if x.is_none() {
                    x = Some(center.clone());
                } else if y.is_none() {
                    y = Some(center.clone());
                } else {
                    return Err(ValueError::invalid(
                        property,
                        "duplicate background-position center",
                    ));
                }
                index += 1;
            }
            BackgroundPositionToken::Left | BackgroundPositionToken::Right => {
                if x.is_some() {
                    return Err(ValueError::invalid(
                        property,
                        "duplicate horizontal background-position axis",
                    ));
                }
                let edge = if matches!(&tokens[index], BackgroundPositionToken::Left) {
                    BackgroundEdge::Left
                } else {
                    BackgroundEdge::Right
                };
                let offset = match tokens.get(index + 1) {
                    Some(BackgroundPositionToken::Value(dimension)) => {
                        index += 2;
                        dimension.clone()
                    }
                    _ => {
                        index += 1;
                        Dimension::Px(0.0)
                    }
                };
                x = Some(BackgroundPositionComponent::Edge { edge, offset });
            }
            BackgroundPositionToken::Top | BackgroundPositionToken::Bottom => {
                if y.is_some() {
                    return Err(ValueError::invalid(
                        property,
                        "duplicate vertical background-position axis",
                    ));
                }
                let edge = if matches!(&tokens[index], BackgroundPositionToken::Top) {
                    BackgroundEdge::Top
                } else {
                    BackgroundEdge::Bottom
                };
                let offset = match tokens.get(index + 1) {
                    Some(BackgroundPositionToken::Value(dimension)) => {
                        index += 2;
                        dimension.clone()
                    }
                    _ => {
                        index += 1;
                        Dimension::Px(0.0)
                    }
                };
                y = Some(BackgroundPositionComponent::Edge { edge, offset });
            }
            BackgroundPositionToken::Value(_) => {
                return Err(ValueError::invalid(
                    property,
                    "background-position edge syntax requires edge keywords",
                ));
            }
        }
    }
    Ok(BackgroundPosition {
        x: x.unwrap_or_else(|| center.clone()),
        y: y.unwrap_or(center),
    })
}

fn parse_background_position(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let tokens: Vec<&Component> = background_tokens(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(
            property,
            "expected a background position",
        ));
    }
    if tokens.len() > 4 {
        return Err(ValueError::invalid(
            property,
            "background-position accepts one to four values",
        ));
    }
    let parsed: Vec<BackgroundPositionToken> = tokens
        .iter()
        .map(|component| background_position_token(component, context, property))
        .collect::<Result<_, _>>()?;
    let position = match parsed.as_slice() {
        [one] => {
            let center = BackgroundPositionComponent::Relative(Dimension::Percent(0.5));
            match one.clone() {
                BackgroundPositionToken::Left => BackgroundPosition {
                    x: BackgroundPositionComponent::Relative(Dimension::Percent(0.0)),
                    y: center,
                },
                BackgroundPositionToken::Right => BackgroundPosition {
                    x: BackgroundPositionComponent::Relative(Dimension::Percent(1.0)),
                    y: center,
                },
                BackgroundPositionToken::Center => BackgroundPosition {
                    x: center.clone(),
                    y: center,
                },
                BackgroundPositionToken::Top => BackgroundPosition {
                    x: center,
                    y: BackgroundPositionComponent::Relative(Dimension::Percent(0.0)),
                },
                BackgroundPositionToken::Bottom => BackgroundPosition {
                    x: center,
                    y: BackgroundPositionComponent::Relative(Dimension::Percent(1.0)),
                },
                BackgroundPositionToken::Value(dimension) => BackgroundPosition {
                    x: BackgroundPositionComponent::Relative(dimension),
                    y: center,
                },
            }
        }
        [first, second] => {
            let (x_token, y_token) = match (first.clone(), second.clone()) {
                (
                    BackgroundPositionToken::Left | BackgroundPositionToken::Right,
                    BackgroundPositionToken::Left | BackgroundPositionToken::Right,
                ) => {
                    return Err(ValueError::invalid(
                        property,
                        "background-position cannot have two horizontal keywords",
                    ))
                }
                (
                    BackgroundPositionToken::Top | BackgroundPositionToken::Bottom,
                    BackgroundPositionToken::Top | BackgroundPositionToken::Bottom,
                ) => {
                    return Err(ValueError::invalid(
                        property,
                        "background-position cannot have two vertical keywords",
                    ))
                }
                (
                    first @ (BackgroundPositionToken::Left | BackgroundPositionToken::Right),
                    second,
                ) => (first, second),
                (
                    first @ (BackgroundPositionToken::Top | BackgroundPositionToken::Bottom),
                    second,
                ) => (second, first),
                (first, second @ (BackgroundPositionToken::Top | BackgroundPositionToken::Bottom)) => {
                    (first, second)
                }
                (
                    first,
                    second @ (BackgroundPositionToken::Left | BackgroundPositionToken::Right),
                ) => (second, first),
                (first, second) => (first, second),
            };
            BackgroundPosition {
                x: horizontal_position_component(&x_token, property)?,
                y: vertical_position_component(&y_token, property)?,
            }
        }
        tokens => parse_background_position_edges(tokens, property)?,
    };
    Ok(PropertyValue::BackgroundPosition(position))
}

fn background_size_component(
    component: &Component,
    context: ResolveContext,
    property: &str,
) -> Result<Option<Dimension>, ValueError> {
    if let Component::Ident(value) = component {
        let lower = value.to_ascii_lowercase();
        return match lower.as_str() {
            "auto" => Ok(None),
            "cover" | "contain" => Err(ValueError::invalid(
                property,
                "background-size cover or contain cannot be combined with other values",
            )),
            other => Err(ValueError::unsupported(
                property,
                format!("background-size: {other} is outside the supported subset"),
            )),
        };
    }
    let dimension = if let Some(dimension) = calc_dimension(component, context, property)? {
        non_negative_calc_dimension(dimension, property)?
    } else {
        let token = length_token(component).ok_or_else(|| {
            ValueError::unsupported(
                property,
                "expected auto, cover, contain, length, percentage, or calc()",
            )
        })?;
        let dimension = resolve_length(token, context);
        match dimension {
            Dimension::Px(value) if value < 0.0 => {
                return Err(ValueError::invalid(
                    property,
                    "background-size must not be negative",
                ))
            }
            Dimension::Percent(fraction) if fraction < 0.0 => {
                return Err(ValueError::invalid(
                    property,
                    "background-size must not be negative",
                ))
            }
            _ => {}
        }
        dimension
    };
    if dimension.is_definitely_negative() {
        return Err(ValueError::invalid(
            property,
            "background-size must not be negative",
        ));
    }
    match dimension {
        Dimension::Px(value) if !value.is_finite() => Err(ValueError::invalid(
            property,
            "background-size must be finite",
        )),
        Dimension::Percent(fraction) if !fraction.is_finite() => Err(ValueError::invalid(
            property,
            "background-size must be finite",
        )),
        Dimension::Calc { px, percent } if !px.is_finite() || !percent.is_finite() => {
            Err(ValueError::invalid(property, "background-size must be finite"))
        }
        other => Ok(Some(other)),
    }
}

fn parse_background_size(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let tokens: Vec<&Component> = background_tokens(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a background size"));
    }
    if tokens.len() > 2 {
        return Err(ValueError::invalid(
            property,
            "background-size accepts one or two values",
        ));
    }
    if tokens.len() == 1 {
        if let Component::Ident(value) = tokens[0] {
            let lower = value.to_ascii_lowercase();
            if lower == "cover" {
                return Ok(PropertyValue::BackgroundSize(BackgroundSize::Cover));
            }
            if lower == "contain" {
                return Ok(PropertyValue::BackgroundSize(BackgroundSize::Contain));
            }
        }
    }
    let first = background_size_component(tokens[0], context, property)?;
    if tokens.len() == 1 {
        if first.is_none() {
            return Ok(PropertyValue::BackgroundSize(BackgroundSize::Auto));
        }
        return Ok(PropertyValue::BackgroundSize(BackgroundSize::Explicit {
            width: first,
            height: None,
        }));
    }
    let second = background_size_component(tokens[1], context, property)?;
    if first.is_none() && second.is_none() {
        return Ok(PropertyValue::BackgroundSize(BackgroundSize::Auto));
    }
    Ok(PropertyValue::BackgroundSize(BackgroundSize::Explicit {
        width: first,
        height: second,
    }))
}

fn background_repeat_axis_keyword(
    component: &Component,
    property: &str,
) -> Result<Option<BackgroundRepeatAxis>, ValueError> {
    let Component::Ident(value) = component else {
        return Ok(None);
    };
    let lower = value.to_ascii_lowercase();
    Ok(match lower.as_str() {
        "repeat" => Some(BackgroundRepeatAxis::Repeat),
        "space" => Some(BackgroundRepeatAxis::Space),
        "round" => Some(BackgroundRepeatAxis::Round),
        "no-repeat" => Some(BackgroundRepeatAxis::NoRepeat),
        "repeat-x" | "repeat-y" => None,
        _ => {
            return Err(ValueError::unsupported(
                property,
                format!("background-repeat: {lower} is outside the supported subset"),
            ))
        }
    })
}

fn parse_background_repeat(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens: Vec<&Component> = background_tokens(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(
            property,
            "expected a background-repeat keyword",
        ));
    }
    if tokens.len() > 2 {
        return Err(ValueError::invalid(
            property,
            "background-repeat accepts one or two keywords",
        ));
    }
    // Legacy single-keyword syntax: repeat-x/repeat-y expand to two values.
    if tokens.len() == 1 {
        if let Component::Ident(value) = tokens[0] {
            let lower = value.to_ascii_lowercase();
            match lower.as_str() {
                "repeat-x" => return Ok(PropertyValue::BackgroundRepeat(BackgroundRepeat::repeat_x())),
                "repeat-y" => return Ok(PropertyValue::BackgroundRepeat(BackgroundRepeat::repeat_y())),
                _ => {}
            }
        }
    }
    let mut axes = Vec::with_capacity(tokens.len());
    for token in &tokens {
        match background_repeat_axis_keyword(token, property)? {
            Some(axis) => axes.push(axis),
            None => {
                return Err(ValueError::invalid(
                    property,
                    "expected a background-repeat axis keyword",
                ))
            }
        }
    }
    let repeat = if axes.len() == 1 {
        BackgroundRepeat {
            x: axes[0],
            y: axes[0],
        }
    } else {
        BackgroundRepeat {
            x: axes[0],
            y: axes[1],
        }
    };
    Ok(PropertyValue::BackgroundRepeat(repeat))
}

fn parse_background_origin(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens: Vec<&Component> = background_tokens(components);
    let [token] = tokens.as_slice() else {
        return Err(ValueError::invalid(
            property,
            "expected a single background-origin box keyword",
        ));
    };
    let Component::Ident(value) = token else {
        return Err(ValueError::invalid(
            property,
            "expected a single background-origin box keyword",
        ));
    };
    let lower = value.to_ascii_lowercase();
    let origin = match lower.as_str() {
        "border-box" => BackgroundOrigin::BorderBox,
        "padding-box" => BackgroundOrigin::PaddingBox,
        "content-box" => BackgroundOrigin::ContentBox,
        "text" => {
            return Err(ValueError::unsupported(
                property,
                "background-origin: text is outside the supported subset",
            ))
        }
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("background-origin: {other} is outside the supported subset"),
            ))
        }
    };
    Ok(PropertyValue::BackgroundOrigin(origin))
}

fn parse_background_clip(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens: Vec<&Component> = background_tokens(components);
    let [token] = tokens.as_slice() else {
        return Err(ValueError::invalid(
            property,
            "expected a single background-clip box keyword",
        ));
    };
    let Component::Ident(value) = token else {
        return Err(ValueError::invalid(
            property,
            "expected a single background-clip box keyword",
        ));
    };
    let lower = value.to_ascii_lowercase();
    let clip = match lower.as_str() {
        "border-box" => BackgroundClip::BorderBox,
        "padding-box" => BackgroundClip::PaddingBox,
        "content-box" => BackgroundClip::ContentBox,
        "text" => {
            return Err(ValueError::unsupported(
                property,
                "background-clip: text is outside the supported subset",
            ))
        }
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("background-clip: {other} is outside the supported subset"),
            ))
        }
    };
    Ok(PropertyValue::BackgroundClip(clip))
}

fn parse_box_shadow(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    if keyword(components, "none") {
        return Ok(PropertyValue::BoxShadow(Vec::new()));
    }
    let mut shadows = Vec::new();
    for group in split_commas(components) {
        let words = split_whitespace(&group);
        if words.is_empty() {
            continue;
        }
        let mut lengths = Vec::new();
        let mut color = None;
        let mut inset = false;
        for word in words {
            let component = single(&word).ok_or_else(|| {
                ValueError::invalid(property, "unexpected box-shadow component")
            })?;
            if matches!(component, Component::Ident(value) if value.eq_ignore_ascii_case("inset")) {
                if inset {
                    return Err(ValueError::invalid(property, "inset must appear only once"));
                }
                inset = true;
                continue;
            }
            if color.is_none() {
                if let Some(parsed) = color_from_components(&word, context) {
                    color = Some(parsed);
                    continue;
                }
            }
            if let Some(token) = length_token(component) {
                lengths.push(resolve_absolute(token, context, property)?);
                continue;
            }
            return Err(ValueError::unsupported(
                property,
                "unsupported box-shadow component",
            ));
        }
        if lengths.len() < 2 || lengths.len() > 4 {
            return Err(ValueError::invalid(
                property,
                "box-shadow needs two to four lengths",
            ));
        }
        let blur = lengths.get(2).copied().unwrap_or(0.0);
        if blur < 0.0 {
            return Err(ValueError::invalid(
                property,
                "box-shadow blur radius must not be negative",
            ));
        }
        shadows.push(BoxShadow {
            offset_x: lengths.first().copied().unwrap_or(0.0),
            offset_y: lengths.get(1).copied().unwrap_or(0.0),
            blur,
            spread: lengths.get(3).copied().unwrap_or(0.0),
            color: color.unwrap_or(context.current_color),
            inset,
        });
    }
    Ok(PropertyValue::BoxShadow(shadows))
}

fn parse_text_shadow(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    if keyword(components, "none") {
        return Ok(PropertyValue::TextShadow(Vec::new()));
    }
    let mut shadows = Vec::new();
    for group in split_commas(components) {
        let words = split_whitespace(&group);
        if words.is_empty() {
            continue;
        }
        let mut lengths = Vec::new();
        let mut color = None;
        for word in words {
            let component = single(&word)
                .ok_or_else(|| ValueError::invalid(property, "unexpected text-shadow component"))?;
            if color.is_none() {
                if let Some(parsed) = color_from_components(&word, context) {
                    color = Some(parsed);
                    continue;
                }
            }
            if let Some(token) = length_token(component) {
                lengths.push(resolve_absolute(token, context, property)?);
                continue;
            }
            return Err(ValueError::unsupported(
                property,
                "unsupported text-shadow component",
            ));
        }
        if lengths.len() < 2 || lengths.len() > 3 {
            return Err(ValueError::invalid(
                property,
                "text-shadow needs two or three lengths",
            ));
        }
        shadows.push(TextShadow {
            offset_x: lengths.first().copied().unwrap_or(0.0),
            offset_y: lengths.get(1).copied().unwrap_or(0.0),
            blur: lengths.get(2).copied().unwrap_or(0.0),
            color: color.unwrap_or(context.current_color),
        });
    }
    Ok(PropertyValue::TextShadow(shadows))
}

fn function_components<'a>(component: &'a Component) -> Option<(&'a str, &'a [Component])> {
    match component {
        Component::Function(name, inner) => Some((name.as_str(), inner.as_slice())),
        _ => None,
    }
}

fn parse_transform_arguments(inner: &[Component], property: &str) -> Result<Vec<Vec<Component>>, ValueError> {
    let groups = split_commas(inner);
    let mut arguments: Vec<Vec<Component>> = groups
        .into_iter()
        .map(|group| {
            let words = split_whitespace(&group);
            if words.len() > 1 {
                words
            } else {
                vec![trim(&group).to_vec()]
            }
        })
        .flatten()
        .map(|group| trim(&group).to_vec())
        .collect();
    if arguments.len() > 2 {
        return Err(ValueError::invalid(
            property,
            "transform functions take at most two arguments",
        ));
    }
    arguments.retain(|group| !group.is_empty());
    Ok(arguments)
}

fn transform_length_arg(
    component: Option<&Component>,
    context: ResolveContext,
    property: &str,
) -> Result<Option<Dimension>, ValueError> {
    let Some(component) = component else {
        return Ok(None);
    };
    if let Some(dimension) = calc_dimension(component, context, property)? {
        return Ok(Some(dimension));
    }
    Ok(length_token(component).map(|token| resolve_length(token, context)))
}

fn parse_transform(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    if keyword(components, "none") {
        return Ok(PropertyValue::Transform(Vec::new()));
    }
    let mut operations = Vec::new();
    for component in components {
        match component {
            Component::Whitespace | Component::Comment => continue,
            Component::Function(name, inner) => {
                let lower = name.to_ascii_lowercase();
                let arguments = parse_transform_arguments(inner, property)?;
                let operation = match lower.as_str() {
                    "translate" => {
                        let x = transform_length_arg(
                            arguments.first().and_then(|group| single(group)),
                            context,
                            property,
                        )?
                        .ok_or_else(|| ValueError::invalid(property, "translate() needs a length"))?;
                        let y = transform_length_arg(
                            arguments.get(1).and_then(|group| single(group)),
                            context,
                            property,
                        )?
                        .unwrap_or(Dimension::Px(0.0));
                        TransformOp::Translate { x, y }
                    }
                    "translatex" => {
                        let x = transform_length_arg(
                            arguments.first().and_then(|group| single(group)),
                            context,
                            property,
                        )?
                        .ok_or_else(|| ValueError::invalid(property, "translateX() needs a length"))?;
                        TransformOp::TranslateX(x)
                    }
                    "translatey" => {
                        let y = transform_length_arg(
                            arguments.first().and_then(|group| single(group)),
                            context,
                            property,
                        )?
                        .ok_or_else(|| ValueError::invalid(property, "translateY() needs a length"))?;
                        TransformOp::TranslateY(y)
                    }
                    "scale" => {
                        let x = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(number)
                            .ok_or_else(|| ValueError::invalid(property, "scale() needs a number"))?;
                        let y = arguments
                            .get(1)
                            .and_then(|group| single(group))
                            .and_then(number)
                            .unwrap_or(x);
                        TransformOp::Scale { x, y }
                    }
                    "scalex" => {
                        let x = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(number)
                            .ok_or_else(|| ValueError::invalid(property, "scaleX() needs a number"))?;
                        TransformOp::ScaleX(x)
                    }
                    "scaley" => {
                        let y = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(number)
                            .ok_or_else(|| ValueError::invalid(property, "scaleY() needs a number"))?;
                        TransformOp::ScaleY(y)
                    }
                    "rotate" => {
                        let angle = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(parse_angle)
                            .ok_or_else(|| ValueError::invalid(property, "rotate() needs an angle"))?;
                        TransformOp::Rotate(angle)
                    }
                    "skew" => {
                        let x = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(parse_angle)
                            .unwrap_or(0.0);
                        let y = arguments
                            .get(1)
                            .and_then(|group| single(group))
                            .and_then(parse_angle)
                            .unwrap_or(0.0);
                        TransformOp::Skew { x, y }
                    }
                    "skewx" => {
                        let x = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(parse_angle)
                            .ok_or_else(|| ValueError::invalid(property, "skewX() needs an angle"))?;
                        TransformOp::Skew { x, y: 0.0 }
                    }
                    "skewy" => {
                        let y = arguments
                            .first()
                            .and_then(|group| single(group))
                            .and_then(parse_angle)
                            .ok_or_else(|| ValueError::invalid(property, "skewY() needs an angle"))?;
                        TransformOp::Skew { x: 0.0, y }
                    }
                    other => {
                        return Err(ValueError::unsupported(
                            property,
                            format!("transform function {other}() is not supported"),
                        ))
                    }
                };
                operations.push(operation);
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected a transform function",
                ))
            }
        }
    }
    Ok(PropertyValue::Transform(operations))
}

fn parse_track(group: &[Component], context: ResolveContext, property: &str) -> Result<TrackSize, ValueError> {
    let group = trim(group);
    let component = match group {
        [component] => component,
        _ => return Err(ValueError::invalid(property, "expected one track size")),
    };
    if let Some(dimension) = calc_dimension(component, context, property)? {
        return Ok(TrackSize::Fixed(dimension));
    }
    match component {
        Component::Ident(value)
            if value.eq_ignore_ascii_case("auto")
                || value.eq_ignore_ascii_case("min-content")
                || value.eq_ignore_ascii_case("max-content") =>
        {
            Ok(TrackSize::Auto)
        }
        Component::Dimension(value, unit) if unit.eq_ignore_ascii_case("fr") => {
            if *value < 0.0 {
                Err(ValueError::invalid(property, "fr values must not be negative"))
            } else {
                Ok(TrackSize::Fraction(*value))
            }
        }
        Component::Dimension(_, _) | Component::Percentage(_) | Component::Number(_, _) => {
            let token = length_token(component)
                .ok_or_else(|| ValueError::unsupported(property, "unsupported track size"))?;
            Ok(TrackSize::Fixed(resolve_length(token, context)))
        }
        _ => Err(ValueError::invalid(property, "expected a track size")),
    }
}

fn parse_track_list(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    if keyword(components, "none") {
        return Ok(PropertyValue::TrackList(Vec::new()));
    }
    let mut tracks = Vec::new();
    for group in split_whitespace(components) {
        if let Some((name, inner)) = group.first().and_then(function_components) {
            if name.eq_ignore_ascii_case("repeat") {
                let parts = split_commas(inner);
                let count = parts
                    .first()
                    .and_then(|part| single(part))
                    .and_then(integer)
                    .ok_or_else(|| ValueError::unsupported(property, "repeat() needs a fixed count"))?;
                if count < 0 || count > 1000 {
                    return Err(ValueError::invalid(property, "repeat() count is out of range"));
                }
                let mut repeated = Vec::new();
                for part in parts.iter().skip(1) {
                    for track_group in split_whitespace(part) {
                        repeated.push(parse_track(&track_group, context, property)?);
                    }
                }
                if repeated.is_empty() {
                    return Err(ValueError::invalid(property, "repeat() has no tracks"));
                }
                for _ in 0..count {
                    tracks.extend(repeated.iter().cloned());
                }
                continue;
            }
        }
        tracks.push(parse_track(&group, context, property)?);
    }
    Ok(PropertyValue::TrackList(tracks))
}

/// Maximum number of entries accepted in a `grid-auto-columns` or
/// `grid-auto-rows` cyclic track pattern.
const MAX_GRID_AUTO_TRACKS: usize = 10_000;

fn parse_grid_auto_tracks(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "expected a track size"));
    }
    if groups.len() > MAX_GRID_AUTO_TRACKS {
        return Err(ValueError::invalid(
            property,
            format!("accepts at most {MAX_GRID_AUTO_TRACKS} track sizes"),
        ));
    }
    let mut tracks = Vec::with_capacity(groups.len());
    for group in groups {
        tracks.push(parse_track(&group, context, property)?);
    }
    Ok(PropertyValue::TrackList(tracks))
}

/// Maximum number of rows accepted in a `grid-template-areas` template.
const MAX_GRID_AREA_ROWS: usize = 1_000;

/// Maximum number of columns accepted in a `grid-template-areas` template.
const MAX_GRID_AREA_COLUMNS: usize = 1_000;

/// Maximum number of distinct named areas accepted in a
/// `grid-template-areas` template.
const MAX_GRID_AREA_NAMES: usize = 1_000;

/// Maximum length in Unicode scalar values of one area name.
const MAX_GRID_AREA_NAME_CHARS: usize = 128;

struct GridAreaBounds {
    row_start: usize,
    row_end: usize,
    column_start: usize,
    column_end: usize,
    cells: usize,
}

fn is_grid_area_ident_char(character: char) -> bool {
    character.is_ascii_alphanumeric()
        || character == '-'
        || character == '_'
        || !character.is_ascii()
}

fn is_grid_area_ident_start(character: char) -> bool {
    character == '_' || character.is_ascii_alphabetic() || !character.is_ascii()
}

fn is_valid_grid_area_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first == '-' {
        match chars.next() {
            Some(second) if second == '-' || is_grid_area_ident_start(second) => {}
            _ => return false,
        }
    } else if !is_grid_area_ident_start(first) {
        return false;
    }
    chars.all(is_grid_area_ident_char)
}

fn parse_grid_template_row(
    row: &str,
    property: &str,
    row_index: usize,
) -> Result<Vec<Option<String>>, ValueError> {
    let chars: Vec<char> = row.chars().collect();
    let mut cells = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{000C}') {
            index += 1;
            continue;
        }
        if character == '.' {
            while index < chars.len() && chars[index] == '.' {
                index += 1;
            }
            if cells.len() >= MAX_GRID_AREA_COLUMNS {
                return Err(ValueError::invalid(
                    property,
                    format!("grid-template-areas accepts at most {MAX_GRID_AREA_COLUMNS} columns"),
                ));
            }
            cells.push(None);
            continue;
        }
        if is_grid_area_ident_char(character) {
            let start = index;
            while index < chars.len() && is_grid_area_ident_char(chars[index]) {
                index += 1;
            }
            if index - start > MAX_GRID_AREA_NAME_CHARS {
                return Err(ValueError::invalid(
                    property,
                    format!(
                        "grid-template-areas area names must be at most {MAX_GRID_AREA_NAME_CHARS} characters"
                    ),
                ));
            }
            let name: String = chars[start..index].iter().collect();
            if !is_valid_grid_area_ident(&name) {
                return Err(ValueError::invalid(
                    property,
                    format!("grid-template-areas cell \"{name}\" is not a valid CSS identifier"),
                ));
            }
            if cells.len() >= MAX_GRID_AREA_COLUMNS {
                return Err(ValueError::invalid(
                    property,
                    format!("grid-template-areas accepts at most {MAX_GRID_AREA_COLUMNS} columns"),
                ));
            }
            cells.push(Some(name));
            continue;
        }
        return Err(ValueError::invalid(
            property,
            format!(
                "grid-template-areas row {} contains an invalid cell token",
                row_index + 1
            ),
        ));
    }
    if cells.is_empty() {
        return Err(ValueError::invalid(
            property,
            "grid-template-areas rows must contain at least one cell",
        ));
    }
    Ok(cells)
}

fn parse_grid_template_areas(
    components: &[Component],
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let trimmed = trim(components);
    if trimmed.is_empty() {
        return Err(ValueError::invalid(
            property,
            "expected none or one or more quoted strings",
        ));
    }
    if let Some(Component::Ident(value)) = single(trimmed) {
        let keyword = value.to_ascii_lowercase();
        if keyword == "none" {
            return Ok(PropertyValue::GridTemplateAreas(GridTemplateAreas::default()));
        }
        if is_css_wide_keyword(&keyword) {
            return Err(ValueError::unsupported(
                property,
                format!("{property}: {value} CSS-wide keyword is outside the supported subset"),
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected none or one or more quoted strings",
        ));
    }
    let groups = split_whitespace(trimmed);
    let mut row_texts: Vec<&str> = Vec::with_capacity(groups.len());
    for group in &groups {
        let Some(component) = single(group) else {
            return Err(ValueError::invalid(
                property,
                "expected none or one or more quoted strings",
            ));
        };
        match component {
            Component::String(text) => row_texts.push(text.as_str()),
            Component::Function(name, _) => {
                return Err(ValueError::unsupported(
                    property,
                    format!("{property}: {name}() is outside the supported subset"),
                ));
            }
            Component::Ident(value) if is_css_wide_keyword(&value.to_ascii_lowercase()) => {
                return Err(ValueError::unsupported(
                    property,
                    format!("{property}: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected none or one or more quoted strings",
                ))
            }
        }
    }
    if row_texts.len() > MAX_GRID_AREA_ROWS {
        return Err(ValueError::invalid(
            property,
            format!("grid-template-areas accepts at most {MAX_GRID_AREA_ROWS} rows"),
        ));
    }
    let mut bounds: BTreeMap<String, GridAreaBounds> = BTreeMap::new();
    let mut expected_columns: Option<usize> = None;
    for (row_index, text) in row_texts.iter().enumerate() {
        let cells = parse_grid_template_row(text, property, row_index)?;
        match expected_columns {
            None => expected_columns = Some(cells.len()),
            Some(columns) if columns != cells.len() => {
                return Err(ValueError::invalid(
                    property,
                    "grid-template-areas rows must have the same number of cells",
                ))
            }
            _ => {}
        }
        for (column_index, cell) in cells.into_iter().enumerate() {
            let Some(name) = cell else {
                continue;
            };
            if !bounds.contains_key(&name) && bounds.len() >= MAX_GRID_AREA_NAMES {
                return Err(ValueError::invalid(
                    property,
                    format!("grid-template-areas accepts at most {MAX_GRID_AREA_NAMES} named areas"),
                ));
            }
            let entry = bounds.entry(name).or_insert(GridAreaBounds {
                row_start: row_index,
                row_end: row_index,
                column_start: column_index,
                column_end: column_index,
                cells: 0,
            });
            entry.row_start = entry.row_start.min(row_index);
            entry.row_end = entry.row_end.max(row_index);
            entry.column_start = entry.column_start.min(column_index);
            entry.column_end = entry.column_end.max(column_index);
            entry.cells += 1;
        }
    }
    for (name, area) in &bounds {
        let rows = area.row_end - area.row_start + 1;
        let columns = area.column_end - area.column_start + 1;
        if area.cells != rows.saturating_mul(columns) {
            return Err(ValueError::invalid(
                property,
                format!("grid-template-areas area \"{name}\" is not a single filled rectangle"),
            ));
        }
    }
    let areas = bounds
        .into_iter()
        .map(|(name, area)| {
            (
                name,
                crate::style::GridArea {
                    row_start: area.row_start,
                    column_start: area.column_start,
                    row_end: area.row_end + 1,
                    column_end: area.column_end + 1,
                },
            )
        })
        .collect();
    Ok(PropertyValue::GridTemplateAreas(GridTemplateAreas {
        areas,
        row_count: row_texts.len(),
        column_count: expected_columns.unwrap_or(0),
    }))
}

fn parse_grid_placement(components: &[Component], property: &str) -> Result<GridPlacement, ValueError> {
    if let Some(component) = single(components) {
        if let Component::Ident(value) = component {
            if value.eq_ignore_ascii_case("auto") {
                return Ok(GridPlacement::Auto);
            }
            let keyword = value.to_ascii_lowercase();
            if is_css_wide_keyword(&keyword) {
                return Err(ValueError::unsupported(
                    property,
                    format!("{property}: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            if keyword == "span" {
                return Err(ValueError::unsupported(
                    property,
                    "supported grid placements are auto, <line>, span <count> and <custom-ident>",
                ));
            }
            return Ok(GridPlacement::NamedArea(value.clone()));
        }
        if let Some(value) = integer(component) {
            if value == 0 {
                return Err(ValueError::invalid(property, "grid lines are one-based"));
            }
            if value < 0 {
                return Err(ValueError::unsupported(property, "negative grid lines are not supported"));
            }
            return Ok(GridPlacement::Line(value));
        }
        return Err(ValueError::unsupported(
            property,
            "supported grid placements are auto, <line>, span <count> and <custom-ident>",
        ));
    }
    let words = split_whitespace(components);
    if words.len() == 2
        && words.first().and_then(|word| single(word)).is_some_and(|component| is_ident(component, "span"))
    {
        if let Some(count) = words.get(1).and_then(|word| single(word)).and_then(integer) {
            if count >= 1 {
                return Ok(GridPlacement::Span(count as u32));
            }
        }
    }
    Err(ValueError::invalid(property, "expected a grid placement"))
}

fn parse_grid_line(components: &[Component], property: &str) -> Result<GridLine, ValueError> {
    let mut start_components: Vec<Component> = Vec::new();
    let mut end_components: Vec<Component> = Vec::new();
    let mut after_slash = false;
    for component in components {
        match component {
            Component::Delim('/') => after_slash = true,
            Component::Whitespace | Component::Comment => {
                start_components.push(Component::Whitespace);
                end_components.push(Component::Whitespace);
            }
            other => {
                if after_slash {
                    end_components.push(other.clone());
                } else {
                    start_components.push(other.clone());
                }
            }
        }
    }
    let start = parse_grid_placement(&start_components, property)?;
    let end = if after_slash {
        parse_grid_placement(&end_components, property)?
    } else if matches!(start, GridPlacement::NamedArea(_)) {
        start.clone()
    } else {
        GridPlacement::Auto
    };
    Ok(GridLine { start, end })
}

fn parse_grid_area_shorthand(
    components: &[Component],
    property: &str,
) -> Result<(GridPlacement, GridPlacement, GridPlacement, GridPlacement), ValueError> {
    let mut groups: Vec<Vec<Component>> = Vec::new();
    let mut current: Vec<Component> = Vec::new();
    for component in components {
        if matches!(component, Component::Delim('/')) {
            groups.push(std::mem::take(&mut current));
        } else {
            current.push(component.clone());
        }
    }
    groups.push(current);
    if groups.is_empty() || groups.len() > 4 {
        return Err(ValueError::invalid(
            property,
            "expected one to four grid lines separated by /",
        ));
    }
    let mut sides = Vec::with_capacity(groups.len());
    for group in &groups {
        if trim(group).is_empty() {
            return Err(ValueError::invalid(
                property,
                "expected one to four grid lines separated by /",
            ));
        }
        sides.push(parse_grid_placement(group, property)?);
    }
    let row_start = sides[0].clone();
    let column_start = match sides.get(1) {
        Some(value) => value.clone(),
        None if matches!(row_start, GridPlacement::NamedArea(_)) => row_start.clone(),
        None => GridPlacement::Auto,
    };
    let row_end = match sides.get(2) {
        Some(value) => value.clone(),
        None if matches!(row_start, GridPlacement::NamedArea(_)) => row_start.clone(),
        None => GridPlacement::Auto,
    };
    let column_end = match sides.get(3) {
        Some(value) => value.clone(),
        None if matches!(column_start, GridPlacement::NamedArea(_)) => column_start.clone(),
        None => GridPlacement::Auto,
    };
    Ok((row_start, column_start, row_end, column_end))
}


fn parse_non_negative_number(components: &[Component], property: &str) -> Result<f32, ValueError> {
    let value = single(components)
        .and_then(number)
        .ok_or_else(|| ValueError::invalid(property, "expected a number"))?;
    if value < 0.0 || !value.is_finite() {
        return Err(ValueError::invalid(property, "expected a non-negative number"));
    }
    Ok(value)
}

fn parse_opacity(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let value = match single(components) {
        Some(Component::Number(value, _)) => *value,
        Some(Component::Percentage(fraction)) => *fraction,
        _ => return Err(ValueError::invalid(property, "expected a number or percentage")),
    };
    Ok(PropertyValue::Opacity(value.clamp(0.0, 1.0)))
}

fn parse_line_height(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected a line height"))?;
    if is_ident(component, "normal") {
        return Ok(PropertyValue::LineHeight(LineHeight::Normal));
    }
    if let Some(value) = calc_value(component, context, property)? {
        let is_number = matches!(&value, CalcValue::Number(_));
        return if is_number {
            let number = value.into_number(property)?;
            if number < 0.0 {
                return Err(calc_invalid_value(
                    property,
                    "line height must not be negative",
                ));
            }
            Ok(PropertyValue::LineHeight(LineHeight::Number(number)))
        } else {
            let px = value.into_px(context.font_size, property)?;
            if px < 0.0 {
                return Err(calc_invalid_value(
                    property,
                    "line height must not be negative",
                ));
            }
            Ok(PropertyValue::LineHeight(LineHeight::Px(px)))
        };
    }
    if let Some(value) = number(component) {
        return Ok(PropertyValue::LineHeight(LineHeight::Number(value)));
    }
    if let Component::Percentage(fraction) = component {
        // Percentages compute to a length against this element's font-size and
        // descendants inherit that computed length, unlike unitless numbers.
        return Ok(PropertyValue::LineHeight(LineHeight::Px(
            fraction * context.font_size,
        )));
    }
    let token = length_token(component)
        .ok_or_else(|| ValueError::unsupported(property, "unsupported line-height"))?;
    let value = resolve_absolute(token, context, property)?;
    if value < 0.0 {
        return Err(ValueError::invalid(property, "line height must not be negative"));
    }
    Ok(PropertyValue::LineHeight(LineHeight::Px(value)))
}

fn parse_text_align(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "left" | "start" => Ok(PropertyValue::TextAlign(TextAlign::Left)),
            "center" => Ok(PropertyValue::TextAlign(TextAlign::Center)),
            "right" | "end" => Ok(PropertyValue::TextAlign(TextAlign::Right)),
            "justify" => Ok(PropertyValue::TextAlign(TextAlign::Justify)),
            other => Err(ValueError::unsupported(
                property,
                format!("text-align: {other} is not supported"),
            )),
        },
        None => Err(ValueError::invalid(property, "expected a text alignment")),
    }
}

fn parse_vertical_align(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let component = single(components).ok_or_else(|| {
        ValueError::invalid(
            property,
            "expected a single vertical-align keyword or length",
        )
    })?;
    if let Component::Ident(word) = component {
        let lower = word.to_ascii_lowercase();
        let align = match lower.as_str() {
            "baseline" => VerticalAlign::Baseline,
            "middle" => VerticalAlign::Middle,
            "top" => VerticalAlign::Top,
            "bottom" => VerticalAlign::Bottom,
            "text-top" => VerticalAlign::TextTop,
            "text-bottom" => VerticalAlign::TextBottom,
            "sub" => VerticalAlign::Sub,
            "super" => VerticalAlign::Super,
            _ => {
                return Err(ValueError::unsupported(
                    property,
                    format!("vertical-align: {lower} is not supported"),
                ))
            }
        };
        return Ok(PropertyValue::VerticalAlign(align));
    }
    let dimension = if let Some(dimension) = calc_dimension(component, context, property)? {
        dimension
    } else {
        match component {
            Component::Function(_, _) => {
                return Err(ValueError::unsupported(
                    property,
                    "only calc(), min(), max(), and clamp() are supported as functions in vertical-align",
                ));
            }
            Component::Number(value, _) if *value != 0.0 => {
                return Err(ValueError::invalid(
                    property,
                    "vertical-align requires a length (only unitless 0 is allowed)",
                ));
            }
            _ => {
                let token = length_token(component).ok_or_else(|| {
                    ValueError::unsupported(
                        property,
                        "expected a vertical-align keyword or a px, em, rem, percentage, or calc() length",
                    )
                })?;
                resolve_length(token, context)
            }
        }
    };
    let finite = match &dimension {
        Dimension::Px(value) => value.is_finite(),
        Dimension::Percent(fraction) => fraction.is_finite(),
        Dimension::Calc { px, percent } => px.is_finite() && percent.is_finite(),
        Dimension::Math(function) => {
            function.resolve(0.0).is_some() && function.resolve(1.0).is_some()
        }
        Dimension::Auto | Dimension::None => false,
    };
    if !finite {
        return Err(ValueError::invalid(
            property,
            "vertical-align length must be finite",
        ));
    }
    let dimension = match dimension {
        Dimension::Px(value) if value == 0.0 => Dimension::Px(0.0),
        Dimension::Percent(value) if value == 0.0 => Dimension::Percent(0.0),
        Dimension::Calc { px, percent } => Dimension::Calc {
            px: if px == 0.0 { 0.0 } else { px },
            percent: if percent == 0.0 { 0.0 } else { percent },
        },
        other => other,
    };
    Ok(PropertyValue::VerticalAlign(VerticalAlign::Offset(dimension)))
}

fn parse_text_transform(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "none" => Ok(PropertyValue::TextTransform(TextTransform::None)),
            "uppercase" => Ok(PropertyValue::TextTransform(TextTransform::Uppercase)),
            "lowercase" => Ok(PropertyValue::TextTransform(TextTransform::Lowercase)),
            "capitalize" => Ok(PropertyValue::TextTransform(TextTransform::Capitalize)),
            other => Err(ValueError::unsupported(
                property,
                format!("text-transform: {other} is not supported"),
            )),
        },
        None => Err(ValueError::invalid(property, "expected a text transform")),
    }
}

fn parse_white_space(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let Some(component) = single(components) else {
        return Err(ValueError::invalid(property, "expected a single white-space keyword"));
    };
    let Component::Ident(value) = component else {
        return Err(ValueError::invalid(property, "expected a white-space keyword"));
    };
    let value = value.to_ascii_lowercase();
    let mode = match value.as_str() {
        "normal" => WhiteSpace::Normal,
        "nowrap" => WhiteSpace::NoWrap,
        "pre" => WhiteSpace::Pre,
        "pre-wrap" => WhiteSpace::PreWrap,
        "pre-line" => WhiteSpace::PreLine,
        "break-spaces" => WhiteSpace::BreakSpaces,
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("white-space: {other} is not supported"),
            ))
        }
    };
    Ok(PropertyValue::WhiteSpace(mode))
}

fn parse_overflow_wrap(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let Some(component) = single(components) else {
        return Err(ValueError::invalid(property, "expected a single overflow-wrap keyword"));
    };
    let Component::Ident(value) = component else {
        return Err(ValueError::invalid(property, "expected an overflow-wrap keyword"));
    };
    let value = value.to_ascii_lowercase();
    let mode = match value.as_str() {
        "normal" => OverflowWrap::Normal,
        "break-word" => OverflowWrap::BreakWord,
        "anywhere" => OverflowWrap::Anywhere,
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("overflow-wrap: {other} is not supported"),
            ))
        }
    };
    Ok(PropertyValue::OverflowWrap(mode))
}

fn parse_word_break(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let Some(component) = single(components) else {
        return Err(ValueError::invalid(property, "expected a single word-break keyword"));
    };
    let Component::Ident(value) = component else {
        return Err(ValueError::invalid(property, "expected a word-break keyword"));
    };
    let value = value.to_ascii_lowercase();
    let mode = match value.as_str() {
        "normal" => WordBreak::Normal,
        "break-all" => WordBreak::BreakAll,
        "keep-all" => WordBreak::KeepAll,
        other => {
            return Err(ValueError::unsupported(
                property,
                format!("word-break: {other} is not supported"),
            ))
        }
    };
    Ok(PropertyValue::WordBreak(mode))
}

fn parse_overflow(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "visible" => Ok(PropertyValue::Overflow(Overflow::Visible)),
            "hidden" => Ok(PropertyValue::Overflow(Overflow::Hidden)),
            "scroll" => Ok(PropertyValue::Overflow(Overflow::Scroll)),
            "auto" => Ok(PropertyValue::Overflow(Overflow::Auto)),
            other => Err(ValueError::unsupported(
                property,
                format!("overflow: {other} is not supported"),
            )),
        },
        None => Err(ValueError::invalid(property, "expected an overflow keyword")),
    }
}

fn parse_text_overflow(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a text-overflow keyword"));
    }
    let groups = split_whitespace(components);
    if groups.len() > 1 {
        let all_keywords = groups.iter().all(|group| {
            matches!(
                single(group),
                Some(Component::Ident(value))
                    if value.eq_ignore_ascii_case("clip") || value.eq_ignore_ascii_case("ellipsis")
            )
        });
        if groups.len() == 2 && all_keywords {
            return Err(ValueError::unsupported(
                property,
                "two-value text-overflow is outside the supported subset",
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected a single text-overflow keyword",
        ));
    }
    let Some(component) = single(tokens) else {
        return Err(ValueError::invalid(property, "expected a single text-overflow keyword"));
    };
    match component {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            match keyword.as_str() {
                "clip" => Ok(PropertyValue::TextOverflow(TextOverflow::Clip)),
                "ellipsis" => Ok(PropertyValue::TextOverflow(TextOverflow::Ellipsis)),
                "inherit" | "initial" | "unset" | "revert" | "revert-layer" => Err(
                    ValueError::unsupported(
                        property,
                        format!("text-overflow: {value} CSS-wide keyword is outside the supported subset"),
                    ),
                ),
                other => Err(ValueError::unsupported(
                    property,
                    format!("text-overflow: {other} is outside the supported subset"),
                )),
            }
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("text-overflow: {name}() is outside the supported subset"),
        )),
        _ => Err(ValueError::invalid(
            property,
            "expected a text-overflow keyword",
        )),
    }
}


fn list_style_type_keyword(keyword: &str) -> Option<ListStyleType> {
    match keyword {
        "none" => Some(ListStyleType::None),
        "disc" => Some(ListStyleType::Disc),
        "circle" => Some(ListStyleType::Circle),
        "square" => Some(ListStyleType::Square),
        "decimal" => Some(ListStyleType::Decimal),
        "decimal-leading-zero" => Some(ListStyleType::DecimalLeadingZero),
        "lower-alpha" | "lower-latin" => Some(ListStyleType::LowerAlpha),
        "upper-alpha" | "upper-latin" => Some(ListStyleType::UpperAlpha),
        "lower-roman" => Some(ListStyleType::LowerRoman),
        "upper-roman" => Some(ListStyleType::UpperRoman),
        _ => None,
    }
}

fn list_style_position_keyword(keyword: &str) -> Option<ListStylePosition> {
    match keyword {
        "inside" => Some(ListStylePosition::Inside),
        "outside" => Some(ListStylePosition::Outside),
        _ => None,
    }
}

fn parse_list_style_type(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a list-style-type keyword"));
    }
    if tokens.len() > 1 {
        if tokens
            .iter()
            .any(|token| matches!(token, Component::Function(_, _) | Component::Url(_)))
        {
            return Err(ValueError::unsupported(
                property,
                "list-style-type functions are outside the supported subset",
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected a single list-style-type keyword",
        ));
    }
    match &tokens[0] {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            if is_css_wide_keyword(&keyword) {
                return Err(ValueError::unsupported(
                    property,
                    format!("list-style-type: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            if let Some(kind) = list_style_type_keyword(&keyword) {
                return Ok(PropertyValue::ListStyleType(kind));
            }
            Err(ValueError::unsupported(
                property,
                format!("list-style-type: {value} is outside the supported subset"),
            ))
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("list-style-type: {name}() is outside the supported subset"),
        )),
        Component::Url(_) => Err(ValueError::unsupported(
            property,
            "list-style-type: url() is outside the supported subset",
        )),
        _ => Err(ValueError::invalid(property, "expected a list-style-type keyword")),
    }
}

fn parse_list_style_position(
    components: &[Component],
    property: &str,
) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a list-style-position keyword"));
    }
    if tokens.len() > 1 {
        if tokens
            .iter()
            .any(|token| matches!(token, Component::Function(_, _) | Component::Url(_)))
        {
            return Err(ValueError::unsupported(
                property,
                "list-style-position functions are outside the supported subset",
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected a single list-style-position keyword",
        ));
    }
    match &tokens[0] {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            if is_css_wide_keyword(&keyword) {
                return Err(ValueError::unsupported(
                    property,
                    format!("list-style-position: {value} CSS-wide keyword is outside the supported subset"),
                ));
            }
            if let Some(kind) = list_style_position_keyword(&keyword) {
                return Ok(PropertyValue::ListStylePosition(kind));
            }
            Err(ValueError::unsupported(
                property,
                format!("list-style-position: {value} is outside the supported subset"),
            ))
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("list-style-position: {name}() is outside the supported subset"),
        )),
        Component::Url(_) => Err(ValueError::unsupported(
            property,
            "list-style-position: url() is outside the supported subset",
        )),
        _ => Err(ValueError::invalid(property, "expected a single list-style-position keyword")),
    }
}

fn parse_list_style_shorthand(
    components: &[Component],
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "expected a list-style value"));
    }
    if groups.len() > 3 {
        return Err(ValueError::invalid(
            property,
            "expected at most three list-style components",
        ));
    }
    let mut style_type: Option<ListStyleType> = None;
    let mut none_count = 0usize;
    let mut position: Option<ListStylePosition> = None;
    for group in groups {
        let component = match single(&group) {
            Some(component) => component,
            None => {
                if group
                    .iter()
                    .any(|token| matches!(token, Component::Function(_, _) | Component::Url(_)))
                {
                    return Err(ValueError::unsupported(
                        property,
                        "list-style functions are outside the supported subset",
                    ));
                }
                return Err(ValueError::invalid(property, "expected a single list-style component"));
            }
        };
        match component {
            Component::Ident(value) => {
                let keyword = value.to_ascii_lowercase();
                if is_css_wide_keyword(&keyword) {
                    return Err(ValueError::unsupported(
                        property,
                        format!("list-style: {value} CSS-wide keyword is outside the supported subset"),
                    ));
                }
                if let Some(kind) = list_style_position_keyword(&keyword) {
                    if position.is_some() {
                        return Err(ValueError::invalid(
                            property,
                            "duplicate list-style-position in list-style shorthand",
                        ));
                    }
                    position = Some(kind);
                    continue;
                }
                if keyword == "none" {
                    if style_type.is_some_and(|kind| kind != ListStyleType::None) && none_count > 0 {
                        return Err(ValueError::invalid(
                            property,
                            "duplicate none image in list-style shorthand",
                        ));
                    }
                    none_count += 1;
                    if none_count > 2 {
                        return Err(ValueError::invalid(
                            property,
                            "too many none values in list-style shorthand",
                        ));
                    }
                    if style_type.is_none() {
                        style_type = Some(ListStyleType::None);
                    }
                    continue;
                }
                if let Some(kind) = list_style_type_keyword(&keyword) {
                    if style_type.is_some_and(|current| current != ListStyleType::None) {
                        return Err(ValueError::invalid(
                            property,
                            "duplicate list-style-type in list-style shorthand",
                        ));
                    }
                    if style_type == Some(ListStyleType::None) && none_count >= 2 {
                        return Err(ValueError::invalid(
                            property,
                            "conflicting none and list-style-type in list-style shorthand",
                        ));
                    }
                    style_type = Some(kind);
                    continue;
                }
                return Err(ValueError::unsupported(
                    property,
                    format!("list-style: {value} is outside the supported subset"),
                ));
            }
            Component::Function(name, _) => {
                return Err(ValueError::unsupported(
                    property,
                    format!("list-style: {name}() is outside the supported subset"),
                ));
            }
            Component::Url(_) => {
                return Err(ValueError::unsupported(
                    property,
                    "list-style: url() is outside the supported subset",
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected a list-style keyword",
                ));
            }
        }
    }
    Ok(vec![
        (
            PropertyId::ListStyleType,
            PropertyValue::ListStyleType(style_type.unwrap_or(ListStyleType::Disc)),
        ),
        (
            PropertyId::ListStylePosition,
            PropertyValue::ListStylePosition(position.unwrap_or(ListStylePosition::Outside)),
        ),
    ])
}

fn is_css_wide_keyword(keyword: &str) -> bool {
    matches!(
        keyword,
        "inherit" | "initial" | "unset" | "revert" | "revert-layer"
    )
}

fn parse_float(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a float keyword"));
    }
    let groups = split_whitespace(components);
    if groups.len() > 1 {
        let all_keywords = groups
            .iter()
            .all(|group| matches!(single(group), Some(Component::Ident(_))));
        if groups.len() == 2 && all_keywords {
            return Err(ValueError::unsupported(
                property,
                "two-keyword float values are outside the supported subset",
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected a single float keyword",
        ));
    }
    let Some(component) = single(tokens) else {
        return Err(ValueError::invalid(property, "expected a single float keyword"));
    };
    match component {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            match keyword.as_str() {
                "none" => Ok(PropertyValue::Float(Float::None)),
                "left" => Ok(PropertyValue::Float(Float::Left)),
                "right" => Ok(PropertyValue::Float(Float::Right)),
                other if is_css_wide_keyword(other) => Err(ValueError::unsupported(
                    property,
                    format!("float: {value} CSS-wide keyword is outside the supported subset"),
                )),
                other => Err(ValueError::unsupported(
                    property,
                    format!("float: {other} is outside the supported subset"),
                )),
            }
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("float: {name}() is outside the supported subset"),
        )),
        _ => Err(ValueError::invalid(
            property,
            "expected a float keyword",
        )),
    }
}

fn parse_clear(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let tokens = trim(components);
    if tokens.is_empty() {
        return Err(ValueError::invalid(property, "expected a clear keyword"));
    }
    let groups = split_whitespace(components);
    if groups.len() > 1 {
        let all_keywords = groups
            .iter()
            .all(|group| matches!(single(group), Some(Component::Ident(_))));
        if groups.len() == 2 && all_keywords {
            return Err(ValueError::unsupported(
                property,
                "two-keyword clear values are outside the supported subset",
            ));
        }
        return Err(ValueError::invalid(
            property,
            "expected a single clear keyword",
        ));
    }
    let Some(component) = single(tokens) else {
        return Err(ValueError::invalid(property, "expected a single clear keyword"));
    };
    match component {
        Component::Ident(value) => {
            let keyword = value.to_ascii_lowercase();
            match keyword.as_str() {
                "none" => Ok(PropertyValue::Clear(Clear::None)),
                "left" => Ok(PropertyValue::Clear(Clear::Left)),
                "right" => Ok(PropertyValue::Clear(Clear::Right)),
                "both" => Ok(PropertyValue::Clear(Clear::Both)),
                other if is_css_wide_keyword(other) => Err(ValueError::unsupported(
                    property,
                    format!("clear: {value} CSS-wide keyword is outside the supported subset"),
                )),
                other => Err(ValueError::unsupported(
                    property,
                    format!("clear: {other} is outside the supported subset"),
                )),
            }
        }
        Component::Function(name, _) => Err(ValueError::unsupported(
            property,
            format!("clear: {name}() is outside the supported subset"),
        )),
        _ => Err(ValueError::invalid(
            property,
            "expected a clear keyword",
        )),
    }
}

fn parse_font_weight(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match single(components) {
        Some(Component::Ident(value)) if value.eq_ignore_ascii_case("normal") => {
            Ok(PropertyValue::FontWeight(400))
        }
        Some(Component::Ident(value)) if value.eq_ignore_ascii_case("bold") => {
            Ok(PropertyValue::FontWeight(700))
        }
        Some(Component::Ident(value)) if value.eq_ignore_ascii_case("bolder") => {
            Ok(PropertyValue::FontWeight(700))
        }
        Some(Component::Ident(value)) if value.eq_ignore_ascii_case("lighter") => {
            Ok(PropertyValue::FontWeight(300))
        }
        Some(Component::Number(value, _)) if (100.0..=900.0).contains(value) && value % 100.0 == 0.0 => {
            Ok(PropertyValue::FontWeight(*value as u16))
        }
        _ => Err(ValueError::invalid(property, "expected a font weight")),
    }
}

fn parse_font_style(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "normal" => Ok(PropertyValue::FontStyle(FontStyle::Normal)),
            "italic" => Ok(PropertyValue::FontStyle(FontStyle::Italic)),
            "oblique" => Ok(PropertyValue::FontStyle(FontStyle::Oblique)),
            other => Err(ValueError::unsupported(
                property,
                format!("font-style: {other} is not supported"),
            )),
        },
        None => Err(ValueError::invalid(property, "expected a font style")),
    }
}

fn parse_font_family(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let mut families = Vec::new();
    for group in split_commas(components) {
        let group = trim(&group);
        if group.is_empty() {
            continue;
        }
        match group {
            [Component::String(value)] => families.push(value.clone()),
            components => {
                let mut name = String::new();
                for component in components {
                    match component {
                        Component::Ident(value) => {
                            if !name.is_empty() {
                                name.push(' ');
                            }
                            name.push_str(value);
                        }
                        Component::Whitespace => {}
                        _ => {
                            return Err(ValueError::unsupported(
                                property,
                                "unsupported font-family syntax",
                            ))
                        }
                    }
                }
                if name.is_empty() {
                    return Err(ValueError::invalid(property, "empty font family"));
                }
                families.push(name);
            }
        }
    }
    if families.is_empty() {
        return Err(ValueError::invalid(property, "expected a font family"));
    }
    Ok(PropertyValue::FontFamily(families))
}

fn validate_font_size(size: f32, property: &str, from_calc: bool) -> Result<f32, ValueError> {
    let invalid = |detail: String| {
        if from_calc {
            calc_invalid_value(property, detail)
        } else {
            ValueError::invalid(property, detail)
        }
    };
    if !size.is_finite() {
        return Err(invalid("font-size must be finite".to_owned()));
    }
    if size <= 0.0 {
        return Err(invalid("font-size must be positive".to_owned()));
    }
    if size > MAX_FONT_SIZE {
        return Err(invalid(format!(
            "font-size must not exceed {MAX_FONT_SIZE}px"
        )));
    }
    Ok(size)
}

fn parse_font_size(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected a font size"))?;
    if let Component::Ident(value) = component {
        let size = match value.to_ascii_lowercase().as_str() {
            "medium" => 16.0,
            "small" => 13.0,
            "large" => 18.0,
            other => {
                return Err(ValueError::unsupported(
                    property,
                    format!("font-size keyword \"{other}\" is not supported"),
                ))
            }
        };
        let size = validate_font_size(size, property, false)?;
        return Ok(PropertyValue::FontSize(size));
    }
    if let Some(value) = calc_value(
        component,
        ResolveContext {
            font_size: context.parent_font_size,
            ..context
        },
        property,
    )? {
        let size = value.into_px(context.parent_font_size, property)?;
        let size = validate_font_size(size, property, true)?;
        return Ok(PropertyValue::FontSize(size));
    }
    let token = length_token(component)
        .ok_or_else(|| ValueError::unsupported(property, "expected px, em, rem, or %"))?;
    let size = match token {
        LengthToken::Px(value) => value,
        LengthToken::Em(value) => value * context.parent_font_size,
        LengthToken::Rem(value) => value * context.root_font_size,
        LengthToken::Percent(fraction) => fraction * context.parent_font_size,
    };
    let size = validate_font_size(size, property, false)?;
    Ok(PropertyValue::FontSize(size))
}

fn parse_keyword_list<T: Copy>(
    components: &[Component],
    property: &str,
    lookup: impl Fn(&str) -> Option<T>,
) -> Result<Vec<T>, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        let Some(word) = keyword_value(&group) else {
            return Err(ValueError::invalid(property, "expected a keyword list"));
        };
        let value = lookup(&word.to_ascii_lowercase())
            .ok_or_else(|| ValueError::unsupported(property, format!("unsupported keyword {word}")))?;
        values.push(value);
    }
    Ok(values)
}

fn parse_transition_property(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        match keyword_value(&group) {
            Some(value) => values.push(value.to_ascii_lowercase()),
            None => return Err(ValueError::invalid(property, "expected a property name")),
        }
    }
    Ok(PropertyValue::StringList(values))
}

fn parse_string_list(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        match trim(&group) {
            [Component::Ident(value)] => values.push(value.clone()),
            [Component::String(value)] => values.push(value.clone()),
            _ => return Err(ValueError::invalid(property, "expected a name list")),
        }
    }
    Ok(PropertyValue::StringList(values))
}

fn parse_duration_list(
    components: &[Component],
    property: &str,
    allow_negative: bool,
) -> Result<PropertyValue, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "expected a duration"))?;
        let duration = parse_time(component, property)?;
        if !allow_negative && duration < 0.0 {
            return Err(ValueError::invalid(property, "durations must not be negative"));
        }
        values.push(duration);
    }
    Ok(PropertyValue::DurationList(values))
}

fn parse_easing_list(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        values.push(parse_easing(&group, property)?);
    }
    Ok(PropertyValue::EasingList(values))
}

fn parse_iteration_list(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let mut values = Vec::new();
    for group in split_commas(components) {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "expected an iteration count"))?;
        if is_ident(component, "infinite") {
            values.push(IterationCount::Infinite);
            continue;
        }
        let value = number(component)
            .ok_or_else(|| ValueError::invalid(property, "expected a number or infinite"))?;
        if value < 0.0 {
            return Err(ValueError::invalid(property, "iteration count must not be negative"));
        }
        values.push(IterationCount::Finite(f64::from(value)));
    }
    Ok(PropertyValue::IterationList(values))
}

fn parse_direction_list(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let values = parse_keyword_list(components, property, |value| match value {
        "normal" => Some(AnimationDirection::Normal),
        "reverse" => Some(AnimationDirection::Reverse),
        "alternate" => Some(AnimationDirection::Alternate),
        "alternate-reverse" => Some(AnimationDirection::AlternateReverse),
        _ => None,
    })?;
    Ok(PropertyValue::DirectionList(values))
}

fn parse_fill_mode_list(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    let values = parse_keyword_list(components, property, |value| match value {
        "none" => Some(AnimationFillMode::None),
        "forwards" => Some(AnimationFillMode::Forwards),
        "backwards" => Some(AnimationFillMode::Backwards),
        "both" => Some(AnimationFillMode::Both),
        _ => None,
    })?;
    Ok(PropertyValue::FillModeList(values))
}

fn parse_flex_direction(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "row" => Ok(PropertyValue::FlexDirection(FlexDirection::Row)),
            "row-reverse" => Ok(PropertyValue::FlexDirection(FlexDirection::RowReverse)),
            "column" => Ok(PropertyValue::FlexDirection(FlexDirection::Column)),
            "column-reverse" => Ok(PropertyValue::FlexDirection(FlexDirection::ColumnReverse)),
            other => Err(ValueError::unsupported(property, format!("flex-direction: {other}"))),
        },
        None => Err(ValueError::invalid(property, "expected a flex direction")),
    }
}

fn parse_flex_wrap(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "nowrap" => Ok(PropertyValue::FlexWrap(FlexWrap::NoWrap)),
            "wrap" => Ok(PropertyValue::FlexWrap(FlexWrap::Wrap)),
            "wrap-reverse" => Ok(PropertyValue::FlexWrap(FlexWrap::WrapReverse)),
            other => Err(ValueError::unsupported(property, format!("flex-wrap: {other}"))),
        },
        None => Err(ValueError::invalid(property, "expected a flex wrap keyword")),
    }
}

fn parse_justify(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    justify_content_value(components, property).map(PropertyValue::JustifyContent)
}

fn justify_content_value(
    components: &[Component],
    property: &str,
) -> Result<JustifyContent, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "normal" | "flex-start" | "start" | "left" => Ok(JustifyContent::FlexStart),
            "flex-end" | "end" | "right" => Ok(JustifyContent::FlexEnd),
            "center" => Ok(JustifyContent::Center),
            "space-between" => Ok(JustifyContent::SpaceBetween),
            "space-around" => Ok(JustifyContent::SpaceAround),
            "space-evenly" => Ok(JustifyContent::SpaceEvenly),
            "stretch" => Ok(JustifyContent::Stretch),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_align_items(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    align_items_value(components, property).map(PropertyValue::AlignItems)
}

fn align_items_value(components: &[Component], property: &str) -> Result<AlignItems, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "normal" | "stretch" => Ok(AlignItems::Stretch),
            "flex-start" | "start" => Ok(AlignItems::FlexStart),
            "flex-end" | "end" => Ok(AlignItems::FlexEnd),
            "center" => Ok(AlignItems::Center),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_align_content(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    align_content_value(components, property).map(PropertyValue::AlignContent)
}

fn align_content_value(
    components: &[Component],
    property: &str,
) -> Result<AlignContent, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "normal" | "flex-start" | "start" => Ok(AlignContent::FlexStart),
            "flex-end" | "end" => Ok(AlignContent::FlexEnd),
            "center" => Ok(AlignContent::Center),
            "space-between" => Ok(AlignContent::SpaceBetween),
            "space-around" => Ok(AlignContent::SpaceAround),
            "space-evenly" => Ok(AlignContent::SpaceEvenly),
            "stretch" => Ok(AlignContent::Stretch),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_align_self(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    align_self_value(components, property).map(PropertyValue::AlignSelf)
}

fn align_self_value(components: &[Component], property: &str) -> Result<AlignSelf, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "auto" => Ok(AlignSelf::Auto),
            "normal" | "stretch" => Ok(AlignSelf::Stretch),
            "flex-start" | "start" => Ok(AlignSelf::FlexStart),
            "flex-end" | "end" => Ok(AlignSelf::FlexEnd),
            "center" => Ok(AlignSelf::Center),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_justify_items(
    components: &[Component],
    property: &str,
) -> Result<PropertyValue, ValueError> {
    justify_items_value(components, property).map(PropertyValue::JustifyItems)
}

fn justify_items_value(
    components: &[Component],
    property: &str,
) -> Result<JustifyItems, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "normal" | "stretch" => Ok(JustifyItems::Stretch),
            "flex-start" | "start" | "left" => Ok(JustifyItems::FlexStart),
            "flex-end" | "end" | "right" => Ok(JustifyItems::FlexEnd),
            "center" => Ok(JustifyItems::Center),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_justify_self(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    justify_self_value(components, property).map(PropertyValue::JustifySelf)
}

fn justify_self_value(components: &[Component], property: &str) -> Result<JustifySelf, ValueError> {
    match keyword_value(components).map(|value| value.to_ascii_lowercase()) {
        Some(value) => match value.as_str() {
            "auto" => Ok(JustifySelf::Auto),
            "normal" | "stretch" => Ok(JustifySelf::Stretch),
            "flex-start" | "start" | "left" => Ok(JustifySelf::FlexStart),
            "flex-end" | "end" | "right" => Ok(JustifySelf::FlexEnd),
            "center" => Ok(JustifySelf::Center),
            other => Err(ValueError::unsupported(property, format!("{property}: {other}"))),
        },
        None => Err(expected_keyword_error(property)),
    }
}

fn parse_grid_auto_flow(components: &[Component], property: &str) -> Result<PropertyValue, ValueError> {
    if trim(components).is_empty() {
        return Err(ValueError::invalid(
            property,
            "expected a grid-auto-flow keyword",
        ));
    }
    let groups = split_whitespace(components);
    if groups.len() > 2 {
        return Err(ValueError::invalid(
            property,
            "grid-auto-flow accepts at most two keywords",
        ));
    }
    let mut direction: Option<bool> = None;
    let mut dense = false;
    for group in &groups {
        let Some(component) = single(group) else {
            return Err(ValueError::invalid(
                property,
                "expected grid-auto-flow keywords",
            ));
        };
        match component {
            Component::Ident(value) => {
                let keyword = value.to_ascii_lowercase();
                match keyword.as_str() {
                    "row" | "column" => {
                        if direction.is_some() {
                            return Err(ValueError::invalid(
                                property,
                                "grid-auto-flow accepts at most one direction keyword",
                            ));
                        }
                        direction = Some(keyword == "column");
                    }
                    "dense" => {
                        if dense {
                            return Err(ValueError::invalid(
                                property,
                                "grid-auto-flow accepts dense at most once",
                            ));
                        }
                        dense = true;
                    }
                    other if is_css_wide_keyword(other) => {
                        return Err(ValueError::unsupported(
                            property,
                            format!(
                                "grid-auto-flow: {value} CSS-wide keyword is outside the supported subset"
                            ),
                        ));
                    }
                    other => {
                        return Err(ValueError::unsupported(
                            property,
                            format!("grid-auto-flow: {other} is outside the supported subset"),
                        ));
                    }
                }
            }
            Component::Function(name, _) => {
                return Err(ValueError::unsupported(
                    property,
                    format!("grid-auto-flow: {name}() is outside the supported subset"),
                ));
            }
            _ => {
                return Err(ValueError::invalid(
                    property,
                    "expected grid-auto-flow keywords",
                ));
            }
        }
    }
    let column = direction.unwrap_or(false);
    Ok(PropertyValue::GridAutoFlow(match (column, dense) {
        (false, false) => GridAutoFlow::Row,
        (true, false) => GridAutoFlow::Column,
        (false, true) => GridAutoFlow::RowDense,
        (true, true) => GridAutoFlow::ColumnDense,
    }))
}

fn parse_radius(components: &[Component], context: ResolveContext, property: &str) -> Result<PropertyValue, ValueError> {
    let component = single(components)
        .ok_or_else(|| ValueError::invalid(property, "expected a radius"))?;
    let dimension = if let Some(dimension) = calc_dimension(component, context, property)? {
        if dimension.is_definitely_negative() {
            return Err(calc_invalid_value(property, "radius must not be negative"));
        }
        dimension
    } else {
        let token = length_token(component)
            .ok_or_else(|| ValueError::invalid(property, "expected a radius"))?;
        let dimension = resolve_length(token, context);
        if let Dimension::Px(value) = &dimension {
            if *value < 0.0 {
                return Err(ValueError::invalid(property, "radius must not be negative"));
            }
        }
        dimension
    };
    let y = dimension.clone();
    Ok(PropertyValue::Radius(Radius { x: dimension, y }))
}

/// Parse one longhand value.
pub(crate) fn parse_property(
    property: PropertyId,
    components: &[Component],
    context: ResolveContext,
) -> Result<PropertyValue, ValueError> {
    let name = property.as_str();
    match property {
        PropertyId::Display => parse_display(components, name),
        PropertyId::Visibility => parse_visibility(components, name),
        PropertyId::ZIndex => parse_z_index(components, name),
        PropertyId::Order => parse_order(components, name),
        PropertyId::Float => parse_float(components, name),
        PropertyId::Clear => parse_clear(components, name),
        PropertyId::Position => parse_position(components, name),
        PropertyId::BoxSizing => parse_box_sizing(components, name),
        PropertyId::Width | PropertyId::Height => parse_dimension(components, context, name, false),
        PropertyId::MinWidth | PropertyId::MinHeight => parse_dimension(components, context, name, false),
        PropertyId::MaxWidth | PropertyId::MaxHeight => parse_dimension(components, context, name, true),
        PropertyId::MarginTop
        | PropertyId::MarginRight
        | PropertyId::MarginBottom
        | PropertyId::MarginLeft
        | PropertyId::Top
        | PropertyId::Right
        | PropertyId::Bottom
        | PropertyId::Left => parse_margin(components, context, name),
        PropertyId::PaddingTop
        | PropertyId::PaddingRight
        | PropertyId::PaddingBottom
        | PropertyId::PaddingLeft => parse_dimension(components, context, name, false),
        PropertyId::BorderTopWidth
        | PropertyId::BorderRightWidth
        | PropertyId::BorderBottomWidth
        | PropertyId::BorderLeftWidth => parse_border_width(components, context, name),
        PropertyId::BorderTopStyle
        | PropertyId::BorderRightStyle
        | PropertyId::BorderBottomStyle
        | PropertyId::BorderLeftStyle => parse_border_style(components, name),
        PropertyId::OutlineColor => Ok(PropertyValue::Color(parse_outline_color(
            components, context, name,
        )?)),
        PropertyId::OutlineStyle => parse_outline_style(components, name),
        PropertyId::OutlineWidth => parse_outline_width(components, context, name),
        PropertyId::OutlineOffset => parse_outline_offset(components, context, name),
        PropertyId::BorderTopColor
        | PropertyId::BorderRightColor
        | PropertyId::BorderBottomColor
        | PropertyId::BorderLeftColor
        | PropertyId::Color
        | PropertyId::BackgroundColor => Ok(PropertyValue::Color(parse_color(components, context, name)?)),
        PropertyId::BackgroundImage => parse_background_image(components, context, name),
        PropertyId::BackgroundPosition => parse_background_position(components, context, name),
        PropertyId::BackgroundSize => parse_background_size(components, context, name),
        PropertyId::BackgroundRepeat => parse_background_repeat(components, name),
        PropertyId::BackgroundOrigin => parse_background_origin(components, name),
        PropertyId::BackgroundClip => parse_background_clip(components, name),
        PropertyId::FontFamily => parse_font_family(components, name),
        PropertyId::FontSize => parse_font_size(components, context, name),
        PropertyId::FontWeight => parse_font_weight(components, name),
        PropertyId::FontStyle => parse_font_style(components, name),
        PropertyId::LineHeight => parse_line_height(components, context, name),
        PropertyId::LetterSpacing => parse_glyph_spacing(components, context, name)
            .map(PropertyValue::LetterSpacing),
        PropertyId::WordSpacing =>
            parse_glyph_spacing(components, context, name).map(PropertyValue::WordSpacing),
        PropertyId::TextIndent =>
            parse_glyph_spacing(components, context, name).map(PropertyValue::TextIndent),
        PropertyId::TextAlign => parse_text_align(components, name),
        PropertyId::VerticalAlign => parse_vertical_align(components, context, name),
        PropertyId::TextDecorationLine => parse_text_decoration_line(components, name),
        PropertyId::TextDecorationColor => {
            Ok(PropertyValue::Color(parse_color(components, context, name)?))
        }
        PropertyId::TextDecorationStyle => parse_text_decoration_style(components, name),
        PropertyId::TextDecorationThickness => {
            parse_text_decoration_thickness(components, context, name)
        }
        PropertyId::TextUnderlineOffset => {
            parse_text_underline_offset(components, context, name)
        }
        PropertyId::TextTransform => parse_text_transform(components, name),
        PropertyId::WhiteSpace => parse_white_space(components, name),
        PropertyId::OverflowWrap => parse_overflow_wrap(components, name),
        PropertyId::WordBreak => parse_word_break(components, name),
        PropertyId::Opacity => parse_opacity(components, name),
        PropertyId::Overflow => parse_overflow(components, name),
        PropertyId::TextOverflow => parse_text_overflow(components, name),
        PropertyId::ListStyleType => parse_list_style_type(components, name),
        PropertyId::ListStylePosition => parse_list_style_position(components, name),
        PropertyId::Transform => parse_transform(components, context, name),
        PropertyId::BoxShadow => parse_box_shadow(components, context, name),
        PropertyId::TextShadow => parse_text_shadow(components, context, name),
        PropertyId::FlexDirection => parse_flex_direction(components, name),
        PropertyId::FlexWrap => parse_flex_wrap(components, name),
        PropertyId::JustifyContent => parse_justify(components, name),
        PropertyId::AlignItems => parse_align_items(components, name),
        PropertyId::AlignContent => parse_align_content(components, name),
        PropertyId::AlignSelf => parse_align_self(components, name),
        PropertyId::JustifyItems => parse_justify_items(components, name),
        PropertyId::JustifySelf => parse_justify_self(components, name),
        PropertyId::FlexGrow => Ok(PropertyValue::Number(parse_non_negative_number(components, name)?)),
        PropertyId::FlexShrink => Ok(PropertyValue::Number(parse_non_negative_number(components, name)?)),
        PropertyId::FlexBasis => {
            if keyword(components, "auto") {
                Ok(PropertyValue::Dimension(Dimension::Auto))
            } else if keyword(components, "content") {
                Ok(PropertyValue::Dimension(Dimension::Auto))
            } else {
                parse_dimension(components, context, name, false)
            }
        }
        PropertyId::RowGap | PropertyId::ColumnGap => parse_dimension(components, context, name, false),
        PropertyId::GridTemplateColumns | PropertyId::GridTemplateRows => {
            parse_track_list(components, context, name)
        }
        PropertyId::GridAutoColumns | PropertyId::GridAutoRows => {
            parse_grid_auto_tracks(components, context, name)
        }
        PropertyId::GridAutoFlow => parse_grid_auto_flow(components, name),
        PropertyId::GridTemplateAreas => parse_grid_template_areas(components, name),
        PropertyId::GridColumnStart
        | PropertyId::GridColumnEnd
        | PropertyId::GridRowStart
        | PropertyId::GridRowEnd => Ok(PropertyValue::GridPlacement(parse_grid_placement(components, name)?)),
        PropertyId::TransitionProperty => parse_transition_property(components, name),
        PropertyId::TransitionDuration => parse_duration_list(components, name, false),
        PropertyId::TransitionDelay => parse_duration_list(components, name, true),
        PropertyId::TransitionTimingFunction => parse_easing_list(components, name),
        PropertyId::AnimationName => parse_string_list(components, name),
        PropertyId::AnimationDuration => parse_duration_list(components, name, false),
        PropertyId::AnimationDelay => parse_duration_list(components, name, true),
        PropertyId::AnimationTimingFunction => parse_easing_list(components, name),
        PropertyId::AnimationIterationCount => parse_iteration_list(components, name),
        PropertyId::AnimationDirection => parse_direction_list(components, name),
        PropertyId::AnimationFillMode => parse_fill_mode_list(components, name),
        PropertyId::BorderTopLeftRadius
        | PropertyId::BorderTopRightRadius
        | PropertyId::BorderBottomRightRadius
        | PropertyId::BorderBottomLeftRadius => parse_radius(components, context, name),
    }
}

fn expand_four<T: Clone>(values: &[T]) -> Option<[T; 4]> {
    match values {
        [a] => Some([a.clone(), a.clone(), a.clone(), a.clone()]),
        [a, b] => Some([a.clone(), b.clone(), a.clone(), b.clone()]),
        [a, b, c] => Some([a.clone(), b.clone(), c.clone(), b.clone()]),
        [a, b, c, d] => Some([a.clone(), b.clone(), c.clone(), d.clone()]),
        _ => None,
    }
}

fn margin_token(component: &Component, context: ResolveContext) -> Option<Dimension> {
    if is_ident(component, "auto") {
        return Some(Dimension::Auto);
    }
    length_token(component).map(|token| resolve_length(token, context))
}

fn non_negative_dimension(dimension: Dimension, property: &str) -> Result<Dimension, ValueError> {
    match &dimension {
        Dimension::Px(value) if *value < 0.0 => {
            Err(ValueError::invalid(property, "negative values are not supported here"))
        }
        Dimension::Percent(fraction) if *fraction < 0.0 => {
            Err(ValueError::invalid(property, "negative values are not supported here"))
        }
        Dimension::Calc { .. } | Dimension::Math(_) if dimension.is_definitely_negative() => {
            Err(calc_invalid_value(property, "negative values are not supported for this property"))
        }
        _ => Ok(dimension),
    }
}

fn parse_four_sides(
    components: &[Component],
    context: ResolveContext,
    property: &str,
    allow_auto: bool,
) -> Result<[Dimension; 4], ValueError> {
    let groups = split_whitespace(components);
    let mut values = Vec::new();
    for group in &groups {
        let component = single(group)
            .ok_or_else(|| ValueError::invalid(property, "expected one value per side"))?;
        if let Some(dimension) = calc_dimension(component, context, property)? {
            if allow_auto {
                values.push(dimension);
            } else {
                values.push(non_negative_calc_dimension(dimension, property)?);
            }
        } else if allow_auto {
            let value = margin_token(component, context)
                .ok_or_else(|| ValueError::unsupported(property, "expected length or auto"))?;
            values.push(value);
        } else {
            let token = length_token(component)
                .ok_or_else(|| ValueError::unsupported(property, "expected a length"))?;
            values.push(non_negative_dimension(resolve_length(token, context), property)?);
        }
    }
    expand_four(&values).ok_or_else(|| {
        ValueError::invalid(property, "expected one to four values")
    })
}

#[derive(Debug, Clone, Copy)]
struct BorderParts {
    width: f32,
    style: BorderStyle,
    color: Color,
}

fn parse_border_parts(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<BorderParts, ValueError> {
    let mut parts = BorderParts {
        width: 3.0,
        style: BorderStyle::None,
        color: context.current_color,
    };
    let groups = split_whitespace(components);
    let mut consumed = false;
    for group in groups {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "unexpected border component"))?;
        if let Some(word) = keyword_value(&group) {
            let lower = word.to_ascii_lowercase();
            let is_style = matches!(lower.as_str(), "none" | "hidden" | "solid" | "dashed" | "dotted");
            if is_style {
                parts.style = match lower.as_str() {
                    "none" | "hidden" => BorderStyle::None,
                    "solid" => BorderStyle::Solid,
                    "dashed" => BorderStyle::Dashed,
                    _ => BorderStyle::Dotted,
                };
                consumed = true;
                continue;
            }
            if matches!(lower.as_str(), "double" | "groove" | "ridge" | "inset" | "outset") {
                return Err(ValueError::unsupported(
                    property,
                    format!("border style \"{lower}\" is not supported"),
                ));
            }
            let width = match lower.as_str() {
                "thin" => Some(1.0),
                "medium" => Some(3.0),
                "thick" => Some(5.0),
                _ => None,
            };
            if let Some(width) = width {
                parts.width = width;
                consumed = true;
                continue;
            }
        }
        if let Some(parsed) = color_from_components(&group, context) {
            parts.color = parsed;
            consumed = true;
            continue;
        }
        if let Some(width) = calc_absolute(component, context, property)? {
            if width < 0.0 {
                return Err(calc_invalid_value(
                    property,
                    "border width must not be negative",
                ));
            }
            parts.width = width;
            consumed = true;
            continue;
        }
        if let Some(token) = length_token(component) {
            let width = resolve_absolute(token, context, property)?;
            if width < 0.0 {
                return Err(ValueError::invalid(property, "border width must not be negative"));
            }
            parts.width = width;
            consumed = true;
            continue;
        }
        return Err(ValueError::unsupported(
            property,
            "unsupported border component",
        ));
    }
    if !consumed {
        return Err(ValueError::invalid(property, "empty border value"));
    }
    Ok(parts)
}

fn parse_outline_shorthand(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "empty outline value"));
    }
    let mut width = 3.0;
    let mut style = OutlineStyle::None;
    let mut color = context.current_color;
    let mut seen_width = false;
    let mut seen_style = false;
    let mut seen_color = false;
    for group in groups {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "unexpected outline component"))?;
        if let Some(word) = keyword_value(&group) {
            let lower = word.to_ascii_lowercase();
            match lower.as_str() {
                "none" | "hidden" => {
                    if seen_style {
                        return Err(ValueError::invalid(property, "duplicate outline style"));
                    }
                    style = OutlineStyle::None;
                    seen_style = true;
                    continue;
                }
                "solid" => {
                    if seen_style {
                        return Err(ValueError::invalid(property, "duplicate outline style"));
                    }
                    style = OutlineStyle::Solid;
                    seen_style = true;
                    continue;
                }
                "dashed" => {
                    if seen_style {
                        return Err(ValueError::invalid(property, "duplicate outline style"));
                    }
                    style = OutlineStyle::Dashed;
                    seen_style = true;
                    continue;
                }
                "dotted" => {
                    if seen_style {
                        return Err(ValueError::invalid(property, "duplicate outline style"));
                    }
                    style = OutlineStyle::Dotted;
                    seen_style = true;
                    continue;
                }
                "auto" | "double" | "groove" | "ridge" | "inset" | "outset" => {
                    return Err(ValueError::unsupported(
                        property,
                        format!(
                            "outline style \"{lower}\" is not supported (supported: none, solid, dashed, dotted)"
                        ),
                    ));
                }
                "thin" | "medium" | "thick" => {
                    if seen_width {
                        return Err(ValueError::invalid(property, "duplicate outline width"));
                    }
                    width = match lower.as_str() {
                        "thin" => 1.0,
                        "medium" => 3.0,
                        _ => 5.0,
                    };
                    seen_width = true;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(parsed) = color_from_components(&group, context) {
            if seen_color {
                return Err(ValueError::invalid(property, "duplicate outline color"));
            }
            color = parsed;
            seen_color = true;
            continue;
        }
        if let Some(word) = keyword_value(&group) {
            if word.eq_ignore_ascii_case("invert") {
                return Err(ValueError::unsupported(
                    property,
                    "outline color \"invert\" is not supported; use currentColor or a color",
                ));
            }
        }
        if let Some(parsed) = calc_absolute(component, context, property)? {
            if seen_width {
                return Err(ValueError::invalid(property, "duplicate outline width"));
            }
            if parsed < 0.0 {
                return Err(calc_invalid_value(
                    property,
                    "outline width must not be negative",
                ));
            }
            if !parsed.is_finite() {
                return Err(ValueError::invalid(property, "outline width must be finite"));
            }
            width = parsed;
            seen_width = true;
            continue;
        }
        if let Some(token) = length_token(component) {
            if seen_width {
                return Err(ValueError::invalid(property, "duplicate outline width"));
            }
            let parsed = resolve_absolute(token, context, property)?;
            if parsed < 0.0 {
                return Err(ValueError::invalid(
                    property,
                    "outline width must not be negative",
                ));
            }
            if !parsed.is_finite() {
                return Err(ValueError::invalid(property, "outline width must be finite"));
            }
            width = parsed;
            seen_width = true;
            continue;
        }
        return Err(ValueError::unsupported(property, "unsupported outline component"));
    }
    Ok(vec![
        (PropertyId::OutlineWidth, PropertyValue::OutlineWidth(width)),
        (PropertyId::OutlineStyle, PropertyValue::OutlineStyle(style)),
        (PropertyId::OutlineColor, PropertyValue::Color(color)),
    ])
}

fn border_side_declarations(
    sides: &[(PropertyId, PropertyId, PropertyId)],
    parts: BorderParts,
) -> Vec<(PropertyId, PropertyValue)> {
    let mut out = Vec::new();
    for (width, style, color) in sides {
        out.push((*width, PropertyValue::BorderWidth(parts.width)));
        out.push((*style, PropertyValue::BorderStyle(parts.style)));
        out.push((*color, PropertyValue::Color(parts.color)));
    }
    out
}

fn parse_radius_values(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<Dimension>, ValueError> {
    let mut values = Vec::new();
    for group in split_whitespace(components) {
        let component = single(&group)
            .ok_or_else(|| ValueError::invalid(property, "expected a radius"))?;
        let dimension = if let Some(dimension) = calc_dimension(component, context, property)? {
            non_negative_calc_dimension(dimension, property)?
        } else {
            let token = length_token(component)
                .ok_or_else(|| ValueError::unsupported(property, "expected px, em, rem, or %"))?;
            let dimension = resolve_length(token, context);
            non_negative_dimension(dimension, property)?
        };
        values.push(dimension);
    }
    if values.is_empty() || values.len() > 4 {
        return Err(ValueError::invalid(property, "expected one to four radii"));
    }
    Ok(values)
}

fn parse_border_radius(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let mut horizontal: Vec<Component> = Vec::new();
    let mut vertical: Vec<Component> = Vec::new();
    let mut after_slash = false;
    for component in components {
        if matches!(component, Component::Delim('/')) {
            after_slash = true;
            continue;
        }
        if after_slash {
            vertical.push(component.clone());
        } else {
            horizontal.push(component.clone());
        }
    }
    let horizontal = parse_radius_values(&horizontal, context, property)?;
    let vertical = if after_slash {
        parse_radius_values(&vertical, context, property)?
    } else {
        horizontal.clone()
    };
    let horizontal_four = expand_four(&horizontal)
        .ok_or_else(|| ValueError::invalid(property, "expected one to four radii"))?;
    let vertical_four = expand_four(&vertical)
        .ok_or_else(|| ValueError::invalid(property, "expected one to four radii"))?;
    let [h0, h1, h2, h3] = horizontal_four;
    let [v0, v1, v2, v3] = vertical_four;
    Ok(vec![
        (
            PropertyId::BorderTopLeftRadius,
            PropertyValue::Radius(Radius { x: h0, y: v0 }),
        ),
        (
            PropertyId::BorderTopRightRadius,
            PropertyValue::Radius(Radius { x: h1, y: v1 }),
        ),
        (
            PropertyId::BorderBottomRightRadius,
            PropertyValue::Radius(Radius { x: h2, y: v2 }),
        ),
        (
            PropertyId::BorderBottomLeftRadius,
            PropertyValue::Radius(Radius { x: h3, y: v3 }),
        ),
    ])
}

fn parse_background_shorthand(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let layers = split_commas(components);
    if layers.iter().all(|layer| trim(layer).is_empty()) {
        return Err(ValueError::invalid(property, "empty background value"));
    }
    let mut color = Color::TRANSPARENT;
    let mut gradient: Option<BackgroundImage> = None;
    let mut chosen_position: Option<BackgroundPosition> = None;
    let mut chosen_size: Option<BackgroundSize> = None;
    let mut chosen_repeat: Option<BackgroundRepeat> = None;
    let mut chosen_origin: Option<BackgroundOrigin> = None;
    let mut chosen_clip: Option<BackgroundClip> = None;
    let mut fallback_position: Option<BackgroundPosition> = None;
    let mut fallback_size: Option<BackgroundSize> = None;
    let mut fallback_repeat: Option<BackgroundRepeat> = None;
    let mut fallback_origin: Option<BackgroundOrigin> = None;
    let mut fallback_clip: Option<BackgroundClip> = None;
    let last = layers.len().saturating_sub(1);
    for (index, layer) in layers.iter().enumerate() {
        if trim(layer).is_empty() {
            return Err(ValueError::invalid(property, "empty background layer"));
        }
        let mut layer_color = None;
        let mut layer_image: Option<BackgroundImage> = None;
        let mut layer_repeat: Option<BackgroundRepeat> = None;
        // True while one repeat keyword has been read and a second axis value
        // may still follow; repeat-x/repeat-y close the repeat position.
        let mut layer_repeat_open = false;
        let mut layer_origin: Option<BackgroundOrigin> = None;
        let mut layer_clip: Option<BackgroundClip> = None;
        let mut position_tokens: Vec<Component> = Vec::new();
        let mut size_tokens: Vec<Component> = Vec::new();
        let mut saw_slash = false;
        for component in layer.iter().filter(|component| {
            !matches!(component, Component::Whitespace | Component::Comment)
        }) {
            if matches!(component, Component::Comma) {
                return Err(ValueError::invalid(
                    property,
                    "unexpected background component",
                ));
            }
            if matches!(component, Component::Delim('/')) {
                if saw_slash {
                    return Err(ValueError::invalid(
                        property,
                        "duplicate / in background shorthand",
                    ));
                }
                saw_slash = true;
                continue;
            }
            if let Some(parsed) = color_from_components(std::slice::from_ref(component), context) {
                if index != last {
                    return Err(ValueError::invalid(
                        property,
                        "background color is only allowed in the final layer",
                    ));
                }
                if layer_color.replace(parsed).is_some() {
                    return Err(ValueError::invalid(property, "duplicate background color"));
                }
                continue;
            }
            if is_ident(component, "none") {
                if layer_image.is_some() {
                    return Err(ValueError::invalid(property, "duplicate background image"));
                }
                layer_image = Some(BackgroundImage::None);
                continue;
            }
            if let Component::Ident(value) = component {
                let lower = value.to_ascii_lowercase();
                // `background` accepts a single repeat value or two axis values
                // in the repeat position, and the origin/clip box keywords
                // (`background-clip: text` stays unsupported).
                if matches!(
                    lower.as_str(),
                    "repeat" | "repeat-x" | "repeat-y" | "no-repeat" | "space" | "round"
                ) {
                    let axis = background_repeat_axis_keyword(component, property)?;
                    let (repeat, open) = match (layer_repeat, axis) {
                        (None, Some(axis)) => (BackgroundRepeat { x: axis, y: axis }, true),
                        (None, None) if lower == "repeat-x" => {
                            (BackgroundRepeat::repeat_x(), false)
                        }
                        (None, None) => (BackgroundRepeat::repeat_y(), false),
                        (Some(existing), Some(axis)) if layer_repeat_open => (
                            BackgroundRepeat {
                                x: existing.x,
                                y: axis,
                            },
                            false,
                        ),
                        (Some(_), _) => {
                            return Err(ValueError::invalid(
                                property,
                                "background-repeat accepts one keyword or two axis keywords",
                            ))
                        }
                    };
                    layer_repeat_open = open;
                    layer_repeat = Some(repeat);
                    continue;
                }
                if matches!(lower.as_str(), "border-box" | "padding-box" | "content-box") {
                    // In the shorthand the first box keyword sets background-origin,
                    // the second sets background-clip (CSS Backgrounds 3).
                    let origin = match lower.as_str() {
                        "border-box" => BackgroundOrigin::BorderBox,
                        "padding-box" => BackgroundOrigin::PaddingBox,
                        _ => BackgroundOrigin::ContentBox,
                    };
                    let clip = match lower.as_str() {
                        "border-box" => BackgroundClip::BorderBox,
                        "padding-box" => BackgroundClip::PaddingBox,
                        _ => BackgroundClip::ContentBox,
                    };
                    if layer_origin.is_none() {
                        layer_origin = Some(origin);
                    } else if layer_clip.is_none() {
                        layer_clip = Some(clip);
                    } else {
                        return Err(ValueError::invalid(
                            property,
                            "background shorthand accepts at most two box keywords",
                        ));
                    }
                    continue;
                }
                if lower == "text" {
                    return Err(ValueError::unsupported(
                        property,
                        "background-clip: text is outside the supported subset",
                    ));
                }
            }
            if matches!(component, Component::Url(_)) {
                return Err(ValueError::unsupported(
                    property,
                    "background url() images are not supported",
                ));
            }
            if let Some((name, inner)) = function_components(component) {
                if name.eq_ignore_ascii_case("linear-gradient") {
                    let parsed = parse_linear_gradient(inner, context)
                        .map(BackgroundImage::LinearGradient)
                        .ok_or_else(|| ValueError::unsupported(property, "unsupported gradient"))?;
                    if layer_image.is_some() {
                        return Err(ValueError::invalid(property, "duplicate background image"));
                    }
                    layer_image = Some(parsed);
                    continue;
                }
                if name.eq_ignore_ascii_case("radial-gradient") {
                    let parsed = parse_radial_gradient(inner, context)
                        .map(BackgroundImage::RadialGradient)
                        .ok_or_else(|| ValueError::unsupported(property, "unsupported gradient"))?;
                    if layer_image.is_some() {
                        return Err(ValueError::invalid(property, "duplicate background image"));
                    }
                    layer_image = Some(parsed);
                    continue;
                }
                if !calc::is_math_function(component) {
                    return Err(ValueError::unsupported(
                        property,
                        "background images other than linear-gradient() and radial-gradient() are not supported",
                    ));
                }
            }
            if saw_slash {
                size_tokens.push(component.clone());
            } else {
                position_tokens.push(component.clone());
            }
        }
        let mut layer_position = None;
        if !position_tokens.is_empty() {
            let PropertyValue::BackgroundPosition(position) =
                parse_background_position(&position_tokens, context, property)?
            else {
                return Err(ValueError::invalid(
                    property,
                    "unexpected background-position value",
                ));
            };
            layer_position = Some(position);
        }
        let mut layer_size = None;
        if saw_slash {
            if position_tokens.is_empty() {
                return Err(ValueError::invalid(
                    property,
                    "background shorthand requires a position before /",
                ));
            }
            if size_tokens.is_empty() {
                return Err(ValueError::invalid(
                    property,
                    "expected background-size after /",
                ));
            }
            let PropertyValue::BackgroundSize(size) =
                parse_background_size(&size_tokens, context, property)?
            else {
                return Err(ValueError::invalid(
                    property,
                    "unexpected background-size value",
                ));
            };
            layer_size = Some(size);
        }
        let has_gradient = matches!(
            &layer_image,
            Some(BackgroundImage::LinearGradient(_) | BackgroundImage::RadialGradient(_))
        );
        match layer_image {
            // An explicit `none` layer contributes no gradient.
            Some(BackgroundImage::None) | None => {}
            Some(parsed) => {
                if gradient.is_some() {
                    return Err(ValueError::unsupported(
                        property,
                        "multiple background image layers are not supported",
                    ));
                }
                gradient = Some(parsed);
            }
        }
        if has_gradient {
            chosen_position = Some(layer_position.unwrap_or_default());
            chosen_size = Some(layer_size.unwrap_or_default());
            chosen_repeat = Some(layer_repeat.unwrap_or_default());
            chosen_origin = Some(layer_origin.unwrap_or_default());
            chosen_clip = Some(
                layer_clip
                    .or(layer_origin.map(BackgroundOrigin::as_clip))
                    .unwrap_or_default(),
            );
        } else {
            if let Some(position) = layer_position {
                if fallback_position.is_none() {
                    fallback_position = Some(position);
                }
            }
            if let Some(size) = layer_size {
                if fallback_size.is_none() {
                    fallback_size = Some(size);
                }
            }
            if let Some(repeat) = layer_repeat {
                if fallback_repeat.is_none() {
                    fallback_repeat = Some(repeat);
                }
            }
            if let Some(origin) = layer_origin {
                if fallback_origin.is_none() {
                    fallback_origin = Some(origin);
                }
                if layer_clip.is_none() && fallback_clip.is_none() {
                    fallback_clip = Some(origin.as_clip());
                }
            }
            if let Some(clip) = layer_clip {
                if fallback_clip.is_none() {
                    fallback_clip = Some(clip);
                }
            }
        }
        if let Some(parsed) = layer_color {
            color = parsed;
        }
    }
    let image = gradient.unwrap_or(BackgroundImage::None);
    Ok(vec![
        (PropertyId::BackgroundColor, PropertyValue::Color(color)),
        (PropertyId::BackgroundImage, PropertyValue::BackgroundImage(image)),
        (
            PropertyId::BackgroundPosition,
            PropertyValue::BackgroundPosition(
                chosen_position.or(fallback_position).unwrap_or_default(),
            ),
        ),
        (
            PropertyId::BackgroundSize,
            PropertyValue::BackgroundSize(chosen_size.or(fallback_size).unwrap_or_default()),
        ),
        (
            PropertyId::BackgroundRepeat,
            PropertyValue::BackgroundRepeat(chosen_repeat.or(fallback_repeat).unwrap_or_default()),
        ),
        (
            PropertyId::BackgroundOrigin,
            PropertyValue::BackgroundOrigin(chosen_origin.or(fallback_origin).unwrap_or_default()),
        ),
        (
            PropertyId::BackgroundClip,
            PropertyValue::BackgroundClip(chosen_clip.or(fallback_clip).unwrap_or_default()),
        ),
    ])
}

fn parse_font_shorthand(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let groups = split_whitespace(components);
    let mut font_style = FontStyle::Normal;
    let mut font_weight = 400u16;
    let mut font_size: Option<f32> = None;
    let mut line_height: Option<LineHeight> = None;
    let mut family_start = None;
    for (index, group) in groups.iter().enumerate() {
        if let Some(word) = keyword_value(group) {
            let lower = word.to_ascii_lowercase();
            if lower == "italic" {
                font_style = FontStyle::Italic;
                continue;
            }
            if lower == "oblique" {
                font_style = FontStyle::Oblique;
                continue;
            }
            if lower == "bold" || lower == "bolder" {
                font_weight = 700;
                continue;
            }
            if lower == "lighter" {
                font_weight = 300;
                continue;
            }
            if lower == "normal" {
                continue;
            }
        }
        if let Some(value) = single(group).and_then(number) {
            if (100.0..=900.0).contains(&value) && value % 100.0 == 0.0 {
                font_weight = value as u16;
                continue;
            }
        }
        // font-size[/line-height]
        let mut size_part: Vec<Component> = Vec::new();
        let mut line_part: Vec<Component> = Vec::new();
        let mut after_slash = false;
        for component in group {
            if matches!(component, Component::Delim('/')) {
                after_slash = true;
                continue;
            }
            if after_slash {
                line_part.push(component.clone());
            } else {
                size_part.push(component.clone());
            }
        }
        let Some(size_component) = single(&size_part) else {
            continue;
        };
        let resolved = if let Some(value) = calc_value(
            size_component,
            ResolveContext {
                font_size: context.parent_font_size,
                ..context
            },
            property,
        )? {
            let size = value.into_px(context.parent_font_size, property)?;
            validate_font_size(size, property, true)?
        } else {
            let token = length_token(size_component).ok_or_else(|| {
                ValueError::invalid(property, "font shorthand needs a font size")
            })?;
            let size = match token {
                LengthToken::Px(value) => value,
                LengthToken::Em(value) => value * context.parent_font_size,
                LengthToken::Rem(value) => value * context.root_font_size,
                LengthToken::Percent(fraction) => fraction * context.parent_font_size,
            };
            validate_font_size(size, property, false)?
        };
        font_size = Some(resolved);
        if after_slash {
            let component = single(&line_part)
                .ok_or_else(|| ValueError::invalid(property, "invalid line height"))?;
            if is_ident(component, "normal") {
                line_height = Some(LineHeight::Normal);
            } else if let Some(value) = number(component) {
                line_height = Some(LineHeight::Number(value));
            } else if let Component::Percentage(fraction) = component {
                line_height = Some(LineHeight::Px(fraction * context.font_size));
            } else if let Some(value) = calc_value(component, context, property)? {
                let is_number = matches!(&value, CalcValue::Number(_));
                line_height = Some(if is_number {
                    let number = value.into_number(property)?;
                    if number < 0.0 {
                        return Err(calc_invalid_value(
                            property,
                            "line height must not be negative",
                        ));
                    }
                    LineHeight::Number(number)
                } else {
                    let px = value.into_px(context.font_size, property)?;
                    if px < 0.0 {
                        return Err(calc_invalid_value(
                            property,
                            "line height must not be negative",
                        ));
                    }
                    LineHeight::Px(px)
                });
            } else if let Some(token) = length_token(component) {
                line_height = Some(LineHeight::Px(resolve_absolute(token, context, property)?));
            } else {
                return Err(ValueError::invalid(property, "invalid line height"));
            }
        }
        family_start = Some(index + 1);
        break;
    }
    let Some(font_size) = font_size else {
        return Err(ValueError::invalid(property, "font shorthand needs a font size"));
    };
    let Some(start) = family_start else {
        return Err(ValueError::invalid(property, "font shorthand needs a family"));
    };
    let family_components: Vec<Component> = groups
        .iter()
        .skip(start)
        .enumerate()
        .flat_map(|(index, group)| {
            let mut out = Vec::new();
            if index > 0 {
                out.push(Component::Whitespace);
            }
            out.extend(group.iter().cloned());
            out
        })
        .collect();
    let family = parse_font_family(&family_components, property)?;
    Ok(vec![
        (PropertyId::FontStyle, PropertyValue::FontStyle(font_style)),
        (PropertyId::FontWeight, PropertyValue::FontWeight(font_weight)),
        (PropertyId::FontSize, PropertyValue::FontSize(font_size)),
        (PropertyId::FontFamily, family),
        (
            PropertyId::LineHeight,
            PropertyValue::LineHeight(line_height.unwrap_or(LineHeight::Normal)),
        ),
    ])
}

fn parse_flex_shorthand(
    components: &[Component],
    context: ResolveContext,
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let groups = split_whitespace(components);
    if groups.is_empty() {
        return Err(ValueError::invalid(property, "empty flex value"));
    }
    let mut grow: Option<f32> = None;
    let mut shrink: Option<f32> = None;
    let mut basis: Option<Dimension> = None;
    let mut numeric_seen = 0;
    for group in &groups {
        let component = single(group)
            .ok_or_else(|| ValueError::invalid(property, "unexpected flex component"))?;
        if let Some(word) = keyword_value(group) {
            match word.to_ascii_lowercase().as_str() {
                "none" => {
                    grow = Some(0.0);
                    shrink = Some(0.0);
                    basis = Some(Dimension::Auto);
                    continue;
                }
                "auto" => {
                    grow = Some(1.0);
                    shrink = Some(1.0);
                    basis = Some(Dimension::Auto);
                    continue;
                }
                "initial" => {
                    grow = Some(0.0);
                    shrink = Some(1.0);
                    basis = Some(Dimension::Auto);
                    continue;
                }
                "content" => {
                    basis = Some(Dimension::Auto);
                    continue;
                }
                _ => {}
            }
        }
        if let Some(value) = number(component) {
            if value < 0.0 {
                return Err(ValueError::invalid(property, "flex factors must not be negative"));
            }
            if basis.is_some() {
                return Err(ValueError::invalid(property, "unexpected flex factor"));
            }
            if numeric_seen == 0 {
                grow = Some(value);
                numeric_seen += 1;
                continue;
            }
            if numeric_seen == 1 {
                shrink = Some(value);
                numeric_seen += 1;
                continue;
            }
            if value == 0.0 {
                basis = Some(Dimension::Px(0.0));
                continue;
            }
            return Err(ValueError::invalid(property, "too many flex factors"));
        }
        if let Some(value) = calc_value(component, context, property)? {
            let dimension = value.into_dimension(property)?;
            basis = Some(non_negative_calc_dimension(dimension, property)?);
            continue;
        }
        let token = length_token(component)
            .ok_or_else(|| ValueError::unsupported(property, "unsupported flex value"))?;
        basis = Some(resolve_length(token, context));
    }
    let grow = grow.unwrap_or(0.0);
    let shrink = shrink.unwrap_or(1.0);
    let basis = basis.unwrap_or_else(|| {
        if numeric_seen > 0 {
            Dimension::Percent(0.0)
        } else {
            Dimension::Auto
        }
    });
    Ok(vec![
        (PropertyId::FlexGrow, PropertyValue::Number(grow)),
        (PropertyId::FlexShrink, PropertyValue::Number(shrink)),
        (PropertyId::FlexBasis, PropertyValue::Dimension(basis)),
    ])
}

fn is_time_component(component: &Component) -> bool {
    match component {
        Component::Number(value, _) => *value == 0.0,
        Component::Dimension(_, unit) => {
            unit.eq_ignore_ascii_case("s") || unit.eq_ignore_ascii_case("ms")
        }
        _ => false,
    }
}

fn parse_transition_shorthand(
    components: &[Component],
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let mut names = Vec::new();
    let mut durations = Vec::new();
    let mut easings = Vec::new();
    let mut delays = Vec::new();
    for item in split_commas(components) {
        let words = split_whitespace(&item);
        if words.is_empty() {
            return Err(ValueError::invalid(property, "empty transition item"));
        }
        let mut name = "all".to_owned();
        let mut duration = 0.0;
        let mut delay = 0.0;
        let mut duration_seen = false;
        let mut easing = Easing::Ease;
        for word in &words {
            let component = single(word)
                .ok_or_else(|| ValueError::invalid(property, "unexpected transition component"))?;
            if is_time_component(component) {
                let time = parse_time(component, property)?;
                if !duration_seen {
                    duration = time;
                    duration_seen = true;
                } else {
                    delay = time;
                }
                continue;
            }
            if let Ok(parsed) = parse_easing(word, property) {
                easing = parsed;
                continue;
            }
            if let Some(word) = keyword_value(word) {
                name = word.to_ascii_lowercase();
                continue;
            }
            return Err(ValueError::unsupported(property, "unsupported transition value"));
        }
        names.push(name);
        durations.push(duration);
        easings.push(easing);
        delays.push(delay);
    }
    Ok(vec![
        (PropertyId::TransitionProperty, PropertyValue::StringList(names)),
        (PropertyId::TransitionDuration, PropertyValue::DurationList(durations)),
        (PropertyId::TransitionTimingFunction, PropertyValue::EasingList(easings)),
        (PropertyId::TransitionDelay, PropertyValue::DurationList(delays)),
    ])
}

fn parse_animation_shorthand(
    components: &[Component],
    property: &str,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    let mut names = Vec::new();
    let mut durations = Vec::new();
    let mut easings = Vec::new();
    let mut delays = Vec::new();
    let mut iterations = Vec::new();
    let mut directions = Vec::new();
    let mut fills = Vec::new();
    for item in split_commas(components) {
        let words = split_whitespace(&item);
        if words.is_empty() {
            return Err(ValueError::invalid(property, "empty animation item"));
        }
        let mut name = "none".to_owned();
        let mut duration = 0.0;
        let mut delay = 0.0;
        let mut duration_seen = false;
        let mut easing = Easing::Ease;
        let mut iteration = IterationCount::Finite(1.0);
        let mut direction = AnimationDirection::Normal;
        let mut fill = AnimationFillMode::None;
        for word in &words {
            let component = single(word)
                .ok_or_else(|| ValueError::invalid(property, "unexpected animation component"))?;
            if is_time_component(component) {
                let time = parse_time(component, property)?;
                if !duration_seen {
                    duration = time;
                    duration_seen = true;
                } else {
                    delay = time;
                }
                continue;
            }
            if let Some(value) = number(component) {
                iteration = IterationCount::Finite(f64::from(value));
                continue;
            }
            if let Ok(parsed) = parse_easing(word, property) {
                easing = parsed;
                continue;
            }
            if let Some(word) = keyword_value(word) {
                let lower = word.to_ascii_lowercase();
                match lower.as_str() {
                    "infinite" => iteration = IterationCount::Infinite,
                    "normal" => direction = AnimationDirection::Normal,
                    "reverse" => direction = AnimationDirection::Reverse,
                    "alternate" => direction = AnimationDirection::Alternate,
                    "alternate-reverse" => direction = AnimationDirection::AlternateReverse,
                    "backwards" => fill = AnimationFillMode::Backwards,
                    "forwards" => fill = AnimationFillMode::Forwards,
                    "both" => fill = AnimationFillMode::Both,
                    "none" => name = "none".to_owned(),
                    _ => name = word.to_owned(),
                }
                continue;
            }
            return Err(ValueError::unsupported(property, "unsupported animation value"));
        }
        names.push(name);
        durations.push(duration);
        easings.push(easing);
        delays.push(delay);
        iterations.push(iteration);
        directions.push(direction);
        fills.push(fill);
    }
    Ok(vec![
        (PropertyId::AnimationName, PropertyValue::StringList(names)),
        (PropertyId::AnimationDuration, PropertyValue::DurationList(durations)),
        (PropertyId::AnimationTimingFunction, PropertyValue::EasingList(easings)),
        (PropertyId::AnimationDelay, PropertyValue::DurationList(delays)),
        (PropertyId::AnimationIterationCount, PropertyValue::IterationList(iterations)),
        (PropertyId::AnimationDirection, PropertyValue::DirectionList(directions)),
        (PropertyId::AnimationFillMode, PropertyValue::FillModeList(fills)),
    ])
}

/// Expand a shorthand into longhand declarations.
pub(crate) fn expand_shorthand(
    kind: Shorthand,
    components: &[Component],
    context: ResolveContext,
) -> Result<Vec<(PropertyId, PropertyValue)>, ValueError> {
    match kind {
        Shorthand::Margin => {
            let [top, right, bottom, left] =
                parse_four_sides(components, context, "margin", true)?;
            Ok(vec![
                (PropertyId::MarginTop, PropertyValue::Dimension(top)),
                (PropertyId::MarginRight, PropertyValue::Dimension(right)),
                (PropertyId::MarginBottom, PropertyValue::Dimension(bottom)),
                (PropertyId::MarginLeft, PropertyValue::Dimension(left)),
            ])
        }
        Shorthand::Padding => {
            let [top, right, bottom, left] =
                parse_four_sides(components, context, "padding", false)?;
            Ok(vec![
                (PropertyId::PaddingTop, PropertyValue::Dimension(top)),
                (PropertyId::PaddingRight, PropertyValue::Dimension(right)),
                (PropertyId::PaddingBottom, PropertyValue::Dimension(bottom)),
                (PropertyId::PaddingLeft, PropertyValue::Dimension(left)),
            ])
        }
        Shorthand::Inset => {
            let [top, right, bottom, left] =
                parse_four_sides(components, context, "inset", true)?;
            Ok(vec![
                (PropertyId::Top, PropertyValue::Dimension(top)),
                (PropertyId::Right, PropertyValue::Dimension(right)),
                (PropertyId::Bottom, PropertyValue::Dimension(bottom)),
                (PropertyId::Left, PropertyValue::Dimension(left)),
            ])
        }
        Shorthand::BorderWidth => {
            let groups = split_whitespace(components);
            let mut widths = Vec::new();
            for group in groups {
                let component = single(&group)
                    .ok_or_else(|| ValueError::invalid("border-width", "expected a width"))?;
                let width = if let Some(word) = keyword_value(&group) {
                    match word.to_ascii_lowercase().as_str() {
                        "thin" => 1.0,
                        "medium" => 3.0,
                        "thick" => 5.0,
                        _ => {
                            return Err(ValueError::invalid("border-width", "expected a width"))
                        }
                    }
                } else if let Some(width) = calc_absolute(component, context, "border-width")? {
                    if width < 0.0 {
                        return Err(calc_invalid_value(
                            "border-width",
                            "border width must not be negative",
                        ));
                    }
                    width
                } else {
                    let token = length_token(component).ok_or_else(|| {
                        ValueError::unsupported("border-width", "expected a width")
                    })?;
                    let width = resolve_absolute(token, context, "border-width")?;
                    if width < 0.0 {
                        return Err(ValueError::invalid(
                            "border-width",
                            "border width must not be negative",
                        ));
                    }
                    width
                };
                widths.push(width);
            }
            let widths = expand_four(&widths)
                .ok_or_else(|| ValueError::invalid("border-width", "expected one to four values"))?;
            Ok(vec![
                (PropertyId::BorderTopWidth, PropertyValue::BorderWidth(widths[0])),
                (PropertyId::BorderRightWidth, PropertyValue::BorderWidth(widths[1])),
                (PropertyId::BorderBottomWidth, PropertyValue::BorderWidth(widths[2])),
                (PropertyId::BorderLeftWidth, PropertyValue::BorderWidth(widths[3])),
            ])
        }
        Shorthand::BorderStyle => {
            let groups = split_whitespace(components);
            let mut styles = Vec::new();
            for group in groups {
                match parse_border_style(&group, "border-style")? {
                    PropertyValue::BorderStyle(style) => styles.push(style),
                    _ => return Err(ValueError::invalid("border-style", "expected a style")),
                }
            }
            let styles = expand_four(&styles)
                .ok_or_else(|| ValueError::invalid("border-style", "expected one to four values"))?;
            Ok(vec![
                (PropertyId::BorderTopStyle, PropertyValue::BorderStyle(styles[0])),
                (PropertyId::BorderRightStyle, PropertyValue::BorderStyle(styles[1])),
                (PropertyId::BorderBottomStyle, PropertyValue::BorderStyle(styles[2])),
                (PropertyId::BorderLeftStyle, PropertyValue::BorderStyle(styles[3])),
            ])
        }
        Shorthand::BorderColor => {
            let groups = split_whitespace(components);
            let mut colors = Vec::new();
            for group in groups {
                colors.push(parse_color(&group, context, "border-color")?);
            }
            let colors = expand_four(&colors)
                .ok_or_else(|| ValueError::invalid("border-color", "expected one to four values"))?;
            Ok(vec![
                (PropertyId::BorderTopColor, PropertyValue::Color(colors[0])),
                (PropertyId::BorderRightColor, PropertyValue::Color(colors[1])),
                (PropertyId::BorderBottomColor, PropertyValue::Color(colors[2])),
                (PropertyId::BorderLeftColor, PropertyValue::Color(colors[3])),
            ])
        }
        Shorthand::Border => {
            let parts = parse_border_parts(components, context, "border")?;
            Ok(border_side_declarations(
                &[
                    (
                        PropertyId::BorderTopWidth,
                        PropertyId::BorderTopStyle,
                        PropertyId::BorderTopColor,
                    ),
                    (
                        PropertyId::BorderRightWidth,
                        PropertyId::BorderRightStyle,
                        PropertyId::BorderRightColor,
                    ),
                    (
                        PropertyId::BorderBottomWidth,
                        PropertyId::BorderBottomStyle,
                        PropertyId::BorderBottomColor,
                    ),
                    (
                        PropertyId::BorderLeftWidth,
                        PropertyId::BorderLeftStyle,
                        PropertyId::BorderLeftColor,
                    ),
                ],
                parts,
            ))
        }
        Shorthand::BorderTop => {
            let parts = parse_border_parts(components, context, "border-top")?;
            Ok(border_side_declarations(
                &[(
                    PropertyId::BorderTopWidth,
                    PropertyId::BorderTopStyle,
                    PropertyId::BorderTopColor,
                )],
                parts,
            ))
        }
        Shorthand::BorderRight => {
            let parts = parse_border_parts(components, context, "border-right")?;
            Ok(border_side_declarations(
                &[(
                    PropertyId::BorderRightWidth,
                    PropertyId::BorderRightStyle,
                    PropertyId::BorderRightColor,
                )],
                parts,
            ))
        }
        Shorthand::BorderBottom => {
            let parts = parse_border_parts(components, context, "border-bottom")?;
            Ok(border_side_declarations(
                &[(
                    PropertyId::BorderBottomWidth,
                    PropertyId::BorderBottomStyle,
                    PropertyId::BorderBottomColor,
                )],
                parts,
            ))
        }
        Shorthand::BorderLeft => {
            let parts = parse_border_parts(components, context, "border-left")?;
            Ok(border_side_declarations(
                &[(
                    PropertyId::BorderLeftWidth,
                    PropertyId::BorderLeftStyle,
                    PropertyId::BorderLeftColor,
                )],
                parts,
            ))
        }
        Shorthand::Outline => parse_outline_shorthand(components, context, "outline"),
        Shorthand::TextDecoration => {
            parse_text_decoration_shorthand(components, context, "text-decoration")
        }
        Shorthand::BorderRadius => parse_border_radius(components, context, "border-radius"),
        Shorthand::Background => parse_background_shorthand(components, context, "background"),
        Shorthand::Font => parse_font_shorthand(components, context, "font"),
        Shorthand::Flex => parse_flex_shorthand(components, context, "flex"),
        Shorthand::FlexFlow => {
            let groups = split_whitespace(components);
            let mut direction = None;
            let mut wrap = None;
            for group in groups {
                if let Ok(value) = parse_flex_direction(&group, "flex-flow") {
                    direction = Some(value);
                } else if let Ok(value) = parse_flex_wrap(&group, "flex-flow") {
                    wrap = Some(value);
                } else {
                    return Err(ValueError::invalid("flex-flow", "expected direction and/or wrap"));
                }
            }
            let mut out = Vec::new();
            if let Some(value) = direction {
                out.push((PropertyId::FlexDirection, value));
            }
            if let Some(value) = wrap {
                out.push((PropertyId::FlexWrap, value));
            }
            Ok(out)
        }
        Shorthand::Gap => {
            let groups = split_whitespace(components);
            let mut values = Vec::new();
            for group in groups {
                let component = single(&group)
                    .ok_or_else(|| ValueError::invalid("gap", "expected a length"))?;
                if let Some(dimension) = calc_dimension(component, context, "gap")? {
                    values.push(non_negative_calc_dimension(dimension, "gap")?);
                } else {
                    let token = length_token(component)
                        .ok_or_else(|| ValueError::unsupported("gap", "expected a length"))?;
                    values.push(resolve_length(token, context));
                }
            }
            let (row, column) = match values.as_slice() {
                [one] => (one.clone(), one.clone()),
                [row, column] => (row.clone(), column.clone()),
                _ => return Err(ValueError::invalid("gap", "expected one or two lengths")),
            };
            Ok(vec![
                (PropertyId::RowGap, PropertyValue::Dimension(row)),
                (PropertyId::ColumnGap, PropertyValue::Dimension(column)),
            ])
        }
        Shorthand::GridColumn | Shorthand::GridRow => {
            let (property, start, end) = if matches!(kind, Shorthand::GridColumn) {
                ("grid-column", PropertyId::GridColumnStart, PropertyId::GridColumnEnd)
            } else {
                ("grid-row", PropertyId::GridRowStart, PropertyId::GridRowEnd)
            };
            let placement = parse_grid_line(components, property)?;
            Ok(vec![
                (start, PropertyValue::GridPlacement(placement.start)),
                (end, PropertyValue::GridPlacement(placement.end)),
            ])
        }
        Shorthand::GridArea => {
            let (row_start, column_start, row_end, column_end) =
                parse_grid_area_shorthand(components, "grid-area")?;
            Ok(vec![
                (PropertyId::GridRowStart, PropertyValue::GridPlacement(row_start)),
                (
                    PropertyId::GridColumnStart,
                    PropertyValue::GridPlacement(column_start),
                ),
                (PropertyId::GridRowEnd, PropertyValue::GridPlacement(row_end)),
                (
                    PropertyId::GridColumnEnd,
                    PropertyValue::GridPlacement(column_end),
                ),
            ])
        }
        Shorthand::Transition => parse_transition_shorthand(components, "transition"),
        Shorthand::Animation => parse_animation_shorthand(components, "animation"),
        Shorthand::ListStyle => parse_list_style_shorthand(components, "list-style"),
        Shorthand::PlaceItems => {
            let groups = split_whitespace(components);
            let (align, justify) = match groups.as_slice() {
                [align_group] => {
                    let align = align_items_value(align_group, "place-items")?;
                    let justify = match align {
                        AlignItems::Stretch => JustifyItems::Stretch,
                        AlignItems::FlexStart => JustifyItems::FlexStart,
                        AlignItems::FlexEnd => JustifyItems::FlexEnd,
                        AlignItems::Center => JustifyItems::Center,
                    };
                    (align, justify)
                }
                [align_group, justify_group] => {
                    let align = align_items_value(align_group, "place-items")?;
                    let justify = justify_items_value(justify_group, "place-items")?;
                    (align, justify)
                }
                _ => {
                    return Err(ValueError::invalid(
                        "place-items",
                        "expected one or two keywords",
                    ))
                }
            };
            Ok(vec![
                (PropertyId::AlignItems, PropertyValue::AlignItems(align)),
                (PropertyId::JustifyItems, PropertyValue::JustifyItems(justify)),
            ])
        }
        Shorthand::PlaceSelf => {
            let groups = split_whitespace(components);
            let (align, justify) = match groups.as_slice() {
                [align_group] => {
                    let align = align_self_value(align_group, "place-self")?;
                    let justify = match align {
                        AlignSelf::Auto => JustifySelf::Auto,
                        AlignSelf::Stretch => JustifySelf::Stretch,
                        AlignSelf::FlexStart => JustifySelf::FlexStart,
                        AlignSelf::FlexEnd => JustifySelf::FlexEnd,
                        AlignSelf::Center => JustifySelf::Center,
                    };
                    (align, justify)
                }
                [align_group, justify_group] => {
                    let align = align_self_value(align_group, "place-self")?;
                    let justify = justify_self_value(justify_group, "place-self")?;
                    (align, justify)
                }
                _ => {
                    return Err(ValueError::invalid(
                        "place-self",
                        "expected one or two keywords",
                    ))
                }
            };
            Ok(vec![
                (PropertyId::AlignSelf, PropertyValue::AlignSelf(align)),
                (PropertyId::JustifySelf, PropertyValue::JustifySelf(justify)),
            ])
        }
        Shorthand::PlaceContent => {
            let groups = split_whitespace(components);
            let (align, justify) = match groups.as_slice() {
                [align_group] => {
                    let align = align_content_value(align_group, "place-content")?;
                    let justify = match align {
                        AlignContent::FlexStart => JustifyContent::FlexStart,
                        AlignContent::FlexEnd => JustifyContent::FlexEnd,
                        AlignContent::Center => JustifyContent::Center,
                        AlignContent::SpaceBetween => JustifyContent::SpaceBetween,
                        AlignContent::SpaceAround => JustifyContent::SpaceAround,
                        AlignContent::SpaceEvenly => JustifyContent::SpaceEvenly,
                        AlignContent::Stretch => JustifyContent::Stretch,
                    };
                    (align, justify)
                }
                [align_group, justify_group] => {
                    let align = align_content_value(align_group, "place-content")?;
                    let justify = justify_content_value(justify_group, "place-content")?;
                    (align, justify)
                }
                _ => {
                    return Err(ValueError::invalid(
                        "place-content",
                        "expected one or two keywords",
                    ))
                }
            };
            Ok(vec![
                (PropertyId::AlignContent, PropertyValue::AlignContent(align)),
                (PropertyId::JustifyContent, PropertyValue::JustifyContent(justify)),
            ])
        }
    }
}

/// Maximum nested `var()` substitution depth.
pub(crate) const MAX_VAR_SUBSTITUTION_DEPTH: usize = 16;

/// Maximum expanded components produced for one declaration value.
pub(crate) const MAX_VAR_SUBSTITUTION_COMPONENTS: usize = 4096;

/// Maximum expanded component payload bytes produced for one declaration.
pub(crate) const MAX_VAR_SUBSTITUTION_BYTES: usize = 64 * 1024;

/// Maximum component visits/parses performed for one declaration.
pub(crate) const MAX_VAR_SUBSTITUTION_WORK: usize = 16_384;

/// Classification of a `var()` substitution problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VariableErrorKind {
    /// A referenced custom property is undefined and has no fallback.
    Undefined,
    /// Malformed `var()` syntax or custom property value.
    Invalid,
    /// Substitution exceeded a deterministic depth/work/output budget.
    Complexity,
}

/// One recoverable problem found while substituting `var()` references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VariableError {
    /// Diagnostic classification.
    pub kind: VariableErrorKind,
    /// Human-readable explanation.
    pub message: String,
}

struct SubstitutionBudget<'a> {
    custom_properties: &'a BTreeMap<String, String>,
    errors: &'a mut Vec<VariableError>,
    work: usize,
    components: usize,
    bytes: usize,
    failed: bool,
}

impl<'a> SubstitutionBudget<'a> {
    fn new(
        custom_properties: &'a BTreeMap<String, String>,
        errors: &'a mut Vec<VariableError>,
    ) -> Self {
        Self {
            custom_properties,
            errors,
            work: 0,
            components: 0,
            bytes: 0,
            failed: false,
        }
    }

    fn fail_complexity(&mut self, message: String) {
        if !self.failed {
            self.failed = true;
            self.errors.push(VariableError {
                kind: VariableErrorKind::Complexity,
                message,
            });
        }
    }

    fn push_error(&mut self, kind: VariableErrorKind, message: String) {
        if !self.failed {
            self.errors.push(VariableError { kind, message });
        }
    }

    fn charge_work(&mut self, amount: usize) -> bool {
        if self.failed {
            return false;
        }
        self.work = self.work.saturating_add(amount);
        if self.work > MAX_VAR_SUBSTITUTION_WORK {
            self.fail_complexity(format!(
                "custom property substitution exceeded {MAX_VAR_SUBSTITUTION_WORK} work steps"
            ));
            return false;
        }
        true
    }

    fn charge_output(&mut self, component: &Component) -> bool {
        if self.failed {
            return false;
        }
        self.components = self.components.saturating_add(1);
        if self.components > MAX_VAR_SUBSTITUTION_COMPONENTS {
            self.fail_complexity(format!(
                "custom property substitution exceeded {MAX_VAR_SUBSTITUTION_COMPONENTS} expanded components"
            ));
            return false;
        }
        self.bytes = self.bytes.saturating_add(component_bytes(component));
        if self.bytes > MAX_VAR_SUBSTITUTION_BYTES {
            self.fail_complexity(format!(
                "custom property substitution exceeded {MAX_VAR_SUBSTITUTION_BYTES} expanded bytes"
            ));
            return false;
        }
        true
    }
}

fn component_bytes(component: &Component) -> usize {
    match component {
        Component::Ident(value)
        | Component::AtKeyword(value)
        | Component::Hash(value, _)
        | Component::String(value)
        | Component::Url(value)
        | Component::Dimension(_, value)
        | Component::Function(value, _) => value.len().saturating_add(16),
        _ => 16,
    }
}

fn substitute_variables_inner(
    components: &[Component],
    budget: &mut SubstitutionBudget<'_>,
    depth: usize,
) -> Vec<Component> {
    if budget.failed {
        return Vec::new();
    }
    if depth > MAX_VAR_SUBSTITUTION_DEPTH {
        budget.fail_complexity(format!(
            "custom property substitution exceeded {MAX_VAR_SUBSTITUTION_DEPTH} levels"
        ));
        return Vec::new();
    }
    let custom_properties = budget.custom_properties;
    let mut out = Vec::with_capacity(components.len().min(MAX_VAR_SUBSTITUTION_COMPONENTS));
    for component in components {
        if !budget.charge_work(1) {
            return Vec::new();
        }
        match component {
            Component::Function(name, inner) if name.eq_ignore_ascii_case("var") => {
                let groups = split_commas(inner);
                let Some(name_group) = groups.first() else {
                    budget.push_error(
                        VariableErrorKind::Invalid,
                        "var() needs a custom property name".to_owned(),
                    );
                    continue;
                };
                let Some(Component::Ident(property_name)) = single(name_group) else {
                    budget.push_error(
                        VariableErrorKind::Invalid,
                        "var() needs a custom property name".to_owned(),
                    );
                    continue;
                };
                if !property_name.starts_with("--") {
                    budget.push_error(
                        VariableErrorKind::Invalid,
                        format!("var() argument \"{property_name}\" is not a custom property"),
                    );
                    continue;
                }
                if let Some(value) = custom_properties.get(property_name) {
                    // Charge raw payload scanning (in 64-byte chunks) before
                    // parsing so repeatedly referencing a large custom
                    // property value cannot multiply parser work outside the
                    // work-step budget.
                    let scan_steps = value.len().saturating_add(63) / 64;
                    if !budget.charge_work(scan_steps.max(1)) {
                        return Vec::new();
                    }
                    match super::syntax::components(value) {
                        Ok(parsed) => {
                            if !budget.charge_work(parsed.len()) {
                                return Vec::new();
                            }
                            let expanded = substitute_variables_inner(&parsed, budget, depth + 1);
                            if budget.failed {
                                return Vec::new();
                            }
                            out.extend(expanded);
                        }
                        Err(error) => budget.push_error(VariableErrorKind::Invalid, error.to_string()),
                    }
                } else if groups.len() > 1 {
                    let fallback: Vec<Component> = groups
                        .iter()
                        .skip(1)
                        .enumerate()
                        .flat_map(|(index, group)| {
                            let mut group = group.clone();
                            if index > 0 {
                                group.insert(0, Component::Comma);
                            }
                            group
                        })
                        .collect();
                    let expanded = substitute_variables_inner(&fallback, budget, depth + 1);
                    if budget.failed {
                        return Vec::new();
                    }
                    out.extend(expanded);
                } else {
                    budget.push_error(
                        VariableErrorKind::Undefined,
                        format!("custom property \"{property_name}\" is not defined"),
                    );
                }
            }
            Component::Function(name, inner) => {
                let inner = substitute_variables_inner(inner, budget, depth + 1);
                if budget.failed {
                    return Vec::new();
                }
                let result = Component::Function(name.clone(), inner);
                if !budget.charge_output(&result) {
                    return Vec::new();
                }
                out.push(result);
            }
            Component::Block(kind, inner) => {
                let inner = substitute_variables_inner(inner, budget, depth + 1);
                if budget.failed {
                    return Vec::new();
                }
                let result = Component::Block(*kind, inner);
                if !budget.charge_output(&result) {
                    return Vec::new();
                }
                out.push(result);
            }
            other => {
                if !budget.charge_output(other) {
                    return Vec::new();
                }
                out.push(other.clone());
            }
        }
    }
    out
}

/// Resolve `var()` references inside a component list with bounded depth,
/// work, output component, and output byte budgets. Exceeding a budget returns
/// an empty list (declaration fallback) and records a typed complexity error.
pub(crate) fn substitute_variables(
    components: &[Component],
    custom_properties: &BTreeMap<String, String>,
    errors: &mut Vec<VariableError>,
) -> Vec<Component> {
    let mut budget = SubstitutionBudget::new(custom_properties, errors);
    let expanded = substitute_variables_inner(components, &mut budget, 0);
    if budget.failed {
        Vec::new()
    } else {
        expanded
    }
}

