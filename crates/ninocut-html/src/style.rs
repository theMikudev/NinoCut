//! Computed style values and the documented CSS value model.
//!
//! All lengths in a [`ComputedStyle`] are either absolute pixels or
//! percentages that layout resolves against the containing block. `em` and
//! `rem` units are resolved during the cascade.

use std::collections::BTreeMap;

use ninocut_core::Color;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::css::calc::{MathExpr, MathFunction};

/// Viewport or content-box size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Size {
    /// Width in pixels.
    pub width: f32,
    /// Height in pixels.
    pub height: f32,
}

impl Size {
    /// Create a size.
    #[must_use]
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Four physical edges (top, right, bottom, left).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Edges<T> {
    /// Top edge.
    pub top: T,
    /// Right edge.
    pub right: T,
    /// Bottom edge.
    pub bottom: T,
    /// Left edge.
    pub left: T,
}

impl<T> Edges<T> {
    /// Build edges from four values.
    #[must_use]
    pub const fn new(top: T, right: T, bottom: T, left: T) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    /// Use the same value on every edge.
    #[must_use]
    pub fn all(value: T) -> Self
    where
        T: Clone,
    {
        Self::new(value.clone(), value.clone(), value.clone(), value)
    }

    /// Sum of the horizontal edges.
    #[must_use]
    pub fn horizontal(&self) -> T
    where
        T: Clone + std::ops::Add<Output = T>,
    {
        self.left.clone() + self.right.clone()
    }

    /// Sum of the vertical edges.
    #[must_use]
    pub fn vertical(&self) -> T
    where
        T: Clone + std::ops::Add<Output = T>,
    {
        self.top.clone() + self.bottom.clone()
    }

    /// Map every edge.
    #[must_use]
    pub fn map<U>(self, mut map: impl FnMut(T) -> U) -> Edges<U> {
        Edges {
            top: map(self.top),
            right: map(self.right),
            bottom: map(self.bottom),
            left: map(self.left),
        }
    }
}

impl Edges<f32> {
    /// Horizontal edges as `left + right`.
    #[must_use]
    pub fn horizontal_f32(self) -> f32 {
        self.left + self.right
    }

    /// Vertical edges as `top + bottom`.
    #[must_use]
    pub fn vertical_f32(self) -> f32 {
        self.top + self.bottom
    }
}

/// Four corner values.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Corners<T> {
    /// Top-left corner.
    pub top_left: T,
    /// Top-right corner.
    pub top_right: T,
    /// Bottom-right corner.
    pub bottom_right: T,
    /// Bottom-left corner.
    pub bottom_left: T,
}

/// A CSS length after cascade-time unit resolution.
#[derive(Debug, Clone, PartialEq)]
pub enum Dimension {
    /// `auto`.
    Auto,
    /// `none`; only valid for `max-width` and `max-height`.
    None,
    /// Absolute pixels.
    Px(f32),
    /// Fraction of the corresponding containing-block dimension (0.5 = 50%).
    Percent(f32),
    /// Deferred `calc()` length-percentage: `px + percent * base`.
    Calc {
        /// Absolute pixel component.
        px: f32,
        /// Percentage fraction component (0.5 = 50%).
        percent: f32,
    },
    /// Deferred `min()`, `max()` or `clamp()` length math.
    Math(MathFunction),
}

impl Dimension {
    /// Zero pixels.
    pub const ZERO: Self = Self::Px(0.0);

    /// Whether the dimension is `auto`.
    #[must_use]
    pub const fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    /// Whether the dimension is `none`.
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Resolve against a base size. `auto` and `none` return `None`.
    #[must_use]
    pub fn resolve(&self, base: f32) -> Option<f32> {
        match self {
            Self::Px(value) => Some(*value),
            Self::Percent(fraction) => Some(base * *fraction),
            Self::Calc { px, percent } => {
                let value = f64::from(*px) + f64::from(base) * f64::from(*percent);
                if value.is_nan() {
                    None
                } else if value > f64::from(f32::MAX) {
                    Some(f32::MAX)
                } else if value < f64::from(f32::MIN) {
                    Some(f32::MIN)
                } else {
                    Some(value as f32)
                }
            }
            Self::Math(function) => function.resolve(base),
            Self::Auto | Self::None => None,
        }
    }

    /// Resolve, treating `auto` and `none` as zero.
    #[must_use]
    pub fn resolve_or_zero(&self, base: f32) -> f32 {
        self.resolve(base).unwrap_or(0.0)
    }

    /// Clamp negative lengths to zero; keywords are unchanged.
    #[must_use]
    pub fn non_negative(&self) -> Self {
        match self {
            Self::Px(value) => Self::Px((*value).max(0.0)),
            Self::Percent(fraction) => Self::Percent((*fraction).max(0.0)),
            Self::Calc { px, percent } => Self::Calc {
                px: (*px).max(0.0),
                percent: (*percent).max(0.0),
            },
            Self::Math(function) => Self::Math(function.clone()),
            other => other.clone(),
        }
    }

    /// Whether this dimension is negative for every non-negative base.
    #[must_use]
    pub(crate) fn is_definitely_negative(&self) -> bool {
        match self {
            Self::Px(value) => *value < 0.0,
            Self::Percent(fraction) => *fraction < 0.0,
            Self::Calc { px, percent } => {
                *px <= 0.0 && *percent <= 0.0 && (*px < 0.0 || *percent < 0.0)
            }
            Self::Math(function) => function.is_definitely_negative(),
            Self::Auto | Self::None => false,
        }
    }

    /// Canonical CSS for deferred `min()`, `max()` and `clamp()` expressions.
    #[must_use]
    pub fn math_css(&self) -> Option<String> {
        match self {
            Self::Math(function) => Some(function.to_css()),
            _ => None,
        }
    }
}

impl Default for Dimension {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum DimensionRepr {
    Auto,
    None,
    Px { value: f32 },
    Percent { fraction: f32 },
    Calc { px: f32, percent: f32 },
    Math { expr: MathExpr },
}

impl Serialize for Dimension {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let repr = match self {
            Self::Auto => DimensionRepr::Auto,
            Self::None => DimensionRepr::None,
            Self::Px(value) => DimensionRepr::Px { value: *value },
            Self::Percent(fraction) => DimensionRepr::Percent { fraction: *fraction },
            Self::Calc { px, percent } => DimensionRepr::Calc { px: *px, percent: *percent },
            Self::Math(function) => DimensionRepr::Math { expr: function.to_expr() },
        };
        repr.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Dimension {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let repr = DimensionRepr::deserialize(deserializer)?;
        Ok(match repr {
            DimensionRepr::Auto => Self::Auto,
            DimensionRepr::None => Self::None,
            DimensionRepr::Px { value } => Self::Px(value),
            DimensionRepr::Percent { fraction } => Self::Percent(fraction),
            DimensionRepr::Calc { px, percent } => Self::Calc { px, percent },
            DimensionRepr::Math { expr } => Self::Math(MathFunction::from_expr(expr)),
        })
    }
}

/// Display type of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Display {
    /// Block-level box.
    Block,
    /// Inline-level box.
    #[default]
    Inline,
    /// Inline-level block container.
    InlineBlock,
    /// Block-level flex container.
    Flex,
    /// Block-level grid container.
    Grid,
    /// Not rendered.
    None,
}

