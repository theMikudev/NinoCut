//! Interpolation curves: linear, step/hold, and cubic Bezier easing.

use serde::{Deserialize, Serialize};

use crate::AnimError;

/// Per-segment interpolation applied from one keyframe to the next.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Easing {
    #[default]
    Linear,
    /// Hold the previous keyframe value until the next keyframe is reached.
    Step,
    /// CSS-style `cubic-bezier(x1, y1, x2, y2)` with `x` control points in
    /// the closed range `0..=1`.
    CubicBezier {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
    },
}

impl Easing {
    pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Result<Self, AnimError> {
        let easing = Self::CubicBezier { x1, y1, x2, y2 };
        easing.validate()?;
        Ok(easing)
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        if let Self::CubicBezier { x1, y1, x2, y2 } = self {
            if !x1.is_finite() || !y1.is_finite() || !x2.is_finite() || !y2.is_finite() {
                return Err(AnimError::InvalidEasing {
                    reason: "control points must be finite",
                });
            }
            if !(0.0..=1.0).contains(x1) || !(0.0..=1.0).contains(x2) {
                return Err(AnimError::InvalidEasing {
                    reason: "x control points must be within 0..=1",
                });
            }
        }
        Ok(())
    }

    /// Map a linear segment fraction into the eased fraction.
    ///
    /// `Step` returns zero so the segment holds the earlier keyframe value.
    /// Exact keyframe times are resolved before interpolation, so this does
    /// not hide the next keyframe value.
    #[must_use]
    pub fn progress(&self, linear: f32) -> f32 {
        let t = if linear.is_finite() {
            linear.clamp(0.0, 1.0)
        } else {
            0.0
        };
        match *self {
            Self::Linear => t,
            Self::Step => 0.0,
            Self::CubicBezier { x1, y1, x2, y2 } => {
                if t == 0.0 || t == 1.0 {
                    return t;
                }
                let u = solve_curve(f64::from(x1), f64::from(x2), f64::from(t));
                sample_curve(
                    f64::from(y1),
                    f64::from(y2),
                    u,
                ) as f32
            }
        }
    }
}

/// Cubic Bezier with endpoints at 0 and 1 and the given inner control points.
fn sample_curve(first: f64, second: f64, t: f64) -> f64 {
    let inverse = 1.0 - t;
    3.0 * inverse * inverse * t * first + 3.0 * inverse * t * t * second + t * t * t
}

/// Deterministic fixed-iteration bisection for `x(u) = target`.
fn solve_curve(first: f64, second: f64, target: f64) -> f64 {
    let mut low = 0.0;
    let mut high = 1.0;
    for _ in 0..48 {
        let middle = (low + high) * 0.5;
        if sample_curve(first, second, middle) < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) * 0.5
}

#[cfg(test)]
mod tests {
    use super::Easing;
    use crate::AnimError;

    #[test]
    fn linear_progress_is_identity() {
        assert_eq!(Easing::Linear.progress(0.25), 0.25);
        assert_eq!(Easing::Linear.progress(-1.0), 0.0);
        assert_eq!(Easing::Linear.progress(2.0), 1.0);
    }

    #[test]
    fn step_holds_the_previous_value() {
        assert_eq!(Easing::Step.progress(0.0), 0.0);
        assert_eq!(Easing::Step.progress(0.5), 0.0);
        assert_eq!(Easing::Step.progress(0.999), 0.0);
    }

    #[test]
    fn symmetric_bezier_reaches_half_at_half() {
        let easing = Easing::cubic_bezier(0.42, 0.0, 0.58, 1.0).unwrap();
        let value = easing.progress(0.5);
        assert!((value - 0.5).abs() < 1.0e-6, "got {value}");
    }

    #[test]
    fn identity_bezier_matches_linear() {
        let easing = Easing::cubic_bezier(0.0, 0.0, 1.0, 1.0).unwrap();
        for step in 0..=10 {
            let t = step as f32 / 10.0;
            assert!(
                (easing.progress(t) - t).abs() < 1.0e-5,
                "at {t} got {}",
                easing.progress(t)
            );
        }
    }

    #[test]
    fn invalid_control_points_are_rejected() {
        assert!(matches!(
            Easing::cubic_bezier(-0.1, 0.0, 0.5, 1.0),
            Err(AnimError::InvalidEasing { .. })
        ));
        assert!(Easing::cubic_bezier(f32::NAN, 0.0, 0.5, 1.0).is_err());
        assert!(Easing::cubic_bezier(0.0, 0.0, 1.1, 1.0).is_err());
    }

    #[test]
    fn serde_round_trip_is_tagged() {
        let easing = Easing::cubic_bezier(0.25, 0.1, 0.75, 0.9).unwrap();
        let json = serde_json::to_string(&easing).unwrap();
        assert!(json.contains("cubic_bezier"));
        let back: Easing = serde_json::from_str(&json).unwrap();
        assert_eq!(back, easing);
        assert_eq!(
            serde_json::to_string(&Easing::Linear).unwrap(),
            r#"{"type":"linear"}"#
        );
    }
}