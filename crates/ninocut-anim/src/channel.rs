//! Keyframe channels and exact evaluation.

use std::cmp::Ordering;

use ninocut_core::{FrameIndex, FrameRate, Time};
use serde::{Deserialize, Serialize};

use crate::time_util::{compare, split_by_span, subtract, validate_frame_rate};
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

/// How a channel repeats or reflects its keyframe span after the last keyframe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelModifierKind {
    Loop,
    PingPong,
}

/// One traversal modifier attached to a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelModifier {
    #[serde(rename = "type")]
    pub kind: ChannelModifierKind,
    /// Total traversals including the initial forward traversal; absent
    /// repeats for the whole clip time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
}

impl ChannelModifier {
    #[must_use]
    pub const fn new(kind: ChannelModifierKind, count: Option<u32>) -> Self {
        Self { kind, count }
    }

    #[must_use]
    pub const fn looped(count: Option<u32>) -> Self {
        Self::new(ChannelModifierKind::Loop, count)
    }

    #[must_use]
    pub const fn ping_pong(count: Option<u32>) -> Self {
        Self::new(ChannelModifierKind::PingPong, count)
    }
}

/// A property path plus its ordered keyframes and optional traversal modifier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationChannel {
    pub path: PropertyPath,
    pub keyframes: Vec<Keyframe>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<ChannelModifier>,
}

impl AnimationChannel {
    pub fn new(path: PropertyPath, keyframes: Vec<Keyframe>) -> Result<Self, AnimError> {
        let channel = Self {
            path,
            keyframes,
            modifiers: Vec::new(),
        };
        channel.validate()?;
        Ok(channel)
    }

    pub fn with_modifiers(mut self, modifiers: Vec<ChannelModifier>) -> Result<Self, AnimError> {
        self.modifiers = modifiers;
        self.validate()?;
        Ok(self)
    }

