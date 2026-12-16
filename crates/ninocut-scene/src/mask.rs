//! Node masks: stable, deterministic shape masks in node-local space.

use std::fmt;

use ninocut_core::{IdError, NodeId, Rect, Transform, Vec2};
use serde::{Deserialize, Serialize};

use crate::validate;
use crate::SceneError;

/// Maximum number of masks attached to one node.
pub const MAX_MASKS_PER_NODE: usize = 64;
/// Maximum number of polygon points in one mask shape.
pub const MAX_MASK_POLYGON_POINTS: usize = 4096;

/// Stable identifier of a mask inside a node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MaskId(String);

impl MaskId {
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        NodeId::new(value.clone())?;
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for MaskId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl TryFrom<&str> for MaskId {
    type Error = IdError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for MaskId {
    type Error = IdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Geometry of one mask, in node-local pixel coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MaskShape {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        corner_radius: f32,
    },
    Ellipse {
        center: Vec2,
        radii: Vec2,
    },
    Polygon {
        points: Vec<Vec2>,
    },
}

impl MaskShape {
    /// Axis-aligned bounds of the raw shape before `Mask::transform`.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        match self {
            Self::Rect {
                x,
                y,
                width,
                height,
                ..
            } => Rect::new(*x, *y, *width, *height),
            Self::Ellipse { center, radii } => Rect::new(
                center.x - radii.x,
                center.y - radii.y,
                radii.x * 2.0,
                radii.y * 2.0,
            ),
            Self::Polygon { points } => polygon_bounds(points),
        }
    }

    fn validate(&self, owner: &NodeId, mask_id: &MaskId) -> Result<(), SceneError> {
        match self {
            Self::Rect {
                x,
                y,
                width,
                height,
                corner_radius,
            } => {
                if !x.is_finite() || !y.is_finite() {
                    return Err(SceneError::InvalidNode {
                        id: owner.clone(),
                        reason: format!("mask '{mask_id}' rect origin must be finite"),
                    });
                }
                validate::non_negative(*width, owner, "mask rect width")?;
                validate::non_negative(*height, owner, "mask rect height")?;
                validate::non_negative(*corner_radius, owner, "mask rect corner_radius")
            }
            Self::Ellipse { center, radii } => {
                if !center.x.is_finite() || !center.y.is_finite() {
                    return Err(SceneError::InvalidNode {
                        id: owner.clone(),
                        reason: format!("mask '{mask_id}' ellipse center must be finite"),
                    });
                }
                validate::non_negative(radii.x, owner, "mask ellipse x radius")?;
                validate::non_negative(radii.y, owner, "mask ellipse y radius")
            }
            Self::Polygon { points } => {
                if !(3..=MAX_MASK_POLYGON_POINTS).contains(&points.len()) {
                    return Err(SceneError::InvalidNode {
                        id: owner.clone(),
                        reason: format!(
                            "mask '{mask_id}' polygon requires 3..={MAX_MASK_POLYGON_POINTS} points, got {}",
                            points.len()
                        ),
                    });
                }
                for point in points {
                    if !point.x.is_finite() || !point.y.is_finite() {
                        return Err(SceneError::InvalidNode {
                            id: owner.clone(),
                            reason: format!("mask '{mask_id}' polygon points must be finite"),
                        });
                    }
                }
                Ok(())
            }
        }
    }
}

fn polygon_bounds(points: &[Vec2]) -> Rect {
    let mut points = points.iter().filter(|point| point.x.is_finite() && point.y.is_finite());
    let Some(first) = points.next() else {
        return Rect::new(0.0, 0.0, 0.0, 0.0);
    };
    let mut left = first.x;
    let mut right = first.x;
    let mut top = first.y;
    let mut bottom = first.y;
    for point in points {
        left = left.min(point.x);
        right = right.max(point.x);
        top = top.min(point.y);
        bottom = bottom.max(point.y);
    }
    Rect::new(left, top, right - left, bottom - top)
}

/// How a mask combines with earlier enabled masks on the same node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskMode {
    #[default]
    Add,
    Subtract,
    Intersect,
}

/// One node mask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    pub id: MaskId,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub shape: MaskShape,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub feather: f32,
    #[serde(default)]
    pub invert: bool,
    #[serde(default = "default_one")]
    pub opacity: f32,
    #[serde(default)]
    pub mode: MaskMode,
}

const fn default_true() -> bool {
    true
}

const fn default_one() -> f32 {
    1.0
}

