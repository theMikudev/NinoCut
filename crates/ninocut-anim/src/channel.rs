//! Keyframe channels and exact evaluation.

use std::cmp::Ordering;

use ninocut_core::{FrameIndex, FrameRate, Time};
use serde::{Deserialize, Serialize};

use crate::time_util::{compare, subtract, validate_frame_rate};
use crate::value::interpolate;
use crate::{AnimError, AnimValue, Easing, PropertyPath};

/// One keyframe on a channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    /// Time relative to the start of the owning animation clip.
    pub time: Time,
    pub value: AnimValue,
    /// Easing applied from this keyframe to the next one.
    #[serde(default)]
    pub easing: Easing,
}

impl Keyframe {
    #[must_use]
    pub fn new(time: Time, value: AnimValue) -> Self {
        Self {
            time,
            value,
            easing: Easing::Linear,
        }
    }

    #[must_use]
    pub fn with_easing(time: Time, value: AnimValue, easing: Easing) -> Self {
        Self {
            time,
            value,
            easing,
        }
    }
}

/// A property path plus its ordered keyframes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationChannel {
    pub path: PropertyPath,
    pub keyframes: Vec<Keyframe>,
}

impl AnimationChannel {
    pub fn new(path: PropertyPath, keyframes: Vec<Keyframe>) -> Result<Self, AnimError> {
        let channel = Self { path, keyframes };
        channel.validate()?;
        Ok(channel)
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        self.path.validate()?;
        if self.keyframes.is_empty() {
            return Err(AnimError::EmptyKeyframes {
                path: self.path.clone(),
            });
        }
        let expected = self.path.expected_kind();
        let mut previous: Option<Time> = None;
        for keyframe in &self.keyframes {
            if !keyframe.value.is_finite() {
                return Err(AnimError::NonFiniteValue {
                    path: self.path.clone(),
                });
            }
            let found = keyframe.value.kind();
            if found != expected {
                return Err(AnimError::ValueTypeMismatch {
                    path: self.path.clone(),
                    expected,
                    found,
                });
            }
            if keyframe.time.denominator <= 0 {
                return Err(AnimError::InvalidTime {
                    context: "keyframe time",
                    numerator: keyframe.time.numerator,
                    denominator: keyframe.time.denominator,
                    reason: "denominator must be positive",
                });
            }
            if keyframe.time.numerator < 0 {
                return Err(AnimError::InvalidTime {
                    context: "keyframe time",
                    numerator: keyframe.time.numerator,
                    denominator: keyframe.time.denominator,
                    reason: "keyframe times must not be negative",
                });
            }
            if let Some(previous) = previous {
                match compare(previous, keyframe.time) {
                    Ordering::Less => {}
                    Ordering::Equal => {
                        return Err(AnimError::DuplicateKeyframeTime {
                            path: self.path.clone(),
                            numerator: keyframe.time.numerator,
                            denominator: keyframe.time.denominator,
                        });
                    }
                    Ordering::Greater => {
                        return Err(AnimError::UnsortedKeyframes {
                            path: self.path.clone(),
                        });
                    }
                }
            }
            previous = Some(keyframe.time);
            keyframe.easing.validate()?;
        }
        Ok(())
    }

