//! Scene node kinds, node-local data, and local bounds.

use ninocut_core::{AssetId, BlendMode, Color, NodeId, Rect, Time, Transform, Vec2};
use serde::{Deserialize, Serialize};

use crate::asset::AssetUsage;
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
}

impl Material {
    fn validate(&self) -> Result<(), SceneError> {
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
        Ok(())
    }
}

/// Post-processing effect attached to a node.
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
}

impl Effect {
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
        }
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
    },
    Text {
        content: String,
        #[serde(default)]
        style: TextStyle,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        box_size: Option<Vec2>,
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
}

const fn default_speed() -> f32 {
    1.0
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
            Self::Image { asset, size, .. } => {
                validate::asset(asset, id)?;
                validate::non_negative(size.x, id, "image width")?;
                validate::non_negative(size.y, id, "image height")
            }
            Self::Text {
                style, box_size, ..
            } => {
                style.validate(id)?;
                if let Some(box_size) = box_size {
                    validate::non_negative(box_size.x, id, "text box width")?;
                    validate::non_negative(box_size.y, id, "text box height")?;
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
                Some(size) => *size,
                None => approximate_text_size(content, style),
            },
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
    Vec2::new(
        style.font_size * 0.6 * longest,
        style.font_size * style.line_height * lines,
    )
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
    #[serde(flatten)]
    pub kind: NodeKind,
}

const fn default_visible() -> bool {
    true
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
            kind,
        }
    }

    #[must_use]
    pub fn group(id: NodeId) -> Self {
        Self::new(id, NodeKind::Group)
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
        self.material.validate()?;
        for effect in &self.effects {
            effect.validate(&self.id)?;
        }
        self.kind.validate(&self.id)
    }

    /// Axis-aligned content bounds in the node's local coordinate space.
    /// Group bounds come from their children and are therefore empty here.
    #[must_use]
    pub fn local_bounds(&self) -> Rect {
        let size = self.kind.content_size();
        Rect::new(
            -self.transform.anchor.x * size.x,
            -self.transform.anchor.y * size.y,
            size.x,
            size.y,
        )
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Vec2};

    use super::{CornerRadii, Node, NodeKind, TextStyle};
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
                box_size: Some(Vec2::new(200.0, 40.0)),
            },
        );
        assert_eq!(node.local_bounds().width, 200.0);
        assert_eq!(node.local_bounds().height, 40.0);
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
}