impl Display {
    /// Whether boxes of this display participate as block-level boxes.
    #[must_use]
    pub const fn is_block_level(self) -> bool {
        matches!(self, Self::Block | Self::Flex | Self::Grid)
    }

    /// Whether boxes of this display participate in inline layout.
    #[must_use]
    pub const fn is_inline_level(self) -> bool {
        matches!(self, Self::Inline | Self::InlineBlock)
    }
}

/// CSS `visibility` value.
///
/// Hidden boxes keep their layout geometry and skip their own paint; the value
/// is inherited, so descendants can override back to `visible`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Paint the box and its content normally.
    #[default]
    Visible,
    /// Skip painting the box itself while keeping layout space and allowing
    /// descendants with `visibility: visible` to paint.
    Hidden,
}

/// CSS `z-index` value.
///
/// `auto` leaves paint order unchanged and creates no stacking context.
/// An integer applies to positioned boxes and flex/grid items, creates a
/// stacking context, and orders the box among participating siblings at its
/// nearest stacking context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZIndex {
    /// Do not create a stacking context; keep legacy paint order.
    #[default]
    Auto,
    /// Signed integer stacking level.
    Integer(i32),
}

impl ZIndex {
    /// Whether this value is `auto`.
    #[must_use]
    pub const fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }

    /// The integer stacking level, if any.
    #[must_use]
    pub const fn integer(self) -> Option<i32> {
        match self {
            Self::Auto => None,
            Self::Integer(value) => Some(value),
        }
    }
}

/// CSS `float` value.
///
/// Not inherited; initial `none`. Applies to block-level boxes in supported
/// normal block formatting contexts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Float {
    /// Not floated.
    #[default]
    None,
    /// Float against the left content edge.
    Left,
    /// Float against the right content edge.
    Right,
}

impl Float {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// Whether the box is not floated.
    #[must_use]
    pub const fn is_none(self) -> bool {
        matches!(self, Self::None)
    }
}

/// CSS `clear` value.
///
/// Not inherited; initial `none`. Moves block-level boxes below matching
/// preceding floats in the same supported block formatting context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clear {
    /// Do not clear floats.
    #[default]
    None,
    /// Clear left floats.
    Left,
    /// Clear right floats.
    Right,
    /// Clear both left and right floats.
    Both,
}

impl Clear {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Left => "left",
            Self::Right => "right",
            Self::Both => "both",
        }
    }

    /// Whether no float is cleared.
    #[must_use]
    pub const fn is_none(self) -> bool {
        matches!(self, Self::None)
    }
}

/// Positioning scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    /// Normal flow.
    #[default]
    Static,
    /// Normal flow with a visual offset.
    Relative,
    /// Out of flow, relative to the nearest positioned ancestor.
    Absolute,
    /// Out of flow, relative to the viewport.
    Fixed,
}

impl Position {
    /// Whether the element establishes a containing block for absolute boxes.
    #[must_use]
    pub const fn is_positioned(self) -> bool {
        !matches!(self, Self::Static)
    }

    /// Whether the element is out of normal flow.
    #[must_use]
    pub const fn is_out_of_flow(self) -> bool {
        matches!(self, Self::Absolute | Self::Fixed)
    }
}

/// Box sizing model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoxSizing {
    /// Width and height exclude padding and border.
    #[default]
    ContentBox,
    /// Width and height include padding and border.
    BorderBox,
}

/// Border line style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    /// No border.
    #[default]
    None,
    /// Solid line.
    Solid,
    /// Dashed line.
    Dashed,
    /// Dotted line.
    Dotted,
}

impl BorderStyle {
    /// Whether a border with this style is painted and takes up space.
    #[must_use]
    pub const fn is_visible(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Outline line style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutlineStyle {
    /// No outline.
    #[default]
    None,
    /// Solid line.
    Solid,
    /// Dashed line.
    Dashed,
    /// Dotted line.
    Dotted,
}

impl OutlineStyle {
    /// Whether an outline with this style is painted.
    #[must_use]
    pub const fn is_visible(self) -> bool {
        !matches!(self, Self::None)
    }
}

fn default_outline_width() -> f32 {
    3.0
}

fn default_grid_auto_tracks() -> Vec<TrackSize> {
    vec![TrackSize::Auto]
}

/// One corner radius.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Radius {
    /// Horizontal radius.
    pub x: Dimension,
    /// Vertical radius.
    pub y: Dimension,
}

/// Overflow behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overflow {
    /// Content may paint outside the box.
    #[default]
    Visible,
    /// Content is clipped.
    Hidden,
    /// Content is clipped and scrollable (layout does not implement scrolling).
    Scroll,
    /// Clip only when needed (layout does not implement scrolling).
    Auto,
}

/// Text overflow behavior for single-line content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextOverflow {
    /// Clip overflowing inline content at the content box edge.
    #[default]
    Clip,
    /// Replace clipped trailing content with a U+2026 ellipsis.
    Ellipsis,
}
/// Computed `list-style-type` value.
///
/// The supported subset lists markers with plain text glyphs or deterministic
/// counter strings. Unsupported CSS list-style-type keywords are diagnosed as
/// values outside the subset and never reach computed style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ListStyleType {
    /// No marker; `li` does not generate a marker box.
    None,
    /// Filled bullet; rendered as U+2022 BULLET.
    #[default]
    Disc,
    /// Hollow bullet; rendered as U+25E6 WHITE BULLET.
    Circle,
    /// Small filled square; rendered as U+25AA BLACK SMALL SQUARE.
    Square,
    /// Decimal counter (`1.`, `2.`, ...).
    Decimal,
    /// Zero-padded two-digit decimal counter (`01.`, `02.`, ...).
    DecimalLeadingZero,
    /// Lowercase alphabetic counter (`a.`, `b.`, ...; `aa.` after `z.`).
    LowerAlpha,
    /// Uppercase alphabetic counter (`A.`, `B.`, ...; `AA.` after `Z.`).
    UpperAlpha,
    /// Lowercase Roman counter (`i.`, `ii.`, ...).
    LowerRoman,
    /// Uppercase Roman counter (`I.`, `II.`, ...).
    UpperRoman,
}

impl ListStyleType {
    /// Canonical CSS keyword for this computed value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Disc => "disc",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::Decimal => "decimal",
            Self::DecimalLeadingZero => "decimal-leading-zero",
            Self::LowerAlpha => "lower-alpha",
            Self::UpperAlpha => "upper-alpha",
            Self::LowerRoman => "lower-roman",
            Self::UpperRoman => "upper-roman",
        }
    }

    /// Whether this type generates a visible list marker.
    #[must_use]
    pub const fn has_marker(self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Computed `list-style-position` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ListStylePosition {
    /// Marker sits in the gutter before the principal content box.
    #[default]
    Outside,
    /// Marker is placed inline at the start of the first line.
    Inside,
}

impl ListStylePosition {
    /// Canonical CSS keyword for this computed value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Outside => "outside",
            Self::Inside => "inside",
        }
    }
}

/// Font style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontStyle {
    /// Upright.
    #[default]
    Normal,
    /// Italic.
    Italic,
    /// Oblique.
    Oblique,
}

/// A combination of CSS text-decoration lines.
///
/// `text-decoration-line: none` is represented by all fields false. Distinct
/// line keywords may be combined; duplicate keywords are rejected by the
/// parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TextDecorationLine {
    /// `underline`.
    pub underline: bool,
    /// `overline`.
    pub overline: bool,
    /// `line-through`.
    pub line_through: bool,
}

