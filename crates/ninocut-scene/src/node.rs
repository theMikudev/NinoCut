//! Scene node kinds, node-local data, and local bounds.

use std::fmt;

use ninocut_core::{AssetId, BlendMode, Color, NodeId, PrecompId, Rect, Time, Transform, Vec2};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::asset::AssetUsage;
use crate::gradient::{Gradient, StrokeGradient};
use crate::mask::{Mask, MAX_MASKS_PER_NODE};
use crate::path::{flatten_path, validate_path, PathCommand, PathFillRule};
use crate::precomp::TimeRemap;
use crate::track_matte::TrackMatte;
use crate::validate;
use crate::SceneError;

/// Rounded-corner radii, in pixels, in CSS order.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CornerRadii {
    #[serde(default)]
    pub top_left: f32,
    #[serde(default)]
    pub top_right: f32,
    #[serde(default)]
    pub bottom_right: f32,
    #[serde(default)]
    pub bottom_left: f32,
}

impl CornerRadii {
    #[must_use]
    pub const fn uniform(radius: f32) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    /// The shared radius when all four corners agree.
    #[must_use]
    pub fn uniform_radius(&self) -> Option<f32> {
        (self.top_left == self.top_right
            && self.top_left == self.bottom_right
            && self.top_left == self.bottom_left)
            .then_some(self.top_left)
    }

    /// True when every corner radius is exactly zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        self.top_left == 0.0
            && self.top_right == 0.0
            && self.bottom_right == 0.0
            && self.bottom_left == 0.0
    }

    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        validate::non_negative(self.top_left, id, "corner radius top_left")?;
        validate::non_negative(self.top_right, id, "corner radius top_right")?;
        validate::non_negative(self.bottom_right, id, "corner radius bottom_right")?;
        validate::non_negative(self.bottom_left, id, "corner radius bottom_left")?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFit {
    Contain,
    #[default]
    Cover,
    Fill,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// Slant style requested for scene text.
///
/// Face selection picks the closest available face of the resolved family
/// (italic prefers italic, then oblique, then normal; oblique prefers oblique,
/// then italic, then normal). When the selected face is upright, the text
/// renderer applies cosmic-text's synthetic fake-italic skew (14 degrees) for
/// both italic and oblique requests; advances are unchanged and synthetic
/// emboldening is not generated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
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
    /// Whether this is the default upright style.
    #[must_use]
    pub const fn is_normal(&self) -> bool {
        matches!(self, Self::Normal)
    }

    /// The snake_case keyword used in JSON and CSS.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Italic => "italic",
            Self::Oblique => "oblique",
        }
    }
}

/// Anchor semantics for a node transform.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorMode {
    /// Existing behavior: the anchor shifts the local bounds and is applied
    /// again through the transform anchor.
    #[default]
    Legacy,
    /// `transform.anchor` is a normalized pivot inside the intrinsic box;
    /// `transform.position` is the pivot location.
    Pivot,
}

impl AnchorMode {
    #[must_use]
    pub const fn is_legacy(&self) -> bool {
        match *self {
            Self::Legacy => true,
            Self::Pivot => false,
        }
    }

    #[must_use]
    pub const fn is_pivot(&self) -> bool {
        match *self {
            Self::Legacy => false,
            Self::Pivot => true,
        }
    }
}

/// Size of a text node's layout box.
///
/// Serializes as the string `"auto"` or a `[width, height]` array. The
/// deserializer additionally accepts the legacy `{"x", "y"}` object form.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum TextBoxSize {
    #[default]
    Auto,
    Fixed(Vec2),
}

impl TextBoxSize {
    #[must_use]
    pub const fn is_auto(&self) -> bool {
        match *self {
            Self::Auto => true,
            Self::Fixed(_) => false,
        }
    }

    #[must_use]
    pub const fn fixed_size(&self) -> Option<Vec2> {
        match *self {
            Self::Auto => None,
            Self::Fixed(size) => Some(size),
        }
    }
}

impl Serialize for TextBoxSize {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match *self {
            Self::Auto => serializer.serialize_str("auto"),
            Self::Fixed(size) => [size.x, size.y].serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for TextBoxSize {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct TextBoxSizeVisitor;

        impl<'de> Visitor<'de> for TextBoxSizeVisitor {
            type Value = TextBoxSize;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(
                    "\"auto\", [width, height], or legacy {\"x\": width, \"y\": height}",
                )
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: de::Error,
            {
                if value == "auto" {
                    Ok(TextBoxSize::Auto)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(value), &self))
                }
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let x = seq
                    .next_element::<f32>()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let y = seq
                    .next_element::<f32>()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(3, &self));
                }
                Ok(TextBoxSize::Fixed(Vec2::new(x, y)))
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: de::MapAccess<'de>,
            {
                let mut x: Option<f32> = None;
                let mut y: Option<f32> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "x" => {
                            if x.is_some() {
                                return Err(de::Error::duplicate_field("x"));
                            }
                            x = Some(map.next_value()?);
                        }
                        "y" => {
                            if y.is_some() {
                                return Err(de::Error::duplicate_field("y"));
                            }
                            y = Some(map.next_value()?);
                        }
                        _ => {
                            let _: de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                let x = x.ok_or_else(|| de::Error::missing_field("x"))?;
                let y = y.ok_or_else(|| de::Error::missing_field("y"))?;
                Ok(TextBoxSize::Fixed(Vec2::new(x, y)))
            }
        }

        deserializer.deserialize_any(TextBoxSizeVisitor)
    }
}

/// Text styling at the scene level. Font shaping and metrics arrive in M4;
/// this model carries every value needed for that mapping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    #[serde(default = "default_font_family")]
    pub font_family: String,
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_font_weight")]
    pub font_weight: u16,
    /// Normal, italic, or oblique slant request; omitted from JSON when normal.
    #[serde(default, skip_serializing_if = "FontStyle::is_normal")]
    pub font_style: FontStyle,
    #[serde(default = "default_text_color")]
    pub color: Color,
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default)]
    pub letter_spacing: f32,
    #[serde(default)]
    pub align: TextAlign,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<f32>,
}

fn default_font_family() -> String {
    "sans-serif".to_owned()
}

const fn default_font_size() -> f32 {
    16.0
}

const fn default_font_weight() -> u16 {
    400
}

const fn default_text_color() -> Color {
    Color::WHITE
}

const fn default_line_height() -> f32 {
    1.2
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_family: default_font_family(),
            font_size: default_font_size(),
            font_weight: default_font_weight(),
            font_style: FontStyle::Normal,
            color: default_text_color(),
            line_height: default_line_height(),
            letter_spacing: 0.0,
            align: TextAlign::Left,
            max_width: None,
        }
    }
}

impl TextStyle {
    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        validate::positive(self.font_size, id, "font size")?;
        validate::positive(self.line_height, id, "line height")?;
        if !(1..=1000).contains(&self.font_weight) {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: format!(
                    "font weight must be within 1..=1000, got {}",
                    self.font_weight
                ),
            });
        }
        validate::color(self.color, "text color")?;
        if !self.letter_spacing.is_finite() {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: "letter spacing must be finite".to_owned(),
            });
        }
        if let Some(max_width) = self.max_width {
            validate::positive(max_width, id, "text max width")?;
        }
        Ok(())
    }
}

