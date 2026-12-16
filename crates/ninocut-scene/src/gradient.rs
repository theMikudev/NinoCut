//! Native gradient paints for node fills and strokes.

use ninocut_core::{Color, NodeId, Vec2};
use serde::{Deserialize, Serialize};

use crate::validate;
use crate::SceneError;

/// Maximum number of color stops in one native gradient.
pub const MAX_GRADIENT_STOPS: usize = 256;

/// Shape of a radial native gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadialShape {
    #[default]
    Circle,
    Ellipse,
}

/// One color stop in a native gradient.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    /// Straight-alpha color in the linear working color space.
    pub color: Color,
    /// Position along the gradient in `0..=1`, or `None` for CSS auto
    /// distribution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f32>,
}

/// Geometry of a native gradient.
///
/// Serialized inline next to `stops` with a `kind` tag, using the same CSS
/// angle and farthest-corner conventions as the HTML gradient implementation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GradientKind {
    /// Linear gradient; `angle_deg` follows CSS (0 = up, 90 = right).
    Linear { angle_deg: f32 },
    /// Radial gradient sized to the farthest content-box corner. `center` is
    /// in node-local pixels relative to the content box top-left.
    Radial {
        #[serde(default)]
        shape: RadialShape,
        center: Vec2,
    },
}

/// A linear or radial gradient paint with multiple color stops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    #[serde(flatten)]
    pub kind: GradientKind,
    /// Stops in source order (2..=256 validated stops).
    pub stops: Vec<GradientStop>,
}

impl Gradient {
    #[must_use]
    pub fn linear(angle_deg: f32, stops: Vec<GradientStop>) -> Self {
        Self {
            kind: GradientKind::Linear { angle_deg },
            stops,
        }
    }

    #[must_use]
    pub fn radial(shape: RadialShape, center: Vec2, stops: Vec<GradientStop>) -> Self {
        Self {
            kind: GradientKind::Radial { shape, center },
            stops,
        }
    }

    pub(crate) fn validate(&self, id: &NodeId, context: &str) -> Result<(), SceneError> {
        match self.kind {
            GradientKind::Linear { angle_deg } => {
                if !angle_deg.is_finite() {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: format!("{context} angle must be finite"),
                    });
                }
            }
            GradientKind::Radial { center, .. } => {
                if !center.x.is_finite() || !center.y.is_finite() {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: format!("{context} center must be finite"),
                    });
                }
            }
        }
        if !(2..=MAX_GRADIENT_STOPS).contains(&self.stops.len()) {
            return Err(SceneError::InvalidNode {
                id: id.clone(),
                reason: format!(
                    "{context} requires 2..={MAX_GRADIENT_STOPS} stops, got {}",
                    self.stops.len()
                ),
            });
        }
        let mut previous_position: Option<f32> = None;
        for stop in &self.stops {
            validate::color(stop.color, "gradient stop")?;
            if let Some(position) = stop.position {
                if !position.is_finite() || !(0.0..=1.0).contains(&position) {
                    return Err(SceneError::InvalidNode {
                        id: id.clone(),
                        reason: format!(
                            "{context} stop position must be finite and within 0..=1, got {position}"
                        ),
                    });
                }
                if let Some(previous) = previous_position {
                    if position < previous {
                        return Err(SceneError::InvalidNode {
                            id: id.clone(),
                            reason: format!("{context} stop positions must be non-decreasing"),
                        });
                    }
                }
                previous_position = Some(position);
            }
        }
        Ok(())
    }
}

/// Gradient stroke paint. The solid `Stroke` type is unchanged for backward
/// compatibility.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeGradient {
    pub width: f32,
    pub gradient: Gradient,
}

impl StrokeGradient {
    pub(crate) fn validate(&self, id: &NodeId) -> Result<(), SceneError> {
        validate::non_negative(self.width, id, "stroke_gradient width")?;
        self.gradient.validate(id, "stroke_gradient")
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, NodeId, Vec2};
    use serde_json::json;

    use super::{Gradient, GradientKind, GradientStop, RadialShape, StrokeGradient};

    fn node_id() -> NodeId {
        NodeId::new("node").unwrap()
    }

    fn red() -> Color {
        Color::new(1.0, 0.0, 0.0, 1.0)
    }

    fn blue() -> Color {
        Color::new(0.0, 0.0, 1.0, 1.0)
    }

    #[test]
    fn gradients_serialize_with_flattened_kind_tag() {
        let gradient = Gradient::linear(
            90.0,
            vec![
                GradientStop {
                    color: red(),
                    position: Some(0.0),
                },
                GradientStop {
                    color: blue(),
                    position: None,
                },
            ],
        );
        let value = serde_json::to_value(&gradient).unwrap();
        assert_eq!(value["kind"], json!("linear"));
        assert_eq!(value["angle_deg"], json!(90.0));
        assert_eq!(value["stops"][1].get("position"), None);
        let back: Gradient = serde_json::from_value(value).unwrap();
        assert_eq!(back, gradient);

        let radial = Gradient::radial(
            RadialShape::Ellipse,
            Vec2::new(10.0, 20.0),
            vec![
                GradientStop {
                    color: red(),
                    position: Some(0.0),
                },
                GradientStop {
                    color: blue(),
                    position: Some(1.0),
                },
            ],
        );
        let value = serde_json::to_value(&radial).unwrap();
        assert_eq!(value["kind"], json!("radial"));
        assert_eq!(value["shape"], json!("ellipse"));
        assert_eq!(value["center"]["x"], json!(10.0));
        let back: Gradient = serde_json::from_value(value).unwrap();
        assert_eq!(back, radial);
    }

    #[test]
    fn gradient_validation_rejects_bad_stops_and_positions() {
        let id = node_id();
        let one_stop = Gradient::linear(
            0.0,
            vec![GradientStop {
                color: red(),
                position: Some(0.0),
            }],
        );
        assert!(one_stop.validate(&id, "fill_gradient").is_err());

        let decreasing = Gradient::linear(
            0.0,
            vec![
                GradientStop {
                    color: red(),
                    position: Some(0.8),
                },
                GradientStop {
                    color: blue(),
                    position: Some(0.2),
                },
            ],
        );
        assert!(decreasing.validate(&id, "fill_gradient").is_err());

        let out_of_range = Gradient::linear(
            0.0,
            vec![
                GradientStop {
                    color: red(),
                    position: Some(-0.1),
                },
                GradientStop {
                    color: blue(),
                    position: Some(1.0),
                },
            ],
        );
        assert!(out_of_range.validate(&id, "fill_gradient").is_err());

        let auto = Gradient::linear(
            0.0,
            vec![
                GradientStop {
                    color: red(),
                    position: None,
                },
                GradientStop {
                    color: blue(),
                    position: None,
                },
            ],
        );
        assert!(auto.validate(&id, "fill_gradient").is_ok());

        let invalid_stroke = StrokeGradient {
            width: -1.0,
            gradient: auto,
        };
        assert!(invalid_stroke.validate(&id).is_err());
    }

    #[test]
    fn gradient_kind_helpers_match_payloads() {
        let linear = Gradient::linear(45.0, Vec::new());
        assert!(matches!(linear.kind, GradientKind::Linear { .. }));
        let radial = Gradient::radial(RadialShape::Circle, Vec2::ZERO, Vec::new());
        assert!(matches!(radial.kind, GradientKind::Radial { .. }));
    }
}
