//! Text style model shared by HTML layout, scene text nodes, and the renderer.

use ninocut_core::Color;
use serde::{Deserialize, Serialize};

use crate::{TextError, TextResult};

/// Upper bound for a single font size in pixels.
///
/// This keeps one glyph mask inside a sane memory budget for untrusted
/// documents while still covering large video title cards.
pub const MAX_FONT_SIZE: f32 = 4_096.0;

/// CSS-style numeric font weight in the range `1..=1000`.
///
/// Stored as a transparent newtype so JSON output matches CSS numeric weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FontWeight(pub u16);

impl FontWeight {
    pub const THIN: Self = Self(100);
    pub const EXTRA_LIGHT: Self = Self(200);
    pub const LIGHT: Self = Self(300);
    pub const NORMAL: Self = Self(400);
    pub const MEDIUM: Self = Self(500);
    pub const SEMI_BOLD: Self = Self(600);
    pub const BOLD: Self = Self(700);
    pub const EXTRA_BOLD: Self = Self(800);
    pub const BLACK: Self = Self(900);

    /// Create a weight value. Validation happens in [`TextStyle::validate`].
    #[must_use]
    pub const fn new(value: u16) -> Self {
        Self(value)
    }

    /// The numeric CSS weight.
    #[must_use]
    pub const fn value(self) -> u16 {
        self.0
    }

    /// Whether this weight is inside the CSS `1..=1000` range.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 >= 1 && self.0 <= 1000
    }
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::NORMAL
    }
}

/// Slant of a font face.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontStyle {
    /// Upright face.
    #[default]
    Normal,
    /// Italic face.
    Italic,
    /// Oblique face.
    Oblique,
}

impl FontStyle {
    /// The snake_case style keyword used in JSON and CSS.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Italic => "italic",
            Self::Oblique => "oblique",
        }
    }
}

/// Horizontal alignment of wrapped lines.
///
/// Alignment uses the layout box defined by [`TextStyle::max_width`]. Without a
/// maximum width the text is laid out at its natural width, so there is no
/// visible alignment offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// Lines start at the left edge.
    #[default]
    Left,
    /// Lines are centered in the layout box.
    Center,
    /// Lines end at the right edge.
    Right,
    /// Every line except the last line of a paragraph is expanded to the
    /// layout width by distributing extra space between word gaps.
    Justify,
}

/// A complete, deterministic text style.
///
/// `family` accepts a named family (`"Segoe UI"`, `"Inter"`), the CSS
/// generic keywords `serif`, `sans-serif`, `monospace`, `cursive`, and
/// `fantasy` (case-insensitive), or a comma-separated fallback list such as
/// `"Impact, Anton, sans-serif"`. An empty family selects `sans-serif`.
///
/// When an exact family name is absent, a trailing weight word
/// (`Thin`, `Extra Light`, `Light`, `Regular`, `Medium`, `Semi Bold`,
/// `Bold`, `Extra Bold`, `Black`/`Heavy`, `Extra Black`) is parsed as a
/// weight alias for the base family (for example `Orbitron Black` uses family
/// `Orbitron` with weight 900). An explicit non-default `weight` takes
/// precedence over the suffix; the default weight 400 yields to it.
///
/// A trailing style word (`Italic` or `Oblique`) is parsed as a style alias
/// for the base family (for example `Times New Roman Italic` uses family
/// `Times New Roman` with style italic) and can combine with a weight suffix.
/// An explicit non-default `style` takes precedence over the style suffix; the
/// default normal style yields to it. Face matching selects the closest
/// available face of the family; when the selected face is upright,
/// cosmic-text applies its synthetic fake-italic skew (14 degrees) for italic
/// and oblique requests (advances unchanged). Synthetic emboldening is not
/// generated.
///
/// `line_height` is a multiplier of `size` (CSS unitless `line-height`), and
/// `letter_spacing` is in pixels. `max_width` enables wrapping and alignment;
/// `max_lines` truncates the visible lines.
///
/// The default color is opaque black, matching the CSS initial value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    /// Unquoted named or generic font family.
    pub family: String,
    /// Font size in pixels.
    pub size: f32,
    /// CSS numeric font weight.
    pub weight: FontWeight,
    /// Normal, italic, or oblique.
    pub style: FontStyle,
    /// Straight-alpha color in NinoCut's linear working space.
    pub color: Color,
    /// Line height as a multiplier of `size`.
    pub line_height: f32,
    /// Additional spacing between glyph advances, in pixels.
    pub letter_spacing: f32,
    /// Horizontal line alignment.
    pub align: TextAlign,
    /// Wrap width and alignment box in pixels. `None` disables wrapping and
    /// visible line alignment.
    pub max_width: Option<f32>,
    /// Maximum visible lines. `None` shows every line.
    pub max_lines: Option<usize>,
}

impl TextStyle {
    /// Create a style with the given family and pixel size.
    #[must_use]
    pub fn new(family: impl Into<String>, size: f32) -> Self {
        Self {
            family: family.into(),
            size,
            ..Self::default()
        }
    }

    /// Validate every field before it reaches shaping or rasterization.
    ///
    /// Validation order is fixed, so the same invalid style always reports the
    /// same first error.
    pub fn validate(&self) -> TextResult<()> {
        if !self.size.is_finite() || self.size <= 0.0 {
            return Err(TextError::invalid_style(
                "size",
                "font size must be finite and greater than zero",
            ));
        }
        if self.size > MAX_FONT_SIZE {
            return Err(TextError::invalid_style(
                "size",
                format!("font size must not exceed {MAX_FONT_SIZE} pixels"),
            ));
        }
        if !self.weight.is_valid() {
            return Err(TextError::invalid_style(
                "weight",
                "font weight must be in the CSS range 1..=1000",
            ));
        }
        if !self.line_height.is_finite() || self.line_height <= 0.0 {
            return Err(TextError::invalid_style(
                "line_height",
                "line height multiplier must be finite and greater than zero",
            ));
        }
        let line_height_px = self.size * self.line_height;
        if !line_height_px.is_finite() || line_height_px <= 0.0 {
            return Err(TextError::invalid_style(
                "line_height",
                "font size times line height must be a finite positive pixel value",
            ));
        }
        if !self.letter_spacing.is_finite() {
            return Err(TextError::invalid_style(
                "letter_spacing",
                "letter spacing must be finite",
            ));
        }
        let channels = [self.color.r, self.color.g, self.color.b, self.color.a];
        if channels.iter().any(|channel| !channel.is_finite()) {
            return Err(TextError::invalid_style(
                "color",
                "color channels must be finite",
            ));
        }
        if let Some(width) = self.max_width {
            if !width.is_finite() || width <= 0.0 {
                return Err(TextError::invalid_style(
                    "max_width",
                    "maximum width must be finite and greater than zero",
                ));
            }
        }
        if self.max_lines == Some(0) {
            return Err(TextError::invalid_style(
                "max_lines",
                "maximum lines must be at least one when set",
            ));
        }
        Ok(())
    }

    /// The layout box width in pixels, or `None` for unbounded single-line flow.
    #[must_use]
    pub fn layout_width(&self) -> Option<f32> {
        self.max_width
    }

    /// The line height in pixels derived from `size * line_height`.
    #[must_use]
    pub fn line_height_px(&self) -> f32 {
        self.size * self.line_height
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            family: "sans-serif".to_string(),
            size: 16.0,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            color: Color::BLACK,
            line_height: 1.2,
            letter_spacing: 0.0,
            align: TextAlign::Left,
            max_width: None,
            max_lines: None,
        }
    }
}