impl TextDecorationLine {
    /// No decoration line.
    pub const NONE: Self = Self {
        underline: false,
        overline: false,
        line_through: false,
    };

    /// `underline`.
    pub const UNDERLINE: Self = Self {
        underline: true,
        ..Self::NONE
    };

    /// `overline`.
    pub const OVERLINE: Self = Self {
        overline: true,
        ..Self::NONE
    };

    /// `line-through`.
    pub const LINE_THROUGH: Self = Self {
        line_through: true,
        ..Self::NONE
    };

    /// Whether no line keyword is set.
    #[must_use]
    pub const fn is_none(self) -> bool {
        !self.underline && !self.overline && !self.line_through
    }

    /// Union of two line sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self {
            underline: self.underline || other.underline,
            overline: self.overline || other.overline,
            line_through: self.line_through || other.line_through,
        }
    }
}

/// Computed text decoration style.
///
/// Only `solid` is part of the supported subset; `dashed`, `dotted`,
/// `double`, and `wavy` are diagnosed as `html_unsupported_value` and fall
/// back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDecorationStyle {
    /// Solid line.
    #[default]
    Solid,
}

impl TextDecorationStyle {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
        }
    }
}

/// Computed text decoration thickness.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TextDecorationThickness {
    /// `auto`: rendered as `max(1px, font-size / 16)`.
    Auto,
    /// Resolved non-negative length in pixels.
    Px(f32),
}

impl Default for TextDecorationThickness {
    fn default() -> Self {
        Self::Auto
    }
}

impl TextDecorationThickness {
    /// Resolved pixel thickness for a font size.
    #[must_use]
    pub fn to_px(self, font_size: f32) -> f32 {
        match self {
            Self::Auto => (font_size / 16.0).max(1.0),
            Self::Px(value) => value,
        }
    }

    /// Whether the value is `auto`.
    #[must_use]
    pub const fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// Computed underline offset.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TextUnderlineOffset {
    /// `auto`: rendered as `max(1px, font-size / 16)` below the baseline.
    Auto,
    /// Offset in pixels from the alphabetic baseline; negative moves upward.
    Px(f32),
}

impl Default for TextUnderlineOffset {
    fn default() -> Self {
        Self::Auto
    }
}

impl TextUnderlineOffset {
    /// Resolved pixel offset for a font size.
    #[must_use]
    pub fn to_px(self, font_size: f32) -> f32 {
        match self {
            Self::Auto => (font_size / 16.0).max(1.0),
            Self::Px(value) => value,
        }
    }

    /// Whether the value is `auto`.
    #[must_use]
    pub const fn is_auto(self) -> bool {
        matches!(self, Self::Auto)
    }
}

/// Effective decoration values propagated to descendant text for painting.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextDecoration {
    /// Decoration lines.
    pub line: TextDecorationLine,
    /// Decoration style.
    pub style: TextDecorationStyle,
    /// Resolved decoration color.
    pub color: Color,
    /// Decoration thickness.
    pub thickness: TextDecorationThickness,
    /// Underline offset.
    pub underline_offset: TextUnderlineOffset,
}

impl Default for TextDecoration {
    fn default() -> Self {
        Self {
            line: TextDecorationLine::NONE,
            style: TextDecorationStyle::Solid,
            color: Color::BLACK,
            thickness: TextDecorationThickness::Auto,
            underline_offset: TextUnderlineOffset::Auto,
        }
    }
}

/// Computed line height.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LineHeight {
    /// `normal`; layout uses 1.2 times the font size.
    Normal,
    /// Multiple of the font size.
    Number(f32),
    /// Absolute pixels.
    Px(f32),
}

impl LineHeight {
    /// Resolve to pixels using the element font size.
    #[must_use]
    pub fn to_px(self, font_size: f32) -> f32 {
        match self {
            Self::Normal => font_size * 1.2,
            Self::Number(factor) => font_size * factor,
            Self::Px(value) => value,
        }
    }
}

impl Default for LineHeight {
    fn default() -> Self {
        Self::Normal
    }
}

/// Horizontal text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// Left edge.
    #[default]
    Left,
    /// Horizontal center.
    Center,
    /// Right edge.
    Right,
    /// Justified: non-final soft-wrapped lines distribute positive leftover
    /// width across collapsed U+0020 word-separator gaps; the final line and
    /// lines ended by hard breaks or preserved newlines align left.
    Justify,
}

/// Computed CSS `vertical-align` value (not inherited; initial `baseline`).
///
/// Keyword alignments are resolved during inline layout against the line
/// box and font metrics. Signed length/percentage offsets are stored as
/// computed [`Dimension`] values; percentages (including `calc()`/`min()`/
/// `max()`/`clamp()` expressions with a percentage component) resolve against
/// the element's own computed line-height in pixels during layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum VerticalAlign {
    /// Align the box baseline with the line baseline (initial).
    Baseline,
    /// Align the vertical midpoint with the parent baseline plus half the
    /// approximated x-height (0.25em of the parent font size).
    Middle,
    /// Align the top of the box with the top of the line box.
    Top,
    /// Align the bottom of the box with the bottom of the line box.
    Bottom,
    /// Align the top of the box with the top of the parent content area.
    TextTop,
    /// Align the bottom of the box with the bottom of the parent content area.
    TextBottom,
    /// Lower the baseline for subscripts (0.2em downward).
    Sub,
    /// Raise the baseline for superscripts (0.4em upward).
    Super,
    /// Signed length/percentage offset; positive values raise the box.
    Offset(Dimension),
}

impl Default for VerticalAlign {
    fn default() -> Self {
        Self::Baseline
    }
}

/// Text case transformation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextTransform {
    /// No transformation.
    #[default]
    None,
    /// Uppercase.
    Uppercase,
    /// Lowercase.
    Lowercase,
    /// Capitalize the first letter of each word.
    Capitalize,
}

/// CSS white-space processing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhiteSpace {
    /// Collapse spaces and tabs; wrap at soft break opportunities and preserve explicit line breaks only through elements.
    #[default]
    Normal,
    /// Collapse spaces and tabs; suppress automatic wrapping at soft break opportunities.
    NoWrap,
    /// Preserve spaces, tabs, and explicit newlines; do not wrap automatically.
    Pre,
    /// Preserve spaces, tabs, and explicit newlines; wrap at preserved break opportunities.
    PreWrap,
    /// Collapse spaces and tabs; preserve explicit newlines; allow wrapping at soft break opportunities.
    PreLine,
    /// Preserve spaces (including trailing spaces), tabs, and explicit newlines; wrap at preserved spaces and soft break opportunities.
    BreakSpaces,
}

impl WhiteSpace {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::NoWrap => "nowrap",
            Self::Pre => "pre",
            Self::PreWrap => "pre-wrap",
            Self::PreLine => "pre-line",
            Self::BreakSpaces => "break-spaces",
        }
    }

    /// Whether runs of spaces and tabs collapse to a single space.
    #[must_use]
    pub const fn collapses_spaces(self) -> bool {
        matches!(self, Self::Normal | Self::NoWrap | Self::PreLine)
    }

    /// Whether explicit newline characters are preserved as line breaks.
    #[must_use]
    pub const fn preserves_newlines(self) -> bool {
        matches!(
            self,
            Self::Pre | Self::PreWrap | Self::PreLine | Self::BreakSpaces
        )
    }

    /// Whether spaces and tabs are preserved verbatim.
    #[must_use]
    pub const fn preserves_spaces(self) -> bool {
        matches!(self, Self::Pre | Self::PreWrap | Self::BreakSpaces)
    }

    /// Whether automatic soft wrapping at break opportunities is enabled.
    #[must_use]
    pub const fn wraps(self) -> bool {
        matches!(
            self,
            Self::Normal | Self::PreWrap | Self::PreLine | Self::BreakSpaces
        )
    }
}