/// A solid stroke around a shape or text glyph run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub color: Color,
    pub width: f32,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Material {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Color>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
    /// Native gradient fill. Mutually exclusive with `fill`; omitted when
    /// absent so solid-only material JSON is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_gradient: Option<Gradient>,
    /// Native gradient stroke. Mutually exclusive with `stroke`; omitted when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke_gradient: Option<StrokeGradient>,
}

impl Material {
    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        if let Some(fill) = self.fill {
            validate::color(fill, "material fill")?;
        }
        if let Some(stroke) = self.stroke {
            validate::color(stroke.color, "stroke color")?;
            if !stroke.width.is_finite() || stroke.width < 0.0 {
                return Err(SceneError::InvalidColor {
                    context: "stroke width",
                    reason: "width must be finite and non-negative",
                });
            }
        }
        if self.fill.is_some() && self.fill_gradient.is_some() {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: "material may not set both fill and fill_gradient".to_owned(),
            });
        }
        if self.stroke.is_some() && self.stroke_gradient.is_some() {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: "material may not set both stroke and stroke_gradient".to_owned(),
            });
        }
        if let Some(gradient) = &self.fill_gradient {
            gradient.validate(id, "fill_gradient")?;
        }
        if let Some(stroke) = &self.stroke_gradient {
            stroke.validate(id)?;
        }
        Ok(())
    }
}

/// Stable source marker for NinoCut's built-in HTML/CSS parse effects.
///
/// These effects are native renderer primitives produced by the HTML/CSS
/// parser and renderer parity paths; they are not bundled official effect
/// plugins (which are installed separately via the plugin marketplace).
pub const HTML_PARSE_EFFECT_SOURCE: &str = "html_parse";

/// Post-processing effect attached to a node.
///
/// The variants are HTML/CSS parse effects (`source = "html_parse"`): native
/// renderer primitives derived from HTML/CSS filters, shadows, glows, and
/// color adjustments. They are distinct from official WASM effect plugins.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    Blur {
        radius: f32,
    },
    Shadow {
        color: Color,
        offset: Vec2,
        blur: f32,
    },
    ColorAdjust {
        #[serde(default = "default_one")]
        brightness: f32,
        #[serde(default = "default_one")]
        contrast: f32,
        #[serde(default = "default_one")]
        saturation: f32,
    },
    Glow {
        color: Color,
        radius: f32,
        #[serde(default = "default_one")]
        intensity: f32,
    },
}

const fn default_one() -> f32 {
    1.0
}

impl Effect {
    /// Stable source marker: always `html_parse` for built-in node effects.
    #[must_use]
    pub const fn source(&self) -> &'static str {
        HTML_PARSE_EFFECT_SOURCE
    }

    /// Returns true because every built-in node effect is an HTML/CSS parse
    /// effect rather than an installed official plugin.
    #[must_use]
    pub const fn is_html_parse(&self) -> bool {
        true
    }

    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        match *self {
            Self::Blur { radius } => validate::non_negative(radius, id, "blur radius"),
            Self::Shadow {
                color,
                offset,
                blur,
            } => {
                validate::color(color, "shadow color")?;
                if !offset.x.is_finite() || !offset.y.is_finite() {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "shadow offset must be finite".to_owned(),
                    });
                }
                validate::non_negative(blur, id, "shadow blur")
            }
            Self::ColorAdjust {
                brightness,
                contrast,
                saturation,
            } => {
                validate::non_negative(brightness, id, "color_adjust brightness")?;
                validate::non_negative(contrast, id, "color_adjust contrast")?;
                validate::non_negative(saturation, id, "color_adjust saturation")
            }
            Self::Glow {
                color,
                radius,
                intensity,
            } => {
                validate::color(color, "glow color")?;
                validate::non_negative(radius, id, "glow radius")?;
                validate::non_negative(intensity, id, "glow intensity")
            }
        }
    }
}

fn default_plugin_effect_params() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn deserialize_plugin_effect_params<'de, D>(
    deserializer: D,
) -> Result<serde_json::Value, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_null() {
        Ok(default_plugin_effect_params())
    } else {
        Ok(value)
    }
}

const fn default_plugin_effect_enabled() -> bool {
    true
}

/// A per-node WASM effect plugin reference with static parameters.
///
/// `plugin` uses the shared scene identifier grammar. `params` must be a JSON
/// object (JSON `null` deserializes as an empty object). `padding` expands the
/// node's bounded effect region in target pixels and must be finite within
/// `0..=1024`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginEffect {
    pub plugin: String,
    #[serde(
        default = "default_plugin_effect_params",
        deserialize_with = "deserialize_plugin_effect_params"
    )]
    pub params: serde_json::Value,
    #[serde(default = "default_plugin_effect_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub padding: f32,
}

impl PluginEffect {
    /// Create an enabled plugin effect with empty params and zero padding.
    #[must_use]
    pub fn new(plugin: impl Into<String>) -> Self {
        Self {
            plugin: plugin.into(),
            params: default_plugin_effect_params(),
            enabled: true,
            padding: 0.0,
        }
    }

    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        NodeId::new(self.plugin.as_str()).map_err(|error| SceneError::InvalidNode {
            id: id.clone(),
            reason: format!("invalid plugin effect plugin id '{}': {error}", self.plugin),
        })?;
        if !self.params.is_object() {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: "plugin effect params must be a JSON object".to_owned(),
            });
        }
        if !self.padding.is_finite() || !(0.0..=1024.0).contains(&self.padding) {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: format!(
                    "plugin effect padding must be finite and within 0..=1024, got {}",
                    self.padding
                ),
            });
        }
        Ok(())
    }
}

/// The concrete content of a scene node.
///
/// Serialized inline into a node as a `kind` tag plus variant fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodeKind {
    Group,
    Rect {
        size: Vec2,
        #[serde(default)]
        corner_radii: CornerRadii,
    },
    Ellipse {
        radii: Vec2,
    },
    Image {
        asset: AssetId,
        size: Vec2,
        #[serde(default)]
        fit: ImageFit,
        #[serde(default, skip_serializing_if = "CornerRadii::is_zero")]
        corner_radii: CornerRadii,
    },
    Text {
        content: String,
        #[serde(default)]
        style: TextStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        box_size: Option<TextBoxSize>,
    },
    Video {
        asset: AssetId,
        size: Vec2,
        #[serde(default = "zero_time")]
        source_in: Time,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_out: Option<Time>,
        #[serde(default = "default_speed")]
        speed: f32,
        #[serde(default = "default_volume")]
        volume: f32,
        #[serde(default)]
        looped: bool,
    },
    Html {
        markup: String,
        size: Vec2,
    },
    #[serde(rename = "mesh3d")]
    Mesh3D {
        asset: AssetId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Vec2>,
    },
    Path {
        commands: Vec<PathCommand>,
        #[serde(default)]
        closed: bool,
        #[serde(default)]
        fill_rule: PathFillRule,
    },
    Precomp {
        precomp: PrecompId,
        #[serde(default = "zero_time")]
        time_offset: Time,
        #[serde(default = "default_time_scale")]
        time_scale: Time,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        time_remap: Option<TimeRemap>,
    },
}

const fn default_speed() -> f32 {
    1.0
}

const fn default_time_scale() -> Time {
    Time {
        numerator: 1,
        denominator: 1,
    }
}

const fn default_volume() -> f32 {
    1.0
}