    fn validate_modifiers(&self) -> Result<(), AnimError> {
        if self.modifiers.len() > 1 {
            return Err(AnimError::InvalidChannelModifier {
                path: self.path.clone(),
                reason: "at most one modifier is allowed per channel",
            });
        }
        for modifier in &self.modifiers {
            if modifier.count == Some(0) {
                return Err(AnimError::InvalidChannelModifier {
                    path: self.path.clone(),
                    reason: "modifier count must be at least 1",
                });
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        self.path.validate()?;
        self.validate_modifiers()?;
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
    /// rational comparisons. Values before the first keyframe hold the first
    /// value. After the last keyframe, an optional channel modifier wraps
    /// (loop) or reflects (ping-pong) the exact keyframe span.
    pub fn evaluate_at_time(&self, time: Time) -> Result<AnimValue, AnimError> {
        self.validate_modifiers()?;
        let first = match self.keyframes.first() {
            Some(keyframe) => keyframe,
            None => {
                return Err(AnimError::EmptyKeyframes {
                    path: self.path.clone(),
                });
            }
        };
        let last = match self.keyframes.last() {
            Some(keyframe) => keyframe,
            None => {
                return Err(AnimError::EmptyKeyframes {
                    path: self.path.clone(),
                });
            }
        };
        if compare(time, last.time) != Ordering::Greater {
            return self.evaluate_normal(time);
        }
        if self.modifiers.is_empty() {
            return Ok(last.value);
        }
        let modifier = match self.modifiers.first() {
            Some(modifier) => modifier,
            None => return Ok(last.value),
        };
        let span = subtract(last.time, first.time).ok_or_else(|| AnimError::InvalidTime {
            context: "keyframe span",
            numerator: first.time.numerator,
            denominator: first.time.denominator,
            reason: "keyframe span is not representable",
        })?;
        if span.numerator <= 0 || span.denominator <= 0 {
            return Ok(last.value);
        }
        let elapsed = subtract(time, last.time).ok_or_else(|| AnimError::InvalidTime {
            context: "modifier elapsed time",
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "elapsed time is not representable",
        })?;
        if elapsed.numerator <= 0 {
            return Ok(last.value);
        }
        let (cycles, remainder) = split_by_span(elapsed, span).ok_or_else(|| AnimError::InvalidTime {
            context: "modifier elapsed time",
            numerator: elapsed.numerator,
            denominator: elapsed.denominator,
            reason: "modifier phase is not representable",
        })?;
        let mapped = match modifier.kind {
            ChannelModifierKind::Loop => {
                if let Some(total) = modifier.count {
                    let limit = i128::from(total.saturating_sub(1));
                    if cycles >= limit {
                        return Ok(last.value);
                    }
                }
                if remainder.numerator == 0 {
                    last.time
                } else {
                    first.time.checked_add(remainder).ok_or_else(|| AnimError::InvalidTime {
                        context: "modifier loop time",
                        numerator: first.time.numerator,
                        denominator: first.time.denominator,
                        reason: "looped time is not representable",
                    })?
                }
            }
            ChannelModifierKind::PingPong => {
                if let Some(total) = modifier.count {
                    let limit = i128::from(total.saturating_sub(1));
                    if cycles > limit || (cycles == limit && remainder.numerator > 0) {
                        let endpoint = if total % 2 == 0 {
                            first.time
                        } else {
                            last.time
                        };
                        return self.evaluate_normal(endpoint);
                    }
                }
                if cycles % 2 == 0 {
                    if remainder.numerator == 0 {
                        last.time
                    } else {
                        last.time.checked_sub(remainder).ok_or_else(|| AnimError::InvalidTime {
                            context: "modifier ping-pong time",
                            numerator: last.time.numerator,
                            denominator: last.time.denominator,
                            reason: "reflected time is not representable",
                        })?
                    }
                } else {
                    first.time.checked_add(remainder).ok_or_else(|| AnimError::InvalidTime {
                        context: "modifier ping-pong time",
                        numerator: first.time.numerator,
                        denominator: first.time.denominator,
                        reason: "reflected time is not representable",
                    })?
                }
            }
        };
        self.evaluate_normal(mapped)
    }

    fn evaluate_normal(&self, time: Time) -> Result<AnimValue, AnimError> {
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
    use ninocut_core::{Color, FrameRate, Time, Vec3, Vec4};
    use serde_json::json;

    use super::{AnimationChannel, ChannelModifier, ChannelModifierKind, Keyframe};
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

        let quad = AnimationChannel::new(
            PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec4(Vec4::ZERO)),
                Keyframe::new(
                    time(1, 1),
                    AnimValue::vec4(Vec4::new(10.0, -10.0, 4.0, 2.0)),
                ),
            ],
        )
        .unwrap();
        assert_eq!(
            quad.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::vec4(Vec4::new(5.0, -5.0, 2.0, 1.0))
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
        assert!(matches!(
            AnimationChannel::new(
                PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
                vec![Keyframe::new(
                    time(0, 1),
                    AnimValue::vec4(Vec4::new(0.0, 0.0, f32::NAN, 0.0)),
                )],
            ),
            Err(AnimError::NonFiniteValue { .. })
        ));
        assert!(matches!(
            AnimationChannel::new(
                PropertyPath::GenericVec4("plugin_effect.0.quad".to_owned()),
                vec![Keyframe::new(time(0, 1), AnimValue::vec3(Vec3::ZERO))],
            ),
            Err(AnimError::ValueTypeMismatch {
                expected: crate::ValueKind::Vec4,
                found: crate::ValueKind::Vec3,
                ..
            })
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
    fn loop_modifier_repeats_span_with_exact_boundaries() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (2, 1, 10.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::looped(None)])
        .unwrap();
        assert_eq!(channel.evaluate_at_time(time(0, 1)).unwrap(), AnimValue::scalar(0.0));
        assert_eq!(channel.evaluate_at_time(time(1, 1)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(channel.evaluate_at_time(time(2, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(channel.evaluate_at_time(time(3, 1)).unwrap(), AnimValue::scalar(5.0));
        // Exact traversal boundaries land on the last value.
        assert_eq!(channel.evaluate_at_time(time(4, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(channel.evaluate_at_time(time(5, 1)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(channel.evaluate_at_time(time(6, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(channel.evaluate_at_time(time(7, 2)).unwrap(), AnimValue::scalar(7.5));
        assert_eq!(channel.evaluate_at_time(time(9, 2)).unwrap(), AnimValue::scalar(2.5));
    }

    #[test]
    fn loop_modifier_finite_count_holds_last_after_traversals() {
        let base = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 10.0, Easing::Linear),
        ]);
        let two = base
            .clone()
            .with_modifiers(vec![ChannelModifier::looped(Some(2))])
            .unwrap();
        assert_eq!(two.evaluate_at_time(time(1, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(two.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(two.evaluate_at_time(time(2, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(two.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(10.0));

        let one = base
            .clone()
            .with_modifiers(vec![ChannelModifier::looped(Some(1))])
            .unwrap();
        assert_eq!(one.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(10.0));

        let three = base
            .with_modifiers(vec![ChannelModifier::looped(Some(3))])
            .unwrap();
        assert_eq!(three.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(three.evaluate_at_time(time(3, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(three.evaluate_at_time(time(7, 2)).unwrap(), AnimValue::scalar(10.0));
    }

    #[test]
    fn modifiers_hold_before_first_and_handle_single_keyframe() {
        let channel = scalar_channel(&[
            (1, 1, 2.0, Easing::Linear),
            (2, 1, 8.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::looped(None)])
        .unwrap();
        assert_eq!(channel.evaluate_at_time(time(0, 1)).unwrap(), AnimValue::scalar(2.0));
        assert_eq!(channel.evaluate_at_time(time(1, 2)).unwrap(), AnimValue::scalar(2.0));
        assert_eq!(channel.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(channel.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(channel.evaluate_at_time(time(3, 1)).unwrap(), AnimValue::scalar(8.0));

        for modifier in [
            ChannelModifier::looped(None),
            ChannelModifier::ping_pong(Some(4)),
        ] {
            let single = scalar_channel(&[(0, 1, 5.0, Easing::Linear)])
                .with_modifiers(vec![modifier])
                .unwrap();
            assert_eq!(single.evaluate_at_time(time(10, 1)).unwrap(), AnimValue::scalar(5.0));
        }
    }

    #[test]
    fn ping_pong_modifier_reflects_exactly() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (2, 1, 10.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::ping_pong(None)])
        .unwrap();
        for (numerator, expected) in [
            (0, 0.0),
            (1, 5.0),
            (2, 10.0),
            (3, 5.0),
            (4, 0.0),
            (5, 5.0),
            (6, 10.0),
            (7, 5.0),
            (8, 0.0),
        ] {
            assert_eq!(
                channel.evaluate_at_time(time(numerator, 1)).unwrap(),
                AnimValue::scalar(expected),
                "at {numerator}/1"
            );
        }
        assert_eq!(channel.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(7.5));
        assert_eq!(channel.evaluate_at_time(time(7, 2)).unwrap(), AnimValue::scalar(2.5));
        assert_eq!(channel.evaluate_at_time(time(9, 2)).unwrap(), AnimValue::scalar(2.5));
    }

    #[test]
    fn ping_pong_finite_count_holds_traversal_endpoint() {
        let base = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 10.0, Easing::Linear),
        ]);
        let two = base
            .clone()
            .with_modifiers(vec![ChannelModifier::ping_pong(Some(2))])
            .unwrap();
        assert_eq!(two.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(two.evaluate_at_time(time(2, 1)).unwrap(), AnimValue::scalar(0.0));
        assert_eq!(two.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(0.0));

        let three = base
            .clone()
            .with_modifiers(vec![ChannelModifier::ping_pong(Some(3))])
            .unwrap();
        assert_eq!(three.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(three.evaluate_at_time(time(5, 2)).unwrap(), AnimValue::scalar(5.0));
        assert_eq!(three.evaluate_at_time(time(3, 1)).unwrap(), AnimValue::scalar(10.0));
        assert_eq!(three.evaluate_at_time(time(7, 2)).unwrap(), AnimValue::scalar(10.0));

        let one = base
            .with_modifiers(vec![ChannelModifier::ping_pong(Some(1))])
            .unwrap();
        assert_eq!(one.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(10.0));
    }

    #[test]
    fn modifiers_work_with_colors_vectors_and_step_and_curve_easing() {
        let color = AnimationChannel::new(
            PropertyPath::StyleColor,
            vec![
                Keyframe::new(time(0, 1), AnimValue::color(Color::new(0.0, 0.0, 0.0, 1.0))),
                Keyframe::new(time(1, 1), AnimValue::color(Color::new(1.0, 1.0, 1.0, 1.0))),
            ],
        )
        .unwrap()
        .with_modifiers(vec![ChannelModifier::ping_pong(None)])
        .unwrap();
        assert_eq!(
            color.evaluate_at_time(time(1, 2)).unwrap(),
            AnimValue::color(Color::new(0.5, 0.5, 0.5, 1.0))
        );
        assert_eq!(
            color.evaluate_at_time(time(3, 2)).unwrap(),
            AnimValue::color(Color::new(0.5, 0.5, 0.5, 1.0))
        );

        let size = AnimationChannel::new(
            PropertyPath::Size,
            vec![
                Keyframe::new(time(0, 1), AnimValue::vec2(ninocut_core::Vec2::new(0.0, 10.0))),
                Keyframe::new(time(1, 1), AnimValue::vec2(ninocut_core::Vec2::new(20.0, 0.0))),
            ],
        )
        .unwrap()
        .with_modifiers(vec![ChannelModifier::looped(Some(2))])
        .unwrap();
        assert_eq!(
            size.evaluate_at_time(time(3, 2)).unwrap(),
            AnimValue::vec2(ninocut_core::Vec2::new(10.0, 5.0))
        );

        let step = scalar_channel(&[
            (0, 1, 0.0, Easing::Step),
            (1, 1, 10.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::looped(None)])
        .unwrap();
        assert_eq!(step.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::scalar(0.0));
        assert_eq!(step.evaluate_at_time(time(2, 1)).unwrap(), AnimValue::scalar(10.0));

        let hold = AnimationChannel::new(
            PropertyPath::Visible,
            vec![
                Keyframe::with_easing(time(0, 1), AnimValue::boolean(true), Easing::Step),
                Keyframe::new(time(1, 1), AnimValue::boolean(false)),
            ],
        )
        .unwrap()
        .with_modifiers(vec![ChannelModifier::looped(Some(2))])
        .unwrap();
        assert_eq!(hold.evaluate_at_time(time(3, 2)).unwrap(), AnimValue::boolean(true));
        assert_eq!(hold.evaluate_at_time(time(2, 1)).unwrap(), AnimValue::boolean(false));

        let curve = scalar_channel(&[
            (0, 1, 0.0, Easing::parse_name("back-out").unwrap()),
            (1, 1, 100.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::looped(None)])
        .unwrap();
        let first = curve.evaluate_at_time(time(3, 4)).unwrap();
        let wrapped = curve.evaluate_at_time(time(7, 4)).unwrap();
        assert_eq!(first, wrapped);
        match first {
            AnimValue::Scalar { value } => assert!(value > 100.0, "expected overshoot, got {value}"),
            other => panic!("unexpected value {other:?}"),
        }
    }

    #[test]
    fn modifier_serde_round_trip_and_defaults() {
        let channel = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 1.0, Easing::Linear),
        ])
        .with_modifiers(vec![ChannelModifier::new(
            ChannelModifierKind::Loop,
            Some(3),
        )])
        .unwrap();
        let json = serde_json::to_value(&channel).unwrap();
        assert_eq!(
            json["modifiers"],
            json!([{"type": "loop", "count": 3}])
        );
        let back: AnimationChannel = serde_json::from_value(json).unwrap();
        assert_eq!(back, channel);

        let plain = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 1.0, Easing::Linear),
        ]);
        let value = serde_json::to_value(&plain).unwrap();
        assert!(value.get("modifiers").is_none());
        let back: AnimationChannel = serde_json::from_value(value).unwrap();
        assert_eq!(back, plain);
        assert!(back.modifiers.is_empty());

        let infinite: ChannelModifier =
            serde_json::from_value(json!({"type": "ping_pong"})).unwrap();
        assert_eq!(infinite, ChannelModifier::ping_pong(None));
        assert_eq!(
            serde_json::to_value(infinite).unwrap(),
            json!({"type": "ping_pong"})
        );
        assert!(serde_json::from_value::<ChannelModifier>(json!({"type": "bounce"})).is_err());
        assert!(
            serde_json::from_value::<ChannelModifier>(json!({"type": "loop", "extra": 1}))
                .is_err()
        );
    }

    #[test]
    fn invalid_modifiers_are_rejected() {
        let base = scalar_channel(&[
            (0, 1, 0.0, Easing::Linear),
            (1, 1, 1.0, Easing::Linear),
        ]);
        let error = base
            .clone()
            .with_modifiers(vec![
                ChannelModifier::looped(None),
                ChannelModifier::ping_pong(None),
            ])
            .unwrap_err();
        assert!(matches!(error, AnimError::InvalidChannelModifier { .. }));
        assert_eq!(error.code(), "invalid_channel_modifier");

        let error = base
            .clone()
            .with_modifiers(vec![ChannelModifier::looped(Some(0))])
            .unwrap_err();
        assert!(matches!(error, AnimError::InvalidChannelModifier { .. }));

        let error = base
            .clone()
            .with_modifiers(vec![ChannelModifier::ping_pong(Some(0))])
            .unwrap_err();
        assert!(matches!(error, AnimError::InvalidChannelModifier { .. }));

        let invalid = AnimationChannel {
            path: PropertyPath::Opacity,
            keyframes: base.keyframes.clone(),
            modifiers: vec![
                ChannelModifier::looped(None),
                ChannelModifier::looped(None),
            ],
        };
        assert!(invalid.evaluate_at_time(time(0, 1)).is_err());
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