/// CSS overflow-wrap (legacy alias word-wrap) long-word break mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverflowWrap {
    /// Long unbroken words overflow instead of soft-wrapping inside the word.
    #[default]
    Normal,
    /// Break an otherwise unbreakable word only when it cannot fit on a line by itself.
    BreakWord,
    /// Like break-word, and also considered when calculating min-content intrinsic widths.
    Anywhere,
}

impl OverflowWrap {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::BreakWord => "break-word",
            Self::Anywhere => "anywhere",
        }
    }
}

/// CSS word-break line-breaking mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WordBreak {
    /// Default word-boundary line breaking (whitespace and explicit breaks).
    #[default]
    Normal,
    /// Allow soft breaks between any two characters, including inside words.
    BreakAll,
    /// Prohibit CJK intra-word breaks; non-CJK behavior matches normal (this subset has no CJK break opportunities to suppress).
    KeepAll,
}

impl WordBreak {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::BreakAll => "break-all",
            Self::KeepAll => "keep-all",
        }
    }
}

/// A linear gradient color stop.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    /// Stop color.
    pub color: Color,
    /// Position along the gradient in `0..=1`, or `None` when auto-distributed.
    pub position: Option<f32>,
}

/// Linear gradient data; the renderer owns the actual rasterization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinearGradient {
    /// Angle in degrees, 0 = to top, 90 = to right.
    pub angle_deg: f32,
    /// Color stops in source order.
    pub stops: Vec<GradientStop>,
}

/// Shape of a radial gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadialShape {
    /// Circle.
    Circle,
    /// Ellipse.
    Ellipse,
}

/// Radial gradient data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RadialGradient {
    /// Circle or ellipse.
    pub shape: RadialShape,
    /// Horizontal center offset.
    pub center_x: Dimension,
    /// Vertical center offset.
    pub center_y: Dimension,
    /// Color stops.
    pub stops: Vec<GradientStop>,
}

/// Background image data.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgroundImage {
    /// No background image.
    #[default]
    None,
    /// Linear gradient.
    LinearGradient(LinearGradient),
    /// Radial gradient.
    RadialGradient(RadialGradient),
}

/// Edge keyword for four-value background-position offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundEdge {
    /// Left edge.
    Left,
    /// Right edge.
    Right,
    /// Top edge.
    Top,
    /// Bottom edge.
    Bottom,
}

/// One axis of a computed background-position.
///
/// Relative follows the CSS percentage formula
/// (positioning_area - image_size) * percent + px. Edge is the four-value
/// edge-offset syntax: the offset is measured inward from the named edge and
/// its percentage resolves against the positioning area size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgroundPositionComponent {
    /// Percentage, length, or calc in the CSS position formula.
    Relative(Dimension),
    /// Edge keyword with an inward offset.
    Edge {
        /// Anchor edge.
        edge: BackgroundEdge,
        /// Inward offset; percentages resolve against the positioning area.
        offset: Dimension,
    },
}

impl Default for BackgroundPositionComponent {
    fn default() -> Self {
        Self::Relative(Dimension::Percent(0.0))
    }
}

/// Computed background-position (initial 0% 0%).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BackgroundPosition {
    /// Horizontal axis.
    pub x: BackgroundPositionComponent,
    /// Vertical axis.
    pub y: BackgroundPositionComponent,
}

/// Computed background-size.
///
/// Gradients have no browser intrinsic dimensions; this subset models their
/// intrinsic size as the background positioning area so auto auto, cover,
/// and contain resolve to the positioning area and one explicit dimension
/// with auto preserves the positioning area aspect ratio.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgroundSize {
    /// auto auto: the positioning area size.
    #[default]
    Auto,
    /// Scale to cover the positioning area while preserving aspect ratio.
    Cover,
    /// Scale to fit inside the positioning area while preserving aspect ratio.
    Contain,
    /// One or two explicit dimensions or auto (None).
    Explicit {
        /// Horizontal size; None is auto.
        width: Option<Dimension>,
        /// Vertical size; None is auto.
        height: Option<Dimension>,
    },
}

/// Box used to resolve a background origin or clip area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundBox {
    /// Border box: includes border widths.
    BorderBox,
    /// Padding box: excludes border widths.
    PaddingBox,
    /// Content box: excludes padding and border widths.
    ContentBox,
}

impl BackgroundBox {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
        }
    }
}

/// Computed background-origin (initial padding-box).
///
/// Selects the box the background positioning area is derived from, so
/// percentages and edge offsets resolve against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundOrigin {
    /// Border box.
    BorderBox,
    /// Padding box.
    #[default]
    PaddingBox,
    /// Content box.
    ContentBox,
}

impl BackgroundOrigin {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
        }
    }

    /// Box the positioning area is derived from.
    #[must_use]
    pub const fn as_box(self) -> BackgroundBox {
        match self {
            Self::BorderBox => BackgroundBox::BorderBox,
            Self::PaddingBox => BackgroundBox::PaddingBox,
            Self::ContentBox => BackgroundBox::ContentBox,
        }
    }

    /// The matching `background-clip` box, used when the `background`
    /// shorthand sets one box keyword for both longhands.
    #[must_use]
    pub const fn as_clip(self) -> BackgroundClip {
        match self {
            Self::BorderBox => BackgroundClip::BorderBox,
            Self::PaddingBox => BackgroundClip::PaddingBox,
            Self::ContentBox => BackgroundClip::ContentBox,
        }
    }
}

/// Computed background-clip (initial border-box).
///
/// Selects the box gradient tiles are clipped to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundClip {
    /// Border box (follows border-radius).
    #[default]
    BorderBox,
    /// Padding box.
    PaddingBox,
    /// Content box.
    ContentBox,
}

impl BackgroundClip {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BorderBox => "border-box",
            Self::PaddingBox => "padding-box",
            Self::ContentBox => "content-box",
        }
    }

    /// Box gradient tiles are clipped to.
    #[must_use]
    pub const fn as_box(self) -> BackgroundBox {
        match self {
            Self::BorderBox => BackgroundBox::BorderBox,
            Self::PaddingBox => BackgroundBox::PaddingBox,
            Self::ContentBox => BackgroundBox::ContentBox,
        }
    }
}

/// One axis of computed background-repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundRepeatAxis {
    /// Tile this axis.
    #[default]
    Repeat,
    /// Tile this axis with equal gaps, edge tiles flush.
    Space,
    /// Tile this axis with a rescaled tile so a whole number fits.
    Round,
    /// Paint one image only on this axis.
    NoRepeat,
}

impl BackgroundRepeatAxis {
    /// Canonical CSS keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::Space => "space",
            Self::Round => "round",
            Self::NoRepeat => "no-repeat",
        }
    }
}

