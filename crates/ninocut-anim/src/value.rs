//! Typed keyframe values and interpolation.

use std::fmt;

use ninocut_core::{Color, Transform, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

/// The value stored by a keyframe.
///
/// Every variant is `Copy` so evaluation never allocates or mutates keyframes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnimValue {
    Scalar { value: f32 },
    Bool { value: bool },
    Color { value: Color },
    Vec2 { value: Vec2 },
    Vec3 { value: Vec3 },
    Vec4 { value: Vec4 },
    Transform { value: Transform },
}

impl AnimValue {
    #[must_use]
    pub const fn scalar(value: f32) -> Self {
        Self::Scalar { value }
    }

    #[must_use]
    pub const fn boolean(value: bool) -> Self {
        Self::Bool { value }
    }

    #[must_use]
    pub const fn color(value: Color) -> Self {
        Self::Color { value }
    }

    #[must_use]
    pub const fn vec2(value: Vec2) -> Self {
        Self::Vec2 { value }
    }

    #[must_use]
    pub const fn vec3(value: Vec3) -> Self {
        Self::Vec3 { value }
    }

    #[must_use]
    pub const fn vec4(value: Vec4) -> Self {
        Self::Vec4 { value }
    }

    #[must_use]
    pub const fn transform(value: Transform) -> Self {
        Self::Transform { value }
    }

    #[must_use]
    pub const fn kind(self) -> ValueKind {
        match self {
            Self::Scalar { .. } => ValueKind::Scalar,
            Self::Bool { .. } => ValueKind::Bool,
            Self::Color { .. } => ValueKind::Color,
            Self::Vec2 { .. } => ValueKind::Vec2,
            Self::Vec3 { .. } => ValueKind::Vec3,
            Self::Vec4 { .. } => ValueKind::Vec4,
            Self::Transform { .. } => ValueKind::Transform,
        }
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        match self {
            Self::Scalar { value } => value.is_finite(),
            Self::Bool { .. } => true,
            Self::Color { value } => {
                value.r.is_finite()
                    && value.g.is_finite()
                    && value.b.is_finite()
                    && value.a.is_finite()
            }
            Self::Vec2 { value } => value.x.is_finite() && value.y.is_finite(),
            Self::Vec3 { value } => {
                value.x.is_finite() && value.y.is_finite() && value.z.is_finite()
            }
            Self::Vec4 { value } => {
                value.x.is_finite()
                    && value.y.is_finite()
                    && value.z.is_finite()
                    && value.w.is_finite()
            }
            Self::Transform { value } => {
                let position = value.position;
                let rotation = value.rotation;
                let scale = value.scale;
                let anchor = value.anchor;
                position.x.is_finite()
                    && position.y.is_finite()
                    && position.z.is_finite()
                    && rotation.x.is_finite()
                    && rotation.y.is_finite()
                    && rotation.z.is_finite()
                    && scale.x.is_finite()
                    && scale.y.is_finite()
                    && scale.z.is_finite()
                    && anchor.x.is_finite()
                    && anchor.y.is_finite()
            }
        }
    }
}

impl fmt::Display for AnimValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scalar { value } => write!(formatter, "{value}"),
            Self::Bool { value } => write!(formatter, "{value}"),
            Self::Color { value } => write!(
                formatter,
                "color({}, {}, {}, {})",
                value.r, value.g, value.b, value.a
            ),
            Self::Vec2 { value } => write!(formatter, "({}, {})", value.x, value.y),
            Self::Vec3 { value } => {
                write!(formatter, "({}, {}, {})", value.x, value.y, value.z)
            }
            Self::Vec4 { value } => write!(
                formatter,
                "({}, {}, {}, {})",
                value.x, value.y, value.z, value.w
            ),
            Self::Transform { value } => write!(
                formatter,
                "transform({}, {}, {})",
                value.position.x, value.position.y, value.rotation.z
            ),
        }
    }
}

/// The type tag of an [`AnimValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    Scalar,
    Bool,
    Color,
    Vec2,
    Vec3,
    Vec4,
    Transform,
}

impl fmt::Display for ValueKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Scalar => "scalar",
            Self::Bool => "boolean",
            Self::Color => "color",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
            Self::Transform => "transform",
        };
        formatter.write_str(name)
    }
}