impl Mask {
    #[must_use]
    pub fn new(id: MaskId, shape: MaskShape) -> Self {
        Self {
            name: id.to_string(),
            id,
            enabled: true,
            shape,
            transform: Transform::identity(),
            feather: 0.0,
            invert: false,
            opacity: 1.0,
            mode: MaskMode::Add,
        }
    }

    pub(crate) fn validate(&self, owner: &NodeId) -> Result<(), SceneError> {
        NodeId::new(self.id.as_str()).map_err(|error| SceneError::InvalidNode {
            id: owner.clone(),
            reason: format!("invalid mask id '{}': {error}", self.id),
        })?;
        self.shape.validate(owner, &self.id)?;
        let transform = self.transform;
        let finite = transform.position.x.is_finite()
            && transform.position.y.is_finite()
            && transform.position.z.is_finite()
            && transform.rotation.x.is_finite()
            && transform.rotation.y.is_finite()
            && transform.rotation.z.is_finite()
            && transform.scale.x.is_finite()
            && transform.scale.y.is_finite()
            && transform.scale.z.is_finite()
            && transform.anchor.x.is_finite()
            && transform.anchor.y.is_finite();
        if !finite {
            return Err(SceneError::InvalidNode {
                id: owner.clone(),
                reason: format!("mask '{}' transform components must be finite", self.id),
            });
        }
        validate::non_negative(self.feather, owner, "mask feather")?;
        if !self.opacity.is_finite() || !(0.0..=1.0).contains(&self.opacity) {
            return Err(SceneError::InvalidNode {
                id: owner.clone(),
                reason: format!(
                    "mask '{}' opacity must be within 0..=1, got {}",
                    self.id, self.opacity
                ),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{NodeId, Vec2};
    use serde_json::json;

    use super::{Mask, MaskId, MaskMode, MaskShape};

    fn owner() -> NodeId {
        NodeId::new("node").unwrap()
    }

    #[test]
    fn masks_round_trip_through_json() {
        let mask = Mask {
            name: "Focus".to_owned(),
            feather: 4.0,
            invert: true,
            mode: MaskMode::Subtract,
            ..Mask::new(
                MaskId::new("focus").unwrap(),
                MaskShape::Ellipse {
                    center: Vec2::new(50.0, 25.0),
                    radii: Vec2::new(20.0, 10.0),
                },
            )
        };
        mask.validate(&owner()).unwrap();
        let value = serde_json::to_value(&mask).unwrap();
        assert_eq!(value["id"], json!("focus"));
        assert_eq!(value["shape"]["type"], json!("ellipse"));
        assert_eq!(value["mode"], json!("subtract"));
        let back: Mask = serde_json::from_value(value).unwrap();
        assert_eq!(back, mask);
    }

    #[test]
    fn mask_shapes_validate_counts_and_finiteness() {
        let owner = owner();
        let polygon = Mask::new(
            MaskId::new("poly").unwrap(),
            MaskShape::Polygon {
                points: vec![Vec2::ZERO, Vec2::new(10.0, 0.0)],
            },
        );
        assert!(polygon.validate(&owner).is_err());

        let nan_rect = Mask::new(
            MaskId::new("rect").unwrap(),
            MaskShape::Rect {
                x: f32::NAN,
                y: 0.0,
                width: 10.0,
                height: 10.0,
                corner_radius: 0.0,
            },
        );
        assert!(nan_rect.validate(&owner).is_err());

        let bad_opacity = Mask {
            opacity: 1.5,
            ..Mask::new(
                MaskId::new("ellipse").unwrap(),
                MaskShape::Ellipse {
                    center: Vec2::ZERO,
                    radii: Vec2::new(10.0, 10.0),
                },
            )
        };
        assert!(bad_opacity.validate(&owner).is_err());
    }

    #[test]
    fn mask_shape_bounds_are_axis_aligned() {
        let ellipse = MaskShape::Ellipse {
            center: Vec2::new(50.0, 25.0),
            radii: Vec2::new(20.0, 10.0),
        };
        assert_eq!(ellipse.bounds().x, 30.0);
        assert_eq!(ellipse.bounds().width, 40.0);
        let polygon = MaskShape::Polygon {
            points: vec![
                Vec2::new(-5.0, 2.0),
                Vec2::new(10.0, -3.0),
                Vec2::new(4.0, 8.0),
            ],
        };
        assert_eq!(polygon.bounds().x, -5.0);
        assert_eq!(polygon.bounds().y, -3.0);
        assert_eq!(polygon.bounds().width, 15.0);
        assert_eq!(polygon.bounds().height, 11.0);
    }
}