/// Computed background-repeat as a horizontal and vertical axis pair.
///
/// The initial value repeats both axes. The legacy single-keyword syntax is
/// kept as constructors and in serialization: equal axes collapse to one
/// keyword, and the `repeat-x`/`repeat-y` shorthands collapse to their
/// canonical keyword.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BackgroundRepeat {
    /// Horizontal axis.
    pub x: BackgroundRepeatAxis,
    /// Vertical axis.
    pub y: BackgroundRepeatAxis,
}

impl BackgroundRepeat {
    /// `repeat` on both axes (initial value).
    #[must_use]
    pub const fn repeat() -> Self {
        Self {
            x: BackgroundRepeatAxis::Repeat,
            y: BackgroundRepeatAxis::Repeat,
        }
    }

    /// `repeat-x` (horizontal repeat, vertical no-repeat).
    #[must_use]
    pub const fn repeat_x() -> Self {
        Self {
            x: BackgroundRepeatAxis::Repeat,
            y: BackgroundRepeatAxis::NoRepeat,
        }
    }

    /// `repeat-y` (vertical repeat, horizontal no-repeat).
    #[must_use]
    pub const fn repeat_y() -> Self {
        Self {
            x: BackgroundRepeatAxis::NoRepeat,
            y: BackgroundRepeatAxis::Repeat,
        }
    }

    /// `no-repeat` on both axes.
    #[must_use]
    pub const fn no_repeat() -> Self {
        Self {
            x: BackgroundRepeatAxis::NoRepeat,
            y: BackgroundRepeatAxis::NoRepeat,
        }
    }

    /// Canonical single CSS keyword when one exists, else `None`.
    #[must_use]
    pub const fn single_keyword(self) -> Option<&'static str> {
        match (self.x, self.y) {
            (BackgroundRepeatAxis::Repeat, BackgroundRepeatAxis::Repeat) => Some("repeat"),
            (BackgroundRepeatAxis::Repeat, BackgroundRepeatAxis::NoRepeat) => Some("repeat-x"),
            (BackgroundRepeatAxis::NoRepeat, BackgroundRepeatAxis::Repeat) => Some("repeat-y"),
            (BackgroundRepeatAxis::NoRepeat, BackgroundRepeatAxis::NoRepeat) => Some("no-repeat"),
            _ => None,
        }
    }

    /// Canonical CSS value: a single keyword when one exists, else the
    /// two-value `horizontal vertical` form.
    #[must_use]
    pub fn as_css(self) -> String {
        match self.single_keyword() {
            Some(keyword) => keyword.to_owned(),
            None => format!("{} {}", self.x.as_str(), self.y.as_str()),
        }
    }
}

/// A box shadow.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoxShadow {
    /// Horizontal offset.
    pub offset_x: f32,
    /// Vertical offset.
    pub offset_y: f32,
    /// Blur radius.
    pub blur: f32,
    /// Spread radius.
    pub spread: f32,
    /// Shadow color.
    pub color: Color,
    /// Inner shadow.
    pub inset: bool,
}

/// A text shadow.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TextShadow {
    /// Horizontal offset.
    pub offset_x: f32,
    /// Vertical offset.
    pub offset_y: f32,
    /// Blur radius.
    pub blur: f32,
    /// Shadow color.
    pub color: Color,
}

/// One transform operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum TransformOp {
    /// Two-dimensional translation.
    Translate {
        /// Horizontal translation.
        x: Dimension,
        /// Vertical translation.
        y: Dimension,
    },
    /// Horizontal translation.
    TranslateX(Dimension),
    /// Vertical translation.
    TranslateY(Dimension),
    /// Two-dimensional scale.
    Scale {
        /// Horizontal factor.
        x: f32,
        /// Vertical factor.
        y: f32,
    },
    /// Horizontal scale.
    ScaleX(f32),
    /// Vertical scale.
    ScaleY(f32),
    /// Rotation in degrees, clockwise.
    Rotate(f32),
    /// Skew in degrees.
    Skew {
        /// Horizontal skew.
        x: f32,
        /// Vertical skew.
        y: f32,
    },
}

/// Flex main-axis direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlexDirection {
    /// Left to right.
    #[default]
    Row,
    /// Right to left.
    RowReverse,
    /// Top to bottom.
    Column,
    /// Bottom to top.
    ColumnReverse,
}

impl FlexDirection {
    /// Whether the main axis is horizontal.
    #[must_use]
    pub const fn is_row(self) -> bool {
        matches!(self, Self::Row | Self::RowReverse)
    }

    /// Whether items are laid out in reverse order.
    #[must_use]
    pub const fn is_reverse(self) -> bool {
        matches!(self, Self::RowReverse | Self::ColumnReverse)
    }
}

/// Flex wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlexWrap {
    /// Single line.
    #[default]
    NoWrap,
    /// Wrap onto additional lines.
    Wrap,
    /// Wrap in reverse cross-axis order.
    WrapReverse,
}

/// Main-axis distribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JustifyContent {
    /// Pack at the start.
    #[default]
    FlexStart,
    /// Pack at the end.
    FlexEnd,
    /// Center.
    Center,
    /// Equal space between items.
    SpaceBetween,
    /// Equal space around items.
    SpaceAround,
    /// Equal space around and between items.
    SpaceEvenly,
    /// Stretch auto-sized tracks (grid v1: behaves as start).
    Stretch,
}

/// Cross-axis alignment of flex lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignContent {
    /// Pack at the start.
    #[default]
    FlexStart,
    /// Pack at the end.
    FlexEnd,
    /// Center.
    Center,
    /// Equal space between lines.
    SpaceBetween,
    /// Equal space around lines.
    SpaceAround,
    /// Equal space around and between lines.
    SpaceEvenly,
    /// Stretch lines (grid v1: stretches auto row tracks).
    Stretch,
}

/// Cross-axis alignment of a flex item or grid item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignItems {
    /// Stretch to the line or grid area size (`normal` maps here).
    #[default]
    Stretch,
    /// Align to the cross-start or grid block-start.
    FlexStart,
    /// Align to the cross-end or grid block-end.
    FlexEnd,
    /// Center.
    Center,
}

/// Per-item cross-axis alignment override.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AlignSelf {
    /// Use the container `align-items`.
    #[default]
    Auto,
    /// Stretch.
    Stretch,
    /// Cross-start or grid block-start.
    FlexStart,
    /// Cross-end or grid block-end.
    FlexEnd,
    /// Center.
    Center,
}

/// Inline-axis alignment of grid items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JustifyItems {
    /// Stretch auto-sized items to the grid area size (`normal` maps here).
    #[default]
    Stretch,
    /// Align to the inline-start (`start` and `left` map here).
    FlexStart,
    /// Align to the inline-end (`end` and `right` map here).
    FlexEnd,
    /// Center.
    Center,
}

/// Per-item inline-axis alignment override for grid items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JustifySelf {
    /// Use the container `justify-items`.
    #[default]
    Auto,
    /// Stretch.
    Stretch,
    /// Inline-start (`start` and `left` map here).
    FlexStart,
    /// Inline-end (`end` and `right` map here).
    FlexEnd,
    /// Center.
    Center,
}

/// Grid auto-placement direction and packing mode.
///
/// Serialized values use kebab-case (`row`, `column`, `row-dense`,
/// `column-dense`); `as_str` returns the CSS keyword sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GridAutoFlow {
    /// Fill rows first with sparse packing.
    #[default]
    Row,
    /// Fill columns first with sparse packing.
    Column,
    /// Fill rows first with dense packing.
    RowDense,
    /// Fill columns first with dense packing.
    ColumnDense,
}