pub(crate) fn interpolate(start: AnimValue, end: AnimValue, t: f32) -> Option<AnimValue> {
    // Easing may deliberately overshoot (for example a back-out curve), so the
    // eased fraction is not clamped here. Non-finite input falls back to the
    // segment start.
    let t = if t.is_finite() { t } else { 0.0 };
    match (start, end) {
        (AnimValue::Scalar { value: a }, AnimValue::Scalar { value: b }) => {
            Some(AnimValue::scalar(lerp(a, b, t)))
        }
        // Boolean and visibility values hold the earlier keyframe.
        (AnimValue::Bool { value }, AnimValue::Bool { .. }) => Some(AnimValue::boolean(value)),
        (AnimValue::Color { value: a }, AnimValue::Color { value: b }) => {
            Some(AnimValue::color(Color {
                r: lerp(a.r, b.r, t),
                g: lerp(a.g, b.g, t),
                b: lerp(a.b, b.b, t),
                a: lerp(a.a, b.a, t),
            }))
        }
        (AnimValue::Vec2 { value: a }, AnimValue::Vec2 { value: b }) => Some(AnimValue::vec2(
            Vec2::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t)),
        )),
        (AnimValue::Vec3 { value: a }, AnimValue::Vec3 { value: b }) => Some(AnimValue::vec3(
            Vec3::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.z, b.z, t)),
        )),
        (AnimValue::Vec4 { value: a }, AnimValue::Vec4 { value: b }) => Some(AnimValue::vec4(
            Vec4::new(
                lerp(a.x, b.x, t),
                lerp(a.y, b.y, t),
                lerp(a.z, b.z, t),
                lerp(a.w, b.w, t),
            ),
        )),
        (AnimValue::Transform { value: a }, AnimValue::Transform { value: b }) => {
            Some(AnimValue::transform(Transform {
                position: Vec3::new(
                    lerp(a.position.x, b.position.x, t),
                    lerp(a.position.y, b.position.y, t),
                    lerp(a.position.z, b.position.z, t),
                ),
                rotation: Vec3::new(
                    lerp(a.rotation.x, b.rotation.x, t),
                    lerp(a.rotation.y, b.rotation.y, t),
                    lerp(a.rotation.z, b.rotation.z, t),
                ),
                scale: Vec3::new(
                    lerp(a.scale.x, b.scale.x, t),
                    lerp(a.scale.y, b.scale.y, t),
                    lerp(a.scale.z, b.scale.z, t),
                ),
                anchor: Vec2::new(
                    lerp(a.anchor.x, b.anchor.x, t),
                    lerp(a.anchor.y, b.anchor.y, t),
                ),
            }))
        }
        _ => None,
    }
}

fn lerp(start: f32, end: f32, t: f32) -> f32 {
    start + (end - start) * t
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, Transform, Vec3, Vec4};

    use super::{interpolate, AnimValue, ValueKind};

    #[test]
    fn kinds_are_stable() {
        assert_eq!(AnimValue::scalar(1.0).kind(), ValueKind::Scalar);
        assert_eq!(AnimValue::boolean(true).kind(), ValueKind::Bool);
        assert_eq!(
            AnimValue::color(Color::WHITE).kind(),
            ValueKind::Color
        );
        assert_eq!(
            AnimValue::vec4(Vec4::new(1.0, 2.0, 3.0, 4.0)).kind(),
            ValueKind::Vec4
        );
        assert_eq!(
            AnimValue::transform(Transform::identity()).kind(),
            ValueKind::Transform
        );
    }

    #[test]
    fn scalar_and_vectors_interpolate_linearly() {
        let half = interpolate(AnimValue::scalar(0.0), AnimValue::scalar(10.0), 0.5).unwrap();
        assert_eq!(half, AnimValue::scalar(5.0));

        let vector = interpolate(
            AnimValue::vec3(Vec3::ZERO),
            AnimValue::vec3(Vec3::new(10.0, 20.0, -10.0)),
            0.25,
        )
        .unwrap();
        assert_eq!(
            vector,
            AnimValue::vec3(Vec3::new(2.5, 5.0, -2.5))
        );

        let vec4 = interpolate(
            AnimValue::vec4(Vec4::new(0.0, 0.0, 0.0, 0.0)),
            AnimValue::vec4(Vec4::new(10.0, -4.0, 8.0, 2.0)),
            0.25,
        )
        .unwrap();
        assert_eq!(
            vec4,
            AnimValue::vec4(Vec4::new(2.5, -1.0, 2.0, 0.5))
        );
    }

    #[test]
    fn booleans_hold_the_earlier_value() {
        let value = interpolate(AnimValue::boolean(true), AnimValue::boolean(false), 0.9).unwrap();
        assert_eq!(value, AnimValue::boolean(true));
    }

    #[test]
    fn colors_and_transforms_interpolate() {
        let color = interpolate(
            AnimValue::color(Color::new(0.0, 0.0, 0.0, 1.0)),
            AnimValue::color(Color::new(1.0, 0.5, 0.0, 0.0)),
            0.5,
        )
        .unwrap();
        assert_eq!(color, AnimValue::color(Color::new(0.5, 0.25, 0.0, 0.5)));

        let transform = interpolate(
            AnimValue::transform(Transform::identity()),
            AnimValue::transform(Transform::translation(10.0, -4.0, 0.0)),
            0.25,
        )
        .unwrap();
        match transform {
            AnimValue::Transform { value } => {
                assert_eq!(value.position, Vec3::new(2.5, -1.0, 0.0));
            }
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn mismatched_kinds_do_not_interpolate() {
        assert!(interpolate(AnimValue::scalar(1.0), AnimValue::boolean(true), 0.5).is_none());
    }

    #[test]
    fn non_finite_values_are_rejected() {
        assert!(!AnimValue::scalar(f32::NAN).is_finite());
        assert!(AnimValue::vec4(Vec4::new(0.0, 1.0, 2.0, 3.0)).is_finite());
        assert!(!AnimValue::vec4(Vec4::new(0.0, 1.0, 2.0, f32::INFINITY)).is_finite());
        assert!(!AnimValue::vec4(Vec4::new(f32::NAN, 1.0, 2.0, 3.0)).is_finite());
        assert!(AnimValue::transform(Transform::identity()).is_finite());
    }

    #[test]
    fn vec4_values_display_and_serialize() {
        let value = AnimValue::vec4(Vec4::new(0.25, 0.5, 0.75, 1.0));
        assert_eq!(value.to_string(), "(0.25, 0.5, 0.75, 1)");
        let json = serde_json::to_value(value).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "vec4",
                "value": {"x": 0.25, "y": 0.5, "z": 0.75, "w": 1.0}
            })
        );
        let back: AnimValue = serde_json::from_value(json).unwrap();
        assert_eq!(back, value);
    }
}