fn zero_time() -> Time {
    Time::ZERO
}

impl NodeKind {
    #[must_use]
    pub const fn group() -> Self {
        Self::Group
    }

    #[must_use]
    pub const fn rect(size: Vec2) -> Self {
        Self::Rect {
            size,
            corner_radii: CornerRadii::uniform(0.0),
        }
    }

    #[must_use]
    pub const fn ellipse(radii: Vec2) -> Self {
        Self::Ellipse { radii }
    }

    #[must_use]
    pub fn text(content: impl Into<String>) -> Self {
        Self::Text {
            content: content.into(),
            style: TextStyle::default(),
            box_size: None,
        }
    }

    #[must_use]
    pub fn image(asset: AssetId, size: Vec2) -> Self {
        Self::Image {
            asset,
            size,
            fit: ImageFit::Cover,
            corner_radii: CornerRadii::uniform(0.0),
        }
    }

    #[must_use]
    pub fn video(asset: AssetId, size: Vec2) -> Self {
        Self::Video {
            asset,
            size,
            source_in: Time::ZERO,
            source_out: None,
            speed: 1.0,
            volume: 1.0,
            looped: false,
        }
    }

    #[must_use]
    pub fn html(markup: impl Into<String>, size: Vec2) -> Self {
        Self::Html {
            markup: markup.into(),
            size,
        }
    }

    #[must_use]
    pub fn mesh(asset: AssetId) -> Self {
        Self::Mesh3D { asset, size: None }
    }

    #[must_use]
    pub fn mesh_sized(asset: AssetId, size: Vec2) -> Self {
        Self::Mesh3D {
            asset,
            size: Some(size),
        }
    }

    #[must_use]
    pub fn path(commands: Vec<PathCommand>) -> Self {
        Self::Path {
            commands,
            closed: false,
            fill_rule: PathFillRule::NonZero,
        }
    }

    /// Build a precomposition instance referencing `precomp` with identity
    /// timing (zero offset, unit scale, no remap).
    #[must_use]
    pub fn precomp(precomp: PrecompId) -> Self {
        Self::Precomp {
            precomp,
            time_offset: Time::ZERO,
            time_scale: default_time_scale(),
            time_remap: None,
        }
    }

    /// Build a closed polygon path from points (a star is just a polygon
    /// point list). Returns a path with a move plus line commands and close.
    #[must_use]
    pub fn polygon(points: &[Vec2]) -> Self {
        let mut commands = Vec::with_capacity(points.len() + 2);
        for (index, point) in points.iter().enumerate() {
            if index == 0 {
                commands.push(PathCommand::MoveTo { to: *point });
            } else {
                commands.push(PathCommand::LineTo { to: *point });
            }
        }
        commands.push(PathCommand::Close);
        Self::Path {
            commands,
            closed: true,
            fill_rule: PathFillRule::NonZero,
        }
    }

    #[must_use]
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Rect { .. } => "rect",
            Self::Ellipse { .. } => "ellipse",
            Self::Image { .. } => "image",
            Self::Text { .. } => "text",
            Self::Video { .. } => "video",
            Self::Html { .. } => "html",
            Self::Mesh3D { .. } => "mesh3d",
            Self::Path { .. } => "path",
            Self::Precomp { .. } => "precomp",
        }
    }

    #[must_use]
    pub fn asset(&self) -> Option<&AssetId> {
        match self {
            Self::Image { asset, .. }
            | Self::Video { asset, .. }
            | Self::Mesh3D { asset, .. } => {
                Some(asset)
            }
            _ => None,
        }
    }

    #[must_use]
    pub const fn asset_usage(&self) -> Option<AssetUsage> {
        match self {
            Self::Image { .. } => Some(AssetUsage::Image),
            Self::Video { .. } => Some(AssetUsage::Video),
            Self::Mesh3D { .. } => Some(AssetUsage::Mesh),
            _ => None,
        }
    }

    fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        match self {
            Self::Group => Ok(()),
            Self::Rect { size, corner_radii } => {
                validate::non_negative(size.x, id, "rect width")?;
                validate::non_negative(size.y, id, "rect height")?;
                corner_radii.validate(id)
            }
            Self::Ellipse { radii } => {
                validate::non_negative(radii.x, id, "ellipse x radius")?;
                validate::non_negative(radii.y, id, "ellipse y radius")
            }
            Self::Image {
                asset,
                size,
                corner_radii,
                ..
            } => {
                validate::asset(asset, id)?;
                validate::non_negative(size.x, id, "image width")?;
                validate::non_negative(size.y, id, "image height")?;
                corner_radii.validate(id)
            }
            Self::Text {
                style, box_size, ..
            } => {
                style.validate(id)?;
                if let Some(TextBoxSize::Fixed(size)) = box_size {
                    validate::non_negative(size.x, id, "text box width")?;
                    validate::non_negative(size.y, id, "text box height")?;
                }
                Ok(())
            }
            Self::Video {
                asset,
                size,
                source_in,
                source_out,
                speed,
                volume,
                ..
            } => {
                validate::asset(asset, id)?;
                validate::non_negative(size.x, id, "video width")?;
                validate::non_negative(size.y, id, "video height")?;
                validate::time_non_negative(*source_in, id, "video source_in")?;
                if let Some(source_out) = source_out {
                    validate::time_non_negative(*source_out, id, "video source_out")?;
                    if !time_greater(*source_out, *source_in) {
                        return Err(SceneError::InvalidNode {
                            id: id.clone(),
                            reason: "video source_out must be after source_in".to_owned(),
                        });
                    }
                }
                validate::positive(*speed, id, "video speed")?;
                if !volume.is_finite() || *volume < 0.0 {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: "video volume must be finite and non-negative".to_owned(),
                    });
                }
                Ok(())
            }
            Self::Html { size, .. } => {
                validate::non_negative(size.x, id, "html width")?;
                validate::non_negative(size.y, id, "html height")
            }
            Self::Mesh3D { asset, size } => {
                validate::asset(asset, id)?;
                if let Some(size) = size {
                    validate::non_negative(size.x, id, "mesh width")?;
                    validate::non_negative(size.y, id, "mesh height")?;
                }
                Ok(())
            }
            Self::Path { commands, .. } => validate_path(commands, id),
            Self::Precomp {
                precomp,
                time_offset,
                time_scale,
                time_remap,
            } => {
                PrecompId::new(precomp.as_str()).map_err(|error| SceneError::InvalidNode {
                    id: id.clone(),
                    reason: format!("invalid precomp id '{precomp}': {error}"),
                })?;
                validate::time(*time_offset, id, "precomp time_offset")?;
                validate::time(*time_scale, id, "precomp time_scale")?;
                if let Some(remap) = time_remap {
                    remap.validate().map_err(|reason| SceneError::InvalidNode {
                        id: id.clone(),
                        reason: format!("precomp time_remap: {reason}"),
                    })?;
                }
                Ok(())
            }
        }
    }

    /// Content size in local pixels. Text without an explicit box falls back
    /// to a deterministic approximation until M4 provides shaped metrics.
    fn content_size(&self) -> Vec2 {
        match self {
            Self::Group => Vec2::ZERO,
            Self::Mesh3D { size, .. } => size.unwrap_or(Vec2::ZERO),
            Self::Rect { size, .. }
            | Self::Image { size, .. }
            | Self::Video { size, .. }
            | Self::Html { size, .. } => *size,
            Self::Ellipse { radii } => Vec2::new(radii.x * 2.0, radii.y * 2.0),
            Self::Text {
                content,
                style,
                box_size,
            } => match box_size {
                Some(TextBoxSize::Fixed(size)) => *size,
                Some(TextBoxSize::Auto) | None => approximate_text_size(content, style),
            },
            Self::Path { commands, closed, .. } => {
                let bounds = flatten_path(commands, *closed)
                    .bounds()
                    .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
                Vec2::new(bounds.width, bounds.height)
            }
            Self::Precomp { .. } => Vec2::ZERO,
        }
    }

    /// Axis-aligned content bounds in intrinsic node-local coordinates before
    /// the node anchor is applied. Only path nodes may have a non-zero origin.
    #[must_use]
    pub fn intrinsic_bounds(&self) -> Rect {
        match self {
            Self::Path { commands, closed, .. } => flatten_path(commands, *closed)
                .bounds()
                .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0)),
            _ => {
                let size = self.content_size();
                Rect::new(0.0, 0.0, size.x, size.y)
            }
        }
    }
}