impl GridAutoFlow {
    /// Whether auto-placement fills columns first.
    #[must_use]
    pub const fn is_column(self) -> bool {
        matches!(self, Self::Column | Self::ColumnDense)
    }

    /// Whether auto-placement resets the cursor for each item and fills holes.
    #[must_use]
    pub const fn is_dense(self) -> bool {
        matches!(self, Self::RowDense | Self::ColumnDense)
    }

    /// Canonical CSS keyword sequence for the computed value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Row => "row",
            Self::Column => "column",
            Self::RowDense => "row dense",
            Self::ColumnDense => "column dense",
        }
    }
}

/// A grid track size.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TrackSize {
    /// Fixed or percentage size.
    Fixed(Dimension),
    /// Fraction of leftover space.
    Fraction(f32),
    /// Size to content.
    Auto,
}

/// One side of a grid placement.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum GridPlacement {
    /// Auto-placed.
    #[default]
    Auto,
    /// Explicit one-based line number.
    Line(i32),
    /// Span of N tracks.
    Span(u32),
    /// Named grid area reference (`<custom-ident>`), resolved against the
    /// container's `grid-template-areas`.
    NamedArea(String),
}

/// Start and end placement of a grid area.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GridLine {
    /// Start line or span.
    pub start: GridPlacement,
    /// End line or span.
    pub end: GridPlacement,
}

/// A named grid area rectangle in zero-based track coordinates.
///
/// The row range is `row_start..row_end` and the column range is
/// `column_start..column_end`; `row_end` and `column_end` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GridArea {
    /// First covered row track (zero-based, inclusive).
    pub row_start: usize,
    /// First covered column track (zero-based, inclusive).
    pub column_start: usize,
    /// Row track after the last covered row (zero-based, exclusive).
    pub row_end: usize,
    /// Column track after the last covered column (zero-based, exclusive).
    pub column_end: usize,
}

impl GridArea {
    /// Number of covered rows.
    #[must_use]
    pub const fn row_span(self) -> usize {
        self.row_end.saturating_sub(self.row_start)
    }

    /// Number of covered columns.
    #[must_use]
    pub const fn column_span(self) -> usize {
        self.column_end.saturating_sub(self.column_start)
    }
}

/// Parsed `grid-template-areas` value.
///
/// The initial value `none` is the default (zero rows, zero columns, no
/// areas). Named areas are stored in a deterministic name-sorted map.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GridTemplateAreas {
    /// Named areas keyed by area name.
    pub areas: BTreeMap<String, GridArea>,
    /// Number of rows declared by the template (zero for `none`).
    pub row_count: usize,
    /// Number of columns declared by the template (zero for `none`).
    pub column_count: usize,
}

impl GridTemplateAreas {
    /// Whether this value is `none` (no template rows or columns).
    #[must_use]
    pub const fn is_none(&self) -> bool {
        self.row_count == 0 && self.column_count == 0
    }

    /// Look up one named grid area.
    #[must_use]
    pub fn area(&self, name: &str) -> Option<&GridArea> {
        self.areas.get(name)
    }

    /// Number of template rows.
    #[must_use]
    pub const fn row_count(&self) -> usize {
        self.row_count
    }

    /// Number of template columns.
    #[must_use]
    pub const fn column_count(&self) -> usize {
        self.column_count
    }
}

/// Timing function used by transitions and animations.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Easing {
    /// Linear interpolation.
    Linear,
    /// The CSS `ease` curve.
    Ease,
    /// The CSS `ease-in` curve.
    EaseIn,
    /// The CSS `ease-out` curve.
    EaseOut,
    /// The CSS `ease-in-out` curve.
    EaseInOut,
    /// Custom cubic Bezier with control points in `0..=1` on the x axis.
    CubicBezier {
        /// First control point x.
        x1: f32,
        /// First control point y.
        y1: f32,
        /// Second control point x.
        x2: f32,
        /// Second control point y.
        y2: f32,
    },
}

impl Default for Easing {
    fn default() -> Self {
        Self::Ease
    }
}

/// Animation iteration count.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum IterationCount {
    /// A finite number of iterations.
    Finite(f64),
    /// Loop forever.
    Infinite,
}

/// Animation direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimationDirection {
    /// Forward only.
    #[default]
    Normal,
    /// Backward only.
    Reverse,
    /// Alternate forward/backward.
    Alternate,
    /// Alternate backward/forward.
    AlternateReverse,
}

/// What an animation applies outside its active interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimationFillMode {
    /// No fill.
    #[default]
    None,
    /// Apply the first keyframe before the start.
    Backwards,
    /// Apply the last keyframe after the end.
    Forwards,
    /// Apply both.
    Both,
}

/// Extracted transition specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransitionSpec {
    /// CSS property name, or `all`.
    pub property: String,
    /// Duration in milliseconds.
    pub duration_ms: f64,
    /// Delay in milliseconds.
    pub delay_ms: f64,
    /// Timing function.
    pub easing: Easing,
}

/// Extracted `animation` specification bound to a `@keyframes` name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationSpec {
    /// Target `@keyframes` name.
    pub name: String,
    /// Duration in milliseconds.
    pub duration_ms: f64,
    /// Delay in milliseconds.
    pub delay_ms: f64,
    /// Timing function.
    pub easing: Easing,
    /// Iteration count.
    pub iterations: IterationCount,
    /// Playback direction.
    pub direction: AnimationDirection,
    /// Fill behavior.
    pub fill_mode: AnimationFillMode,
}

/// Text style handed to the [`TextMeasurer`](crate::layout::TextMeasurer).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    /// Font family list, first match wins.
    pub font_family: Vec<String>,
    /// Font size in pixels.
    pub font_size: f32,
    /// Weight from 100 to 900.
    pub font_weight: u16,
    /// Upright or italic.
    pub font_style: FontStyle,
    /// Line height in pixels.
    pub line_height: f32,
    /// Additional spacing added to every shaped glyph advance, in pixels.
    /// Negative values are allowed. NinoCut's native shaping and layout add
    /// this to the final glyph of a line as well (browsers may differ).
    #[serde(default)]
    pub letter_spacing: f32,
    /// Additional spacing added to each word-separator U+0020 space in
    /// measured text, in pixels. Negative values are allowed.
    #[serde(default)]
    pub word_spacing: f32,
    /// First formatted line indentation carried with the text style, in pixels.
    /// Negative values are allowed.
    #[serde(default)]
    pub text_indent: f32,
    /// Paint color.
    pub color: Color,
    /// Horizontal alignment of the containing line.
    pub text_align: TextAlign,
    /// Case transformation.
    pub text_transform: TextTransform,
    /// White-space processing mode.
    #[serde(default)]
    pub white_space: WhiteSpace,
    /// Long-word overflow wrapping mode.
    #[serde(default)]
    pub overflow_wrap: OverflowWrap,
    /// Word-breaking mode.
    #[serde(default)]
    pub word_break: WordBreak,
}