    /// Evaluate at an exact time using linear keyframe lookup and exact
    /// rational comparisons. Values before/after the keyframe range hold.
    pub fn evaluate_at_time(&self, time: Time) -> Result<AnimValue, AnimError> {
        let first = match self.keyframes.first() {
            Some(keyframe) => keyframe,
            None => {
                return Err(AnimError::EmptyKeyframes {
                    path: self.path.clone(),
                });
            }
        };
        if compare(time, first.time) != Ordering::Greater {
            return Ok(first.value);
        }
        let last = match self.keyframes.last() {
            Some(keyframe) => keyframe,
            None => {
                return Err(AnimError::EmptyKeyframes {
                    path: self.path.clone(),
                });
            }
        };
        if compare(time, last.time) != Ordering::Less {
            return Ok(last.value);
        }

        // First keyframe strictly after `time`; the previous keyframe is the
        // segment start.
        let mut low = 0_usize;
        let mut high = self.keyframes.len();
        while low < high {
            let middle = low + (high - low) / 2;
            let keyframe = &self.keyframes[middle];
            if compare(keyframe.time, time) == Ordering::Greater {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        if low == 0 || low >= self.keyframes.len() {
            return Err(AnimError::UnsortedKeyframes {
                path: self.path.clone(),
            });
        }
        let previous = &self.keyframes[low - 1];
        let next = &self.keyframes[low];

        if compare(previous.time, time) == Ordering::Equal {
            return Ok(previous.value);
        }
        if compare(next.time, time) == Ordering::Equal {
            return Ok(next.value);
        }

        let span = subtract(next.time, previous.time).ok_or_else(|| AnimError::InvalidTime {
            context: "keyframe span",
            numerator: previous.time.numerator,
            denominator: previous.time.denominator,
            reason: "keyframe span is not representable",
        })?;
        let delta = subtract(time, previous.time).ok_or_else(|| AnimError::InvalidTime {
            context: "keyframe delta",
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "keyframe delta is not representable",
        })?;
        if span.denominator <= 0 || delta.denominator <= 0 || span.numerator <= 0 {
            return Err(AnimError::UnsortedKeyframes {
                path: self.path.clone(),
            });
        }
        let linear = (delta.numerator as f64 / delta.denominator as f64)
            / (span.numerator as f64 / span.denominator as f64);
        let eased = previous.easing.progress(linear as f32);

        interpolate(previous.value, next.value, eased).ok_or_else(|| {
            AnimError::ValueTypeMismatch {
                path: self.path.clone(),
                expected: previous.value.kind(),
                found: next.value.kind(),
            }
        })
    }

    pub fn evaluate_at_frame(
        &self,
        frame: FrameIndex,
        rate: FrameRate,
    ) -> Result<AnimValue, AnimError> {
        validate_frame_rate(rate)?;
        self.evaluate_at_time(Time::from_frames(frame, rate))
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{Color, FrameRate, Time, Vec3};
    use serde_json::json;

    use super::{AnimationChannel, Keyframe};
    use crate::{AnimError, AnimValue, Easing, PropertyPath};

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    fn scalar_channel(points: &[(i64, i64, f32, Easing)]) -> AnimationChannel {
        let path = PropertyPath::Opacity;
        let keyframes = points
            .iter()
            .map(|(numerator, denominator, value, easing)| {
                Keyframe::with_easing(
                    time(*numerator, *denominator),
                    AnimValue::scalar(*value),
                    *easing,
                )
            })
            .collect();
        AnimationChannel::new(path, keyframes).unwrap()
    }

    #[test]
    fn linear_evaluation_hits_exact_keyframes() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 2, 10.0, Easing::Linear),
            (1, 1, 4.0, Easing::Linear),
        ]);
        assert_eq!(channel.evaluate_at_time(time(0, 1)).unwrap(), AnimValue::scalar(0.0));
        assert_eq!(channel.evaluate_at_time(time(1, 2)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(channel.evaluate_at_time(time(1, 1)).unwrap(), AnimValue::scalar(4.0));
    }

    #[test]
    fn linear_evaluation_interpolates_exactly_at_half() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (2, 1, 10.0, Easing::Linear),
        ]);
        assert_eq!(channel.evaluate_at_time(time(1, 1)).unwrap(), AnimValue::scalar(5.0));
    }

    #[test]
    fn evaluation_holds_outside_the_keyframe_range() {
        let channel = scalar_channel(&[
            (1, 1, 2.0, Easing::Linear),
            (2, 1, 8.0, Easing::Linear),
        ]);
        assert_eq!(channel.evaluate_at_time(time(0, 1)).unwrap(), AnimValue::scalar(2.0));
        assert_eq!(channel.evaluate_at_time(time(3, 1)).unwrap(), AnimValue::scalar(8.0));
    }

    #[test]
    fn step_easing_holds_the_previous_value() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Step),
            (1, 1, 1.0, Easing::Step),
        ]);
        assert_eq!(channel.evaluate_at_time(time(1, 2)).unwrap(), AnimValue::scalar(0.0));
        assert_eq!(channel.evaluate_at_time(time(1, 1)).unwrap(), AnimValue::scalar(1.0));
    }

    #[test]
    fn cubic_bezier_easing_is_deterministic() {
        let channel = scalar_channel(&[
            (
                0,
                1,
                0.0,
                Easing::cubic_bezier(0.42, 0.0, 0.58, 1.0).unwrap(),
            ),
            (1, 1, 100.0, Easing::Linear),
        ]);
        let first = channel.evaluate_at_time(time(1, 2)).unwrap();
        let second = channel.evaluate_at_time(time(1, 2)).unwrap();
        assert_eq!(first, second);
        match first {
            AnimValue::Scalar { value } => assert!((value - 50.0).abs() < 0.001),
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn evaluation_is_frame_accurate_at_ntsc_rates() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 1.0, Easing::Linear),
        ]);
        let rate = FrameRate::new(30000, 1001).unwrap();
        // 15 frames at 30000/1001 is exactly 0.5005 seconds.
        let at_half = channel.evaluate_at_frame(15, rate).unwrap();
        match at_half {
            AnimValue::Scalar { value } => {
                assert!((value - 0.5005).abs() < 1.0e-6, "got {value}");
            }
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn vector_and_color_channels_work() {
        let position = AnimationChannel::new(
            PropertyPath::Position,
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec3(Vec3::ZERO)),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::vec3(Vec3::new(10.0, -10.0, 4.0)),
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            position.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::vec3(Vec3::new(5.0, -5.0, 2.0))
        );

        let fill = AnimationChannel::new(
            PropertyPath::FillColor,
            vec![
                Keyframe::new(
                    time(0, 1),
                    AnimValue::color(Color::new(0.0, 0.0, 0.0, 1.0)),
                ),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::color(Color::new(1.0, 1.0, 1.0, 1.0)),
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            fill.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::color(Color::new(0.5, 0.5, 0.5, 1.0))
        );
    }

    #[test]
    fn visibility_is_a_step_channel() {
        let visible = AnimationChannel::new(
            PropertyPath::Visible,
            vec![
                Keyframe::new(time(0, 1), AnimValue::boolean(true)),
                Keyframe::new(time(1, 1), AnimValue::boolean(false)),
            ],
        )
        .unwrap();
        assert_eq!(
            visible.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::boolean(true)
        );
        assert_eq!(
            visible.evaluate_at_time(time(1, 1)).unwrap(),
            AnimValue::boolean(false)
        );
    }

    #[test]
    fn invalid_channels_are_rejected() {
        let path = PropertyPath::Opacity;
        assert!(matches!(
            AnimationChannel::new(path.clone(), vec![]),
            Err(AnimError::EmptyKeyframes { .. })
        ));
        assert!(matches!(
            AnimationChannel::new(
                path.clone(),
                vec![
                    Keyframe::new(time(1, 1), AnimValue::scalar(0.0)),
                    Keyframe::new(time(1, 1), AnimValue::scalar(1.0)),
                ],
            ),
            Err(AnimError::DuplicateKeyframeTime { .. })
        ));
        assert!(matches!(
            AnimationChannel::new(
                path.clone(),
                vec![
                    Keyframe::new(time(2, 1), AnimValue::scalar(0.0)),
                    Keyframe::new(time(1, 1), AnimValue::scalar(1.0)),
                ],
            ),
            Err(AnimError::UnsortedKeyframes { .. })
        ));
        assert!(matches!(
            AnimationChannel::new(
                path,
                vec![Keyframe::new(time(0, 1), AnimValue::boolean(true))],
            ),
            Err(AnimError::ValueTypeMismatch { .. })
        ));
    }

    #[test]
    fn generic_and_transform_channels_evaluate() {
        let generic_scalar = AnimationChannel::new(
            PropertyPath::GenericScalar("glow".to_owned()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::scalar(0.0)),
                Keyframe::new(time(1, 1), AnimValue::scalar(8.0)),
            ],
        )
        .unwrap();
        assert_eq!(
            generic_scalar.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::scalar(4.0)
        );

        let generic_color = AnimationChannel::new(
            PropertyPath::GenericColor("rim".to_owned()),
            vec![
                Keyframe::new(
                    time(0, 1),
                    AnimValue::color(Color::new(0.0, 0.0, 0.0, 1.0)),
                ),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::color(Color::new(1.0, 1.0, 1.0, 1.0)),
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            generic_color.evaluate_at_time(time(1, 4)).unwrap(),
            AnimValue::color(Color::new(0.25, 0.25, 0.25, 1.0))
        );

        let transform = AnimationChannel::new(
            PropertyPath::GenericTransform("rig".to_owned()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::transform(ninocut_core::Transform::identity())),
                Keyframe::new(
                    time(2, 1),
                    AnimValue::transform(ninocut_core::Transform::translation(10.0, 0.0, 0.0)),
                ),
            ],
        )
        .unwrap();
        match transform.evaluate_at_time(time(1, 1)).unwrap() {
            AnimValue::Transform { value } => {
                assert_eq!(value.position, Vec3::new(5.0, 0.0, 0.0));
            }
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn channel_serialization_round_trips() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 1.0, Easing::Step),
        ]);
        let json = serde_json::to_value(&channel).unwrap();
        assert_eq!(json["path"]["channel"], json!("opacity"));
        let back: AnimationChannel = serde_json::from_value(json).unwrap();
        assert_eq!(back, channel);
    }
}