fn approximate_text_size(content: &str, style: &TextStyle) -> Vec2 {
    let lines = content.lines().count().max(1) as f32;
    let longest = content
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0) as f32;
    // Match native shaping: letter spacing advances every glyph, including the
    // final glyph of each line (not just the gaps between glyphs). The estimate
    // uses the longest line's Unicode scalar count as its glyph count; scene
    // text has no max_lines field, so all lines participate in the width. Keep
    // the legacy zero-spacing arithmetic byte-identical and clamp extreme
    // negative spacing at zero width like the shaper's line-width floor.
    let width = if style.letter_spacing == 0.0 {
        style.font_size * 0.6 * longest
    } else {
        (style.font_size * 0.6 * longest + style.letter_spacing * longest).max(0.0)
    };
    Vec2::new(width, style.font_size * style.line_height * lines)
}

fn time_greater(left: Time, right: Time) -> bool {
    i128::from(left.numerator) * i128::from(right.denominator)
        > i128::from(right.numerator) * i128::from(left.denominator)
}

/// One addressable object in the scene graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<NodeId>,
    #[serde(default)]
    pub children: Vec<NodeId>,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default = "default_visible")]
    pub visible: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub blend_mode: BlendMode,
    #[serde(default)]
    pub material: Material,
    #[serde(default)]
    pub effects: Vec<Effect>,
    /// Per-node WASM effect plugin attachments; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plugin_effects: Vec<PluginEffect>,
    /// Optional node masks in node-local coordinates; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<Mask>,
    /// Optional sibling track matte; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_matte: Option<TrackMatte>,
    /// Anchor semantics for this node; omitted in JSON when legacy.
    #[serde(default, skip_serializing_if = "AnchorMode::is_legacy")]
    pub anchor_mode: AnchorMode,
    /// When true, this childless group is an adjustment layer: it applies its
    /// effects, plugin effects, masks, opacity, and blend mode to the layers
    /// painted below it in its sibling composition scope instead of painting
    /// content of its own. Omitted from JSON when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub adjustment: bool,
    /// Optional canonical semantic tags and dotted relationship labels;
    /// omitted from JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Optional per-node motion blur override; `false` holds this node's own
    /// animation at the frame-center time during subframes, `true`/omitted
    /// inherits the scene or CLI setting. Omitted from JSON when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_blur: Option<bool>,
    #[serde(flatten)]
    pub kind: NodeKind,
}

const fn default_visible() -> bool {
    true
}

const fn is_false(value: &bool) -> bool {
    !*value
}

const fn default_opacity() -> f32 {
    1.0
}

impl Node {
    #[must_use]
    pub fn new(id: NodeId, kind: NodeKind) -> Self {
        Self {
            name: id.to_string(),
            id,
            parent: None,
            children: Vec::new(),
            transform: Transform::identity(),
            visible: true,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            material: Material::default(),
            effects: Vec::new(),
            plugin_effects: Vec::new(),
            masks: Vec::new(),
            track_matte: None,
            anchor_mode: AnchorMode::Legacy,
            adjustment: false,
            tags: Vec::new(),
            motion_blur: None,
            kind,
        }
    }

    #[must_use]
    pub fn group(id: NodeId) -> Self {
        Self::new(id, NodeKind::Group)
    }

    /// Create a childless adjustment-layer group. Its effects, plugin
    /// effects, masks, opacity, and blend mode adjust the layers painted below
    /// it in the same sibling composition scope.
    #[must_use]
    pub fn adjustment_group(id: NodeId) -> Self {
        let mut node = Self::group(id);
        node.adjustment = true;
        node
    }

    #[must_use]
    pub fn rect(id: NodeId, size: Vec2) -> Self {
        Self::new(id, NodeKind::Rect {
            size,
            corner_radii: CornerRadii::uniform(0.0),
        })
    }