/// Fully computed style for one element.
///
/// Fields hold the documented supported subset; unsupported declarations never
/// reach this structure.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComputedStyle {
    /// Display type.
    pub display: Display,
    /// Visibility (inherited; initial `visible`; hidden boxes keep layout
    /// space and skip their own paint while descendants may override).
    #[serde(default)]
    pub visibility: Visibility,
    /// Stacking level (not inherited; initial `auto`; applies to positioned
    /// boxes and flex/grid items).
    #[serde(default)]
    pub z_index: ZIndex,
    /// Flex/grid item order (not inherited; initial `0`).
    #[serde(default)]
    pub order: i32,
    /// Float (not inherited; initial `none`).
    #[serde(default)]
    pub float: Float,
    /// Clear (not inherited; initial `none`).
    #[serde(default)]
    pub clear: Clear,
    /// Positioning scheme.
    pub position: Position,
    /// Box sizing model.
    pub box_sizing: BoxSizing,
    /// Preferred width.
    pub width: Dimension,
    /// Preferred height.
    pub height: Dimension,
    /// Minimum width.
    pub min_width: Dimension,
    /// Minimum height.
    pub min_height: Dimension,
    /// Maximum width.
    pub max_width: Dimension,
    /// Maximum height.
    pub max_height: Dimension,
    /// Used margins after cascade; auto remains until layout resolves it.
    pub margin: Edges<Dimension>,
    /// Padding.
    pub padding: Edges<Dimension>,
    /// Border widths in pixels (CSS initial `medium` = 3px).
    pub border_width: Edges<f32>,
    /// Border styles.
    pub border_style: Edges<BorderStyle>,
    /// Border colors.
    pub border_color: Edges<Color>,
    /// Corner radii.
    pub border_radius: Corners<Radius>,
    /// Outline width in pixels (CSS initial `medium` = 3px; outlines are not inherited).
    #[serde(default = "default_outline_width")]
    pub outline_width: f32,
    /// Outline style (not inherited; initial none).
    #[serde(default)]
    pub outline_style: OutlineStyle,
    /// Outline color (not inherited; initial currentColor resolved by the cascade).
    #[serde(default)]
    pub outline_color: Color,
    /// Outline offset in pixels (not inherited; negative allowed).
    #[serde(default)]
    pub outline_offset: f32,
    /// Text color.
    pub color: Color,
    /// Background color.
    pub background_color: Color,
    /// Background gradient.
    pub background_image: BackgroundImage,
    /// Background image position (not inherited; initial 0% 0%).
    #[serde(default)]
    pub background_position: BackgroundPosition,
    /// Background image size (not inherited; initial auto).
    #[serde(default)]
    pub background_size: BackgroundSize,
    /// Background image repeat (not inherited; initial repeat on both axes).
    #[serde(default)]
    pub background_repeat: BackgroundRepeat,
    /// Background positioning area (not inherited; initial padding-box).
    #[serde(default)]
    pub background_origin: BackgroundOrigin,
    /// Background painting/clipping area (not inherited; initial border-box).
    #[serde(default)]
    pub background_clip: BackgroundClip,
    /// Font families.
    pub font_family: Vec<String>,
    /// Font size in pixels.
    pub font_size: f32,
    /// Font weight.
    pub font_weight: u16,
    /// Font style.
    pub font_style: FontStyle,
    /// Line height.
    pub line_height: LineHeight,
    /// Additional spacing added to every shaped glyph advance, in pixels.
    /// Inherited; initial `normal` computes to 0px.
    #[serde(default)]
    pub letter_spacing: f32,
    /// Additional spacing added to each word-separator U+0020 space, in pixels.
    /// Inherited; initial `normal` computes to 0px.
    #[serde(default)]
    pub word_spacing: f32,
    /// Indentation applied to the first formatted line of a block container, in
    /// pixels. Inherited; initial `normal` computes to 0px.
    #[serde(default)]
    pub text_indent: f32,
    /// Text alignment.
    pub text_align: TextAlign,
    /// Vertical alignment of inline-level boxes (not inherited; initial baseline).
    #[serde(default)]
    pub vertical_align: VerticalAlign,
    /// Text case transformation.
    pub text_transform: TextTransform,
    /// Text decoration lines (not inherited; propagated visually to in-flow descendants).
    #[serde(default)]
    pub text_decoration_line: TextDecorationLine,
    /// Text decoration style (not inherited; initial solid).
    #[serde(default)]
    pub text_decoration_style: TextDecorationStyle,
    /// Text decoration color (not inherited; initial currentColor resolved by the cascade).
    #[serde(default)]
    pub text_decoration_color: Color,
    /// Text decoration thickness (not inherited; initial auto).
    #[serde(default)]
    pub text_decoration_thickness: TextDecorationThickness,
    /// Underline offset (not inherited; initial auto).
    #[serde(default)]
    pub text_underline_offset: TextUnderlineOffset,
    /// White-space processing mode.
    #[serde(default)]
    pub white_space: WhiteSpace,
    /// Long-word overflow wrapping mode.
    #[serde(default)]
    pub overflow_wrap: OverflowWrap,
    /// Word-breaking mode.
    #[serde(default)]
    pub word_break: WordBreak,
    /// Opacity in `0..=1`.
    pub opacity: f32,
    /// Overflow behavior.
    pub overflow: Overflow,
    /// Text overflow behavior (not inherited; initial `clip`).
    #[serde(default)]
    pub text_overflow: TextOverflow,
    /// List marker type for list items (inherited; initial `disc`).
    #[serde(default)]
    pub list_style_type: ListStyleType,
    /// List marker position for list items (inherited; initial `outside`).
    #[serde(default)]
    pub list_style_position: ListStylePosition,
    /// Transform list.
    pub transform: Vec<TransformOp>,
    /// Box shadows.
    pub box_shadows: Vec<BoxShadow>,
    /// Text shadows.
    pub text_shadows: Vec<TextShadow>,
    /// Flex direction.
    pub flex_direction: FlexDirection,
    /// Flex wrapping.
    pub flex_wrap: FlexWrap,
    /// Main-axis distribution.
    pub justify_content: JustifyContent,
    /// Cross-axis alignment.
    pub align_items: AlignItems,
    /// Multi-line distribution.
    pub align_content: AlignContent,
    /// Per-item alignment.
    pub align_self: AlignSelf,
    /// Inline-axis alignment of grid items.
    #[serde(default)]
    pub justify_items: JustifyItems,
    /// Per-item inline-axis alignment override for grid items.
    #[serde(default)]
    pub justify_self: JustifySelf,
    /// Grow factor.
    pub flex_grow: f32,
    /// Shrink factor.
    pub flex_shrink: f32,
    /// Flex base size.
    pub flex_basis: Dimension,
    /// Row gap.
    pub row_gap: Dimension,
    /// Column gap.
    pub column_gap: Dimension,
    /// Grid column tracks.
    pub grid_template_columns: Vec<TrackSize>,
    /// Grid row tracks.
    pub grid_template_rows: Vec<TrackSize>,
    /// Implicit grid column track sizes, cycled across implicit columns.
    ///
    /// Non-inherited; initial `auto` (a single [`TrackSize::Auto`] entry).
    #[serde(default = "default_grid_auto_tracks")]
    pub grid_auto_columns: Vec<TrackSize>,
    /// Implicit grid row track sizes, cycled across implicit rows.
    ///
    /// Non-inherited; initial `auto` (a single [`TrackSize::Auto`] entry).
    #[serde(default = "default_grid_auto_tracks")]
    pub grid_auto_rows: Vec<TrackSize>,
    /// Grid auto-placement direction.
    pub grid_auto_flow: GridAutoFlow,
    /// Named grid areas from `grid-template-areas`.
    ///
    /// Non-inherited; initial `none` (empty [`GridTemplateAreas`]).
    #[serde(default)]
    pub grid_template_areas: GridTemplateAreas,
    /// Grid column placement.
    pub grid_column: GridLine,
    /// Grid row placement.
    pub grid_row: GridLine,
    /// Transitions in source order.
    pub transitions: Vec<TransitionSpec>,
    /// Animations in source order.
    pub animations: Vec<AnimationSpec>,
    /// Resolved custom properties.
    pub custom_properties: BTreeMap<String, String>,
    /// Offsets for relatively positioned boxes.
    pub inset_top: Dimension,
    /// Right inset.
    pub inset_right: Dimension,
    /// Bottom inset.
    pub inset_bottom: Dimension,
    /// Left inset.
    pub inset_left: Dimension,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self::initial()
    }
}