    pub fn validate(&self) -> Result<(), SceneError> {
        NodeId::new(self.id.as_str()).map_err(|error| SceneError::InvalidNode {
            id: self.id.clone(),
            reason: error.to_string(),
        })?;
        if self.parent.as_ref() == Some(&self.id) {
            return Err(SceneError::InvalidNode {
                id: self.id.clone(),
                reason: "a node may not be its own parent".to_owned(),
            });
        }
        let mut children = std::collections::BTreeSet::new();
        for child in &self.children {
            if child == &self.id {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: "a node may not list itself as a child".to_owned(),
                });
            }
            if !children.insert(child.clone()) {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: format!("child '{child}' is listed more than once"),
                });
            }
            NodeId::new(child.as_str()).map_err(|error| SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!("invalid child id '{child}': {error}"),
            })?;
        }
        if let Some(parent) = &self.parent {
            NodeId::new(parent.as_str()).map_err(|error| SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!("invalid parent id '{parent}': {error}"),
            })?;
        }
        if self.adjustment {
            if !matches!(self.kind, NodeKind::Group) {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: "adjustment layers must be group nodes".to_owned(),
                });
            }
            if !self.children.is_empty() {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: "adjustment layers may not have children".to_owned(),
                });
            }
        }
        if self.tags.len() > crate::tags::MAX_TAGS_PER_NODE {
            return Err(SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!(
                    "tags has {} entries; the maximum is {}",
                    self.tags.len(),
                    crate::tags::MAX_TAGS_PER_NODE
                ),
            });
        }
        let mut tag_set = std::collections::BTreeSet::new();
        for (index, tag) in self.tags.iter().enumerate() {
            crate::tags::validate_tag(tag).map_err(|reason| SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!("tags[{index}]: {reason}"),
            })?;
            if !tag_set.insert(tag.as_str()) {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: format!("tags[{index}]: duplicate tag `{tag}`"),
                });
            }
        }

        let transform = self.transform;
        let position = transform.position;
        let rotation = transform.rotation;
        let scale = transform.scale;
        let anchor = transform.anchor;
        let finite = position.x.is_finite()
            && position.y.is_finite()
            && position.z.is_finite()
            && rotation.x.is_finite()
            && rotation.y.is_finite()
            && rotation.z.is_finite()
            && scale.x.is_finite()
            && scale.y.is_finite()
            && scale.z.is_finite()
            && anchor.x.is_finite()
            && anchor.y.is_finite();
        if !finite {
            return Err(SceneError::InvalidNode {
                id: self.id.clone(),
                reason: "transform components must be finite".to_owned(),
            });
        }
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!("opacity must be within 0..=1, got {}", self.opacity),
            });
        }
        self.material.validate(&self.id)?;
        for effect in &self.effects {
            effect.validate(&self.id)?;
        }
        for effect in &self.plugin_effects {
            effect.validate(&self.id)?;
        }
        if self.masks.len() > MAX_MASKS_PER_NODE {
            return Err(SceneError::InvalidNode {
                id: self.id.clone(),
                reason: format!(
                    "node has {} masks; the maximum is {MAX_MASKS_PER_NODE}",
                    self.masks.len()
                ),
            });
        }
        let mut mask_ids = std::collections::BTreeSet::new();
        for mask in &self.masks {
            if !mask_ids.insert(mask.id.clone()) {
                return Err(SceneError::InvalidNode {
                    id: self.id.clone(),
                    reason: format!("mask id '{}' is listed more than once", mask.id),
                });
            }
            mask.validate(&self.id)?;
        }
        if let Some(track_matte) = &self.track_matte {
            track_matte.validate(&self.id)?;
        }
        self.kind.validate(&self.id)
    }

    /// Axis-aligned content bounds in intrinsic node-local coordinates,
    /// before the anchor shift. Path nodes return their flattened geometry
    /// bounds; other kinds start at the origin.
    #[must_use]
    pub fn intrinsic_bounds(&self) -> Rect {
        self.kind.intrinsic_bounds()
    }

    /// Axis-aligned content bounds for an explicit anchor and anchor mode.
    ///
    /// Legacy keeps the intrinsic origin in the bounds; pivot normalizes the
    /// intrinsic origin into the pivot-local box so the bounds are centered
    /// on the pivot at the local origin.
    #[must_use]
    pub fn local_bounds_for_anchor_mode(&self, anchor: Vec2, mode: AnchorMode) -> Rect {
        let intrinsic = self.intrinsic_bounds();
        let (origin_x, origin_y) = match mode {
            AnchorMode::Legacy => (intrinsic.x, intrinsic.y),
            AnchorMode::Pivot => (0.0, 0.0),
        };
        Rect::new(
            origin_x - anchor.x * intrinsic.width,
            origin_y - anchor.y * intrinsic.height,
            intrinsic.width,
            intrinsic.height,
        )
    }

    /// Axis-aligned content bounds for an explicit anchor (used with animated
    /// transform anchors).
    #[must_use]
    pub fn local_bounds_for_anchor(&self, anchor: Vec2) -> Rect {
        self.local_bounds_for_anchor_mode(anchor, self.anchor_mode)
    }

    /// Axis-aligned content bounds in the node's local coordinate space.
    /// Group bounds come from their children and are therefore empty here.
    #[must_use]
    pub fn local_bounds(&self) -> Rect {
        self.local_bounds_for_anchor(self.transform.anchor)
    }

    /// Axis-aligned content bounds for a supplied intrinsic content rect.
    /// Scene-aware callers use this to resolve precomposition instance
    /// bounds from the referenced definition's canvas size.
    #[must_use]
    pub fn local_bounds_for_intrinsic(&self, intrinsic: Rect) -> Rect {
        let (origin_x, origin_y) = match self.anchor_mode {
            AnchorMode::Legacy => (intrinsic.x, intrinsic.y),
            AnchorMode::Pivot => (0.0, 0.0),
        };
        Rect::new(
            origin_x - self.transform.anchor.x * intrinsic.width,
            origin_y - self.transform.anchor.y * intrinsic.height,
            intrinsic.width,
            intrinsic.height,
        )
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Vec2};

    use super::{AnchorMode, CornerRadii, FontStyle, Node, NodeKind, TextBoxSize, TextStyle};
    use crate::SceneError;

    #[test]
    fn group_and_shape_nodes_default_to_visible() {
        let node = Node::group(NodeId::new("group").unwrap());
        assert!(node.visible);
        assert_eq!(node.opacity, 1.0);
        assert!(node.local_bounds().is_empty());
    }

    #[test]
    fn rect_bounds_respect_anchor() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(100.0, 50.0));
        node.transform.anchor = Vec2::new(0.5, 0.5);
        let bounds = node.local_bounds();
        assert_eq!(bounds.x, -50.0);
        assert_eq!(bounds.y, -25.0);
        assert_eq!(bounds.width, 100.0);
        assert_eq!(bounds.height, 50.0);
    }

    #[test]
    fn pivot_rect_bounds_are_pivot_local_for_explicit_anchors() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(100.0, 50.0));
        node.anchor_mode = AnchorMode::Pivot;
        node.transform.position = ninocut_core::Vec3::new(200.0, 100.0, 0.0);
        for (anchor, expected_x, expected_y) in [
            (Vec2::new(0.5, 0.5), -50.0, -25.0),
            (Vec2::new(0.0, 0.0), 0.0, 0.0),
            (Vec2::new(1.0, 1.0), -100.0, -50.0),
            (Vec2::new(0.25, 0.75), -25.0, -37.5),
        ] {
            node.transform.anchor = anchor;
            let bounds = node.local_bounds();
            assert_eq!(bounds.x, expected_x);
            assert_eq!(bounds.y, expected_y);
            assert_eq!(bounds.width, 100.0);
            assert_eq!(bounds.height, 50.0);
        }
    }

    #[test]
    fn pivot_path_normalizes_intrinsic_origin_and_group_has_zero_bounds() {
        use crate::path::PathCommand;

        let mut path = Node::new(
            NodeId::new("path").unwrap(),
            NodeKind::path(vec![
                PathCommand::MoveTo {
                    to: Vec2::new(-10.0, 5.0),
                },
                PathCommand::LineTo {
                    to: Vec2::new(10.0, 15.0),
                },
            ]),
        );
        path.anchor_mode = AnchorMode::Pivot;
        path.transform.anchor = Vec2::new(0.5, 0.5);
        let bounds = path.local_bounds();
        assert_eq!(bounds.x, -10.0);
        assert_eq!(bounds.y, -5.0);
        assert_eq!(bounds.width, 20.0);
        assert_eq!(bounds.height, 10.0);

        // Legacy keeps the intrinsic origin.
        let legacy = path.local_bounds_for_anchor_mode(Vec2::new(0.5, 0.5), AnchorMode::Legacy);
        assert_eq!(legacy.x, -20.0);
        assert_eq!(legacy.y, 0.0);

        let mut group = Node::group(NodeId::new("group").unwrap());
        group.anchor_mode = AnchorMode::Pivot;
        group.transform.anchor = Vec2::new(0.5, 0.5);
        let group_bounds = group.local_bounds();
        assert_eq!(group_bounds, ninocut_core::Rect::new(0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn text_box_size_auto_and_fixed_serde_are_canonical() {
        let node = Node::new(
            NodeId::new("text").unwrap(),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: TextStyle::default(),
                box_size: Some(TextBoxSize::Auto),
            },
        );
        let value = serde_json::to_value(&node).unwrap();
        assert_eq!(value["box_size"], serde_json::json!("auto"));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, node);

        let fixed = Node::new(
            NodeId::new("fixed").unwrap(),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: TextStyle::default(),
                box_size: Some(TextBoxSize::Fixed(Vec2::new(120.0, 40.0))),
            },
        );
        let value = serde_json::to_value(&fixed).unwrap();
        assert_eq!(value["box_size"], serde_json::json!([120.0, 40.0]));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, fixed);

        // Absent and "auto" resolve to the same estimated fallback bounds.
        let absent = Node::new(
            NodeId::new("absent").unwrap(),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: TextStyle::default(),
                box_size: None,
            },
        );
        assert_eq!(absent.local_bounds(), node.local_bounds());
        assert_eq!(fixed.local_bounds().width, 120.0);
        assert_eq!(fixed.local_bounds().height, 40.0);

        // Legacy object form remains readable for v1 compatibility.
        let legacy: TextBoxSize =
            serde_json::from_value(serde_json::json!({"x": 30.0, "y": 20.0})).unwrap();
        assert_eq!(legacy, TextBoxSize::Fixed(Vec2::new(30.0, 20.0)));
        assert_eq!(serde_json::to_value(legacy).unwrap(), serde_json::json!([30.0, 20.0]));

        assert!(serde_json::from_value::<TextBoxSize>(serde_json::json!("fixed")).is_err());
        assert!(serde_json::from_value::<TextBoxSize>(serde_json::json!([1.0])).is_err());
        assert!(serde_json::from_value::<TextBoxSize>(serde_json::json!([1.0, 2.0, 3.0])).is_err());
    }

    #[test]
    fn anchor_mode_defaults_to_legacy_and_omits_in_json() {
        let legacy = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        assert_eq!(legacy.anchor_mode, AnchorMode::Legacy);
        let value = serde_json::to_value(&legacy).unwrap();
        assert!(value.get("anchor_mode").is_none());
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, legacy);

        let mut pivot = Node::rect(NodeId::new("pivot").unwrap(), Vec2::new(10.0, 10.0));
        pivot.anchor_mode = AnchorMode::Pivot;
        let value = serde_json::to_value(&pivot).unwrap();
        assert_eq!(value["anchor_mode"], serde_json::json!("pivot"));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, pivot);

        let legacy_from_json: AnchorMode =
            serde_json::from_value(serde_json::json!("legacy")).unwrap();
        assert_eq!(legacy_from_json, AnchorMode::Legacy);
        assert!(serde_json::from_value::<AnchorMode>(serde_json::json!("center")).is_err());
    }

    #[test]
    fn text_font_style_defaults_normal_omits_in_json_and_round_trips() {
        let mut style = TextStyle::default();
        assert_eq!(style.font_style, FontStyle::Normal);
        let value = serde_json::to_value(&style).unwrap();
        assert!(
            value.get("font_style").is_none(),
            "default normal style must be omitted so existing text JSON is unchanged"
        );
        let back: TextStyle = serde_json::from_value(value).unwrap();
        assert_eq!(back, style);

        for (name, expected) in [
            ("italic", FontStyle::Italic),
            ("oblique", FontStyle::Oblique),
        ] {
            style.font_style = expected;
            let value = serde_json::to_value(&style).unwrap();
            assert_eq!(value["font_style"], serde_json::json!(name));
            let back: TextStyle = serde_json::from_value(value).unwrap();
            assert_eq!(back, style);
            assert_eq!(expected.as_str(), name);
            assert!(!expected.is_normal());
        }
        let parsed: TextStyle =
            serde_json::from_value(serde_json::json!({"font_style": "italic"})).unwrap();
        assert_eq!(parsed.font_style, FontStyle::Italic);
        let parsed_normal: TextStyle =
            serde_json::from_value(serde_json::json!({"font_style": "normal"})).unwrap();
        assert_eq!(parsed_normal.font_style, FontStyle::Normal);
        assert!(serde_json::from_value::<TextStyle>(serde_json::json!({"font_style": "slanted"})).is_err());

        let node = Node::new(
            NodeId::new("italic-text").unwrap(),
            NodeKind::Text {
                content: "Hello".to_owned(),
                style: TextStyle {
                    font_style: FontStyle::Italic,
                    ..TextStyle::default()
                },
                box_size: None,
            },
        );
        node.validate().expect("italic text node validates");
        let value = serde_json::to_value(&node).unwrap();
        assert_eq!(value["style"]["font_style"], serde_json::json!("italic"));
    }

    #[test]
    fn uniform_corner_radius_helper() {
        assert_eq!(CornerRadii::uniform(5.0).uniform_radius(), Some(5.0));
        let mut radii = CornerRadii::uniform(5.0);
        radii.bottom_left = 7.0;
        assert_eq!(radii.uniform_radius(), None);
    }

    #[test]
    fn ellipse_bounds_use_radii() {
        let node = Node::new(
            NodeId::new("ellipse").unwrap(),
            NodeKind::Ellipse {
                radii: Vec2::new(10.0, 20.0),
            },
        );
        let bounds = node.local_bounds();
        assert_eq!(bounds.width, 20.0);
        assert_eq!(bounds.height, 40.0);
    }

    #[test]
    fn text_bounds_use_box_or_fallback() {
        let node = Node::new(
            NodeId::new("text").unwrap(),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: TextStyle::default(),
                box_size: Some(TextBoxSize::Fixed(Vec2::new(200.0, 40.0))),
            },
        );
        assert_eq!(node.local_bounds().width, 200.0);
        assert_eq!(node.local_bounds().height, 40.0);
    }

    #[test]
    fn approximate_text_size_includes_letter_spacing_per_glyph() {
        let mut style = TextStyle::default();
        let base_width = 16.0f32 * 0.6 * 5.0;

        let zero = super::approximate_text_size("hello", &style);
        assert_eq!(zero.x.to_bits(), base_width.to_bits());
        assert_eq!(zero.y, 16.0 * 1.2);

        // Spacing advances every glyph including the final glyph of the line.
        style.letter_spacing = 4.0;
        let positive = super::approximate_text_size("hello", &style);
        assert_eq!(positive.x, base_width + 4.0 * 5.0);
        assert_eq!(positive.y, zero.y);

        style.letter_spacing = -2.0;
        let negative = super::approximate_text_size("hello", &style);
        assert_eq!(negative.x, base_width - 2.0 * 5.0);
        assert_eq!(negative.y, zero.y);

        // Extreme negative spacing clamps at zero instead of inverting width.
        style.letter_spacing = -100.0;
        assert_eq!(super::approximate_text_size("hello", &style).x, 0.0);

        let node = Node::new(
            NodeId::new("spaced").unwrap(),
            NodeKind::Text {
                content: "hello".to_owned(),
                style: TextStyle {
                    letter_spacing: 4.0,
                    ..TextStyle::default()
                },
                box_size: Some(TextBoxSize::Auto),
            },
        );
        assert_eq!(node.local_bounds().width, base_width + 4.0 * 5.0);
    }

    #[test]
    fn approximate_text_size_multiline_letter_spacing_uses_widest_line() {
        let base_width = 16.0f32 * 0.6 * 5.0;
        let mut style = TextStyle {
            letter_spacing: 4.0,
            ..TextStyle::default()
        };
        let positive = super::approximate_text_size("hello\nhi", &style);
        assert_eq!(positive.x, base_width + 4.0 * 5.0);
        assert_eq!(positive.y, 16.0 * 1.2 * 2.0);

        style.letter_spacing = -2.0;
        let negative = super::approximate_text_size("hello\nhi", &style);
        assert_eq!(negative.x, base_width - 2.0 * 5.0);
        assert_eq!(negative.y, positive.y);

        style.letter_spacing = -100.0;
        assert_eq!(super::approximate_text_size("hello\nhi", &style).x, 0.0);
    }

    #[test]
    fn approximate_text_size_empty_text_has_zero_width_with_letter_spacing() {
        let style = TextStyle {
            letter_spacing: 8.0,
            ..TextStyle::default()
        };
        let empty = super::approximate_text_size("", &style);
        assert_eq!(empty.x.to_bits(), 0.0f32.to_bits());
        assert_eq!(empty.y, 16.0 * 1.2);
    }

    #[test]
    fn invalid_opacity_and_sizes_are_rejected() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        node.opacity = 1.5;
        assert!(matches!(node.validate(), Err(SceneError::InvalidNode { .. })));

        let mut node = Node::rect(
            NodeId::new("negative").unwrap(),
            Vec2::new(-10.0, 10.0),
        );
        node.opacity = 1.0;
        assert!(matches!(node.validate(), Err(SceneError::InvalidNode { .. })));
    }

    #[test]
    fn corner_radii_validate() {
        let node = Node::new(
            NodeId::new("rounded").unwrap(),
            NodeKind::Rect {
                size: Vec2::new(10.0, 10.0),
                corner_radii: CornerRadii::uniform(-1.0),
            },
        );
        assert!(node.validate().is_err());
    }

    #[test]
    fn image_corner_radii_default_validate_and_round_trip() {
        let asset = ninocut_core::AssetId::new("logo.png").unwrap();
        let mut node = Node::new(
            NodeId::new("avatar").unwrap(),
            NodeKind::Image {
                asset: asset.clone(),
                size: Vec2::new(64.0, 64.0),
                fit: super::ImageFit::Cover,
                corner_radii: CornerRadii::uniform(0.0),
            },
        );
        node.validate().unwrap();
        assert!(CornerRadii::uniform(0.0).is_zero());
        let default_json = serde_json::to_value(&node).unwrap();
        assert!(
            default_json.get("corner_radii").is_none(),
            "default zero image corner radii must be omitted from JSON"
        );
        let back: Node = serde_json::from_value(default_json).unwrap();
        assert_eq!(back, node);

        node.kind = NodeKind::Image {
            asset: asset.clone(),
            size: Vec2::new(64.0, 64.0),
            fit: super::ImageFit::Cover,
            corner_radii: CornerRadii {
                top_left: 12.0,
                top_right: 8.0,
                bottom_right: 4.0,
                bottom_left: 0.0,
            },
        };
        node.validate().unwrap();
        let rounded_json = serde_json::to_value(&node).unwrap();
        assert_eq!(rounded_json["corner_radii"]["top_left"], 12.0);
        assert_eq!(rounded_json["corner_radii"]["bottom_right"], 4.0);
        let back: Node = serde_json::from_value(rounded_json).unwrap();
        assert_eq!(back, node);

        let mut omitted = serde_json::to_value(&node).unwrap();
        omitted.as_object_mut().unwrap().remove("corner_radii");
        let back: Node = serde_json::from_value(omitted).unwrap();
        assert!(matches!(
            back.kind,
            NodeKind::Image {
                corner_radii,
                ..
            } if corner_radii.is_zero()
        ));

        for invalid in [-1.0, f32::NAN, f32::INFINITY] {
            node.kind = NodeKind::Image {
                asset: asset.clone(),
                size: Vec2::new(64.0, 64.0),
                fit: super::ImageFit::Cover,
                corner_radii: CornerRadii::uniform(invalid),
            };
            assert!(node.validate().is_err(), "radius {invalid} must be rejected");
        }
    }

    #[test]
    fn node_json_flattens_kind_fields() {
        let node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 20.0));
        let value = serde_json::to_value(&node).unwrap();
        assert_eq!(value["kind"], serde_json::json!("rect"));
        assert_eq!(value["size"]["x"], serde_json::json!(10.0));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, node);
    }

    #[test]
    fn material_colors_are_validated() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        node.material.fill = Some(Color::new(1.0, 1.0, 1.0, 2.0));
        assert!(node.validate().is_err());
    }

    #[test]
    fn material_gradient_fields_validate_and_conflict() {
        use crate::gradient::{Gradient, GradientStop};

        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        node.material.fill_gradient = Some(Gradient::linear(
            90.0,
            vec![
                GradientStop {
                    color: Color::new(1.0, 0.0, 0.0, 1.0),
                    position: Some(0.0),
                },
                GradientStop {
                    color: Color::new(0.0, 0.0, 1.0, 1.0),
                    position: Some(1.0),
                },
            ],
        ));
        node.validate().unwrap();
        node.material.fill = Some(Color::WHITE);
        assert!(node.validate().is_err());
    }

    #[test]
    fn new_effects_validate_parameters() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        node.effects.push(super::Effect::ColorAdjust {
            brightness: 1.0,
            contrast: 1.0,
            saturation: 1.0,
        });
        node.effects.push(super::Effect::Glow {
            color: Color::WHITE,
            radius: 4.0,
            intensity: 1.0,
        });
        node.validate().unwrap();
        node.effects[0] = super::Effect::ColorAdjust {
            brightness: -1.0,
            contrast: 1.0,
            saturation: 1.0,
        };
        assert!(node.validate().is_err());
        node.effects[0] = super::Effect::Glow {
            color: Color::WHITE,
            radius: -1.0,
            intensity: 1.0,
        };
        assert!(node.validate().is_err());
    }

    #[test]
    fn masks_validate_stable_ids_and_duplicates() {
        use crate::mask::{Mask, MaskId, MaskShape};

        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(20.0, 20.0));
        let mask = Mask::new(
            MaskId::new("focus").unwrap(),
            MaskShape::Rect {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
                corner_radius: 2.0,
            },
        );
        node.masks.push(mask.clone());
        node.validate().unwrap();
        node.masks.push(mask);
        assert!(node.validate().is_err());
        let invalid: Mask = serde_json::from_value(serde_json::json!({
            "id": "../bad",
            "shape": {"type": "ellipse", "center": {"x": 0.0, "y": 0.0}, "radii": {"x": 1.0, "y": 1.0}}
        }))
        .unwrap();
        node.masks = vec![invalid];
        assert!(node.validate().is_err());
        node.masks.clear();
        node.validate().unwrap();
    }

    #[test]
    fn path_nodes_use_flattened_intrinsic_bounds_and_anchor() {
        use crate::path::PathCommand;

        let node = Node::new(
            NodeId::new("path").unwrap(),
            NodeKind::path(vec![
                PathCommand::MoveTo {
                    to: Vec2::new(-10.0, 5.0),
                },
                PathCommand::LineTo {
                    to: Vec2::new(10.0, 15.0),
                },
            ]),
        );
        node.validate().unwrap();
        let intrinsic = node.intrinsic_bounds();
        assert_eq!(intrinsic.x, -10.0);
        assert_eq!(intrinsic.y, 5.0);
        assert_eq!(intrinsic.width, 20.0);
        assert_eq!(intrinsic.height, 10.0);
        let mut anchored = node.clone();
        anchored.transform.anchor = Vec2::new(0.5, 0.5);
        let bounds = anchored.local_bounds();
        assert_eq!(bounds.x, -20.0);
        assert_eq!(bounds.y, 0.0);
        assert_eq!(bounds.width, 20.0);
    }

    #[test]
    fn unknown_node_fields_are_ignored_for_forward_compatibility() {
        let mut value = serde_json::to_value(Node::rect(
            NodeId::new("rect").unwrap(),
            Vec2::new(10.0, 10.0),
        ))
        .unwrap();
        value["future_field"] = serde_json::json!({"anything": true});
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back.id.as_str(), "rect");
    }

    #[test]
    fn plugin_effect_defaults_skip_empty_and_normalize_null_params() {
        let node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        let value = serde_json::to_value(&node).unwrap();
        assert!(value.get("plugin_effects").is_none());

        let effect: crate::PluginEffect = serde_json::from_value(serde_json::json!({
            "plugin": "com.example.tint"
        }))
        .unwrap();
        assert_eq!(effect.plugin, "com.example.tint");
        assert_eq!(effect.params, serde_json::json!({}));
        assert!(effect.enabled);
        assert_eq!(effect.padding, 0.0);

        let null_params: crate::PluginEffect = serde_json::from_value(serde_json::json!({
            "plugin": "com.example.tint",
            "params": null
        }))
        .unwrap();
        assert_eq!(null_params.params, serde_json::json!({}));

        let mut with_effect = node.clone();
        with_effect.plugin_effects.push(effect);
        let value = serde_json::to_value(&with_effect).unwrap();
        assert_eq!(value["plugin_effects"][0]["plugin"], "com.example.tint");
        assert_eq!(value["plugin_effects"][0]["params"], serde_json::json!({}));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, with_effect);
    }

    #[test]
    fn plugin_effect_validation_rejects_bad_ids_params_and_padding() {
        let mut node = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        let mut effect = crate::PluginEffect::new("com.example.tint");
        effect.params = serde_json::json!({"amount": 0.5});
        effect.padding = 12.5;
        node.plugin_effects.push(effect);
        node.validate().unwrap();

        let mut bad_id = node.clone();
        bad_id.plugin_effects[0].plugin = "../bad".to_owned();
        assert!(matches!(bad_id.validate(), Err(SceneError::InvalidNode { .. })));

        let mut bad_params = node.clone();
        bad_params.plugin_effects[0].params = serde_json::json!([1, 2]);
        assert!(matches!(bad_params.validate(), Err(SceneError::InvalidNode { .. })));

        let mut negative_padding = node.clone();
        negative_padding.plugin_effects[0].padding = -1.0;
        assert!(matches!(negative_padding.validate(), Err(SceneError::InvalidNode { .. })));

        let mut huge_padding = node.clone();
        huge_padding.plugin_effects[0].padding = 1024.5;
        assert!(matches!(huge_padding.validate(), Err(SceneError::InvalidNode { .. })));

        let mut nan_padding = node;
        nan_padding.plugin_effects[0].padding = f32::NAN;
        assert!(matches!(nan_padding.validate(), Err(SceneError::InvalidNode { .. })));
    }

    #[test]
    fn adjustment_field_defaults_omits_and_round_trips() {
        let plain = Node::group(NodeId::new("plain").unwrap());
        assert!(!plain.adjustment);
        let plain_value = serde_json::to_value(&plain).unwrap();
        assert!(plain_value.get("adjustment").is_none());
        let back: Node = serde_json::from_value(plain_value).unwrap();
        assert_eq!(back, plain);

        let adjustment = Node::adjustment_group(NodeId::new("grade").unwrap());
        assert!(adjustment.adjustment);
        let value = serde_json::to_value(&adjustment).unwrap();
        assert_eq!(value["adjustment"], serde_json::json!(true));
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, adjustment);
        adjustment.validate().unwrap();

        let mut explicit_false = adjustment.clone();
        explicit_false.adjustment = false;
        assert!(serde_json::to_value(&explicit_false)
            .unwrap()
            .get("adjustment")
            .is_none());
    }

    #[test]
    fn adjustment_validation_requires_childless_group() {
        let mut rect = Node::rect(NodeId::new("rect").unwrap(), Vec2::new(10.0, 10.0));
        rect.adjustment = true;
        assert!(matches!(rect.validate(), Err(SceneError::InvalidNode { .. })));

        let mut with_child = Node::adjustment_group(NodeId::new("grade").unwrap());
        let child = NodeId::new("child").unwrap();
        with_child.children.push(child);
        assert!(matches!(
            with_child.validate(),
            Err(SceneError::InvalidNode { .. })
        ));
    }

    #[test]
    fn tags_default_omit_and_round_trip() {
        let mut plain = Node::rect(NodeId::new("plain").unwrap(), Vec2::new(10.0, 10.0));
        assert!(plain.tags.is_empty());
        let plain_value = serde_json::to_value(&plain).unwrap();
        assert!(plain_value.get("tags").is_none());
        let back: Node = serde_json::from_value(plain_value).unwrap();
        assert_eq!(back, plain);

        plain.tags = vec![
            "hero".to_owned(),
            "camera.primary".to_owned(),
            "audio.voiceover".to_owned(),
        ];
        let value = serde_json::to_value(&plain).unwrap();
        assert_eq!(
            value["tags"],
            serde_json::json!(["hero", "camera.primary", "audio.voiceover"])
        );
        let back: Node = serde_json::from_value(value).unwrap();
        assert_eq!(back, plain);
        plain.validate().unwrap();

        // Explicit empty tags deserialize as default and serialize omitted.
        let legacy: Node = serde_json::from_value(serde_json::json!({
            "id": "legacy",
            "children": [],
            "kind": "group",
            "tags": []
        }))
        .unwrap();
        assert!(legacy.tags.is_empty());
        assert!(serde_json::to_value(&legacy).unwrap().get("tags").is_none());
    }

    #[test]
    fn tags_validation_rejects_invalid_values_with_field_paths() {
        let mut node = Node::rect(NodeId::new("tagged").unwrap(), Vec2::new(10.0, 10.0));
        for invalid in [
            "",
            "Hero",
            "hero product",
            "héro",
            ".hero",
            "hero.",
            "hero..primary",
            "hero/primary",
        ] {
            node.tags = vec![invalid.to_owned()];
            let error = node.validate().unwrap_err();
            let message = error.to_string();
            assert!(
                message.contains("invalid node 'tagged': tags[0]:"),
                "{invalid:?}: {message}"
            );
        }

        node.tags = vec!["hero".to_owned(), "hero".to_owned()];
        let duplicate = node.validate().unwrap_err().to_string();
        assert!(duplicate.contains("tags[1]: duplicate tag `hero`"), "{duplicate}");

        let mut too_many = node.clone();
        too_many.tags = (0..=crate::tags::MAX_TAGS_PER_NODE)
            .map(|index| format!("tag{index}"))
            .collect();
        let count_error = too_many.validate().unwrap_err().to_string();
        assert!(count_error.contains("tags has 33 entries"), "{count_error}");

        let mut too_long = node;
        too_long.tags = vec!["a".repeat(crate::tags::MAX_TAG_LENGTH + 1)];
        let length_error = too_long.validate().unwrap_err().to_string();
        assert!(
            length_error.contains("tags[0]: tag is 65 characters long"),
            "{length_error}"
        );
    }
}