impl ComputedStyle {
    /// CSS initial values for the supported subset.
    #[must_use]
    pub fn initial() -> Self {
        Self {
            display: Display::Inline,
            visibility: Visibility::Visible,
            z_index: ZIndex::Auto,
            order: 0,
            float: Float::None,
            clear: Clear::None,
            position: Position::Static,
            box_sizing: BoxSizing::ContentBox,
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_width: Dimension::None,
            max_height: Dimension::None,
            margin: Edges::all(Dimension::Px(0.0)),
            padding: Edges::all(Dimension::Px(0.0)),
            border_width: Edges::all(3.0),
            border_style: Edges::all(BorderStyle::None),
            border_color: Edges::all(Color::BLACK),
            border_radius: Corners {
                top_left: Radius::default(),
                top_right: Radius::default(),
                bottom_right: Radius::default(),
                bottom_left: Radius::default(),
            },
            outline_width: 3.0,
            outline_style: OutlineStyle::None,
            outline_color: Color::BLACK,
            outline_offset: 0.0,
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background_image: BackgroundImage::None,
            background_position: BackgroundPosition::default(),
            background_size: BackgroundSize::default(),
            background_repeat: BackgroundRepeat::default(),
            background_origin: BackgroundOrigin::default(),
            background_clip: BackgroundClip::default(),
            font_family: vec!["sans-serif".to_owned()],
            font_size: 16.0,
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            letter_spacing: 0.0,
            word_spacing: 0.0,
            text_indent: 0.0,
            text_align: TextAlign::Left,
            vertical_align: VerticalAlign::Baseline,
            text_transform: TextTransform::None,
            white_space: WhiteSpace::Normal,
            overflow_wrap: OverflowWrap::Normal,
            word_break: WordBreak::Normal,
            text_decoration_line: TextDecorationLine::NONE,
            text_decoration_style: TextDecorationStyle::Solid,
            text_decoration_color: Color::BLACK,
            text_decoration_thickness: TextDecorationThickness::Auto,
            text_underline_offset: TextUnderlineOffset::Auto,
            opacity: 1.0,
            overflow: Overflow::Visible,
            text_overflow: TextOverflow::Clip,
            list_style_type: ListStyleType::Disc,
            list_style_position: ListStylePosition::Outside,
            transform: Vec::new(),
            box_shadows: Vec::new(),
            text_shadows: Vec::new(),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::FlexStart,
            align_self: AlignSelf::Auto,
            justify_items: JustifyItems::Stretch,
            justify_self: JustifySelf::Auto,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dimension::Auto,
            row_gap: Dimension::Px(0.0),
            column_gap: Dimension::Px(0.0),
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_auto_columns: default_grid_auto_tracks(),
            grid_auto_rows: default_grid_auto_tracks(),
            grid_auto_flow: GridAutoFlow::Row,
            grid_template_areas: GridTemplateAreas::default(),
            grid_column: GridLine::default(),
            grid_row: GridLine::default(),
            transitions: Vec::new(),
            animations: Vec::new(),
            custom_properties: BTreeMap::new(),
            inset_top: Dimension::Auto,
            inset_right: Dimension::Auto,
            inset_bottom: Dimension::Auto,
            inset_left: Dimension::Auto,
        }
    }

    /// Create the initial style with inherited fields taken from a parent.
    #[must_use]
    pub fn inherited_from(parent: &Self) -> Self {
        let mut style = Self::initial();
        style.visibility = parent.visibility;
        style.color = parent.color;
        style.font_family = parent.font_family.clone();
        style.font_size = parent.font_size;
        style.font_weight = parent.font_weight;
        style.font_style = parent.font_style;
        style.line_height = parent.line_height;
        style.letter_spacing = parent.letter_spacing;
        style.word_spacing = parent.word_spacing;
        style.text_indent = parent.text_indent;
        style.text_align = parent.text_align;
        style.text_transform = parent.text_transform;
        style.white_space = parent.white_space;
        style.overflow_wrap = parent.overflow_wrap;
        style.word_break = parent.word_break;
        style.list_style_type = parent.list_style_type;
        style.list_style_position = parent.list_style_position;
        style.custom_properties = parent.custom_properties.clone();
        style
    }

    /// Effective border width on every edge (zero for `border-style: none`).
    #[must_use]
    pub fn effective_border_width(&self) -> Edges<f32> {
        Edges {
            top: if self.border_style.top.is_visible() {
                self.border_width.top
            } else {
                0.0
            },
            right: if self.border_style.right.is_visible() {
                self.border_width.right
            } else {
                0.0
            },
            bottom: if self.border_style.bottom.is_visible() {
                self.border_width.bottom
            } else {
                0.0
            },
            left: if self.border_style.left.is_visible() {
                self.border_width.left
            } else {
                0.0
            },
        }
    }

    /// Effective text decoration values carried by this element's painting.
    #[must_use]
    pub fn text_decoration(&self) -> TextDecoration {
        TextDecoration {
            line: self.text_decoration_line,
            style: self.text_decoration_style,
            color: self.text_decoration_color,
            thickness: self.text_decoration_thickness,
            underline_offset: self.text_underline_offset,
        }
    }

    /// Text style for measurement and text-box creation.
    #[must_use]
    pub fn text_style(&self) -> TextStyle {
        TextStyle {
            font_family: self.font_family.clone(),
            font_size: self.font_size,
            font_weight: self.font_weight,
            font_style: self.font_style,
            line_height: self.line_height.to_px(self.font_size),
            letter_spacing: self.letter_spacing,
            word_spacing: self.word_spacing,
            text_indent: self.text_indent,
            color: self.color,
            text_align: self.text_align,
            text_transform: self.text_transform,
            white_space: self.white_space,
            overflow_wrap: self.overflow_wrap,
            word_break: self.word_break,
        }
    }

    /// Whether this style paints a visible background.
    #[must_use]
    pub fn has_background(&self) -> bool {
        !self.background_color.is_transparent() || !matches!(self.background_image, BackgroundImage::None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Dimension, Edges, LineHeight};

    #[test]
    fn dimensions_resolve() {
        assert_eq!(Dimension::Px(10.0).resolve(100.0), Some(10.0));
        assert_eq!(Dimension::Percent(0.5).resolve(100.0), Some(50.0));
        assert_eq!(Dimension::Auto.resolve(100.0), None);
        assert_eq!(Dimension::Percent(0.5).resolve_or_zero(200.0), 100.0);
    }

    #[test]
    fn edges_sum() {
        let edges = Edges::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!(edges.horizontal_f32(), 6.0);
        assert_eq!(edges.vertical_f32(), 4.0);
        assert_eq!(LineHeight::Normal.to_px(10.0), 12.0);
    }
}
