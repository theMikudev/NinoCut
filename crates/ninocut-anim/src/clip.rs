//! Animation clips and frame/time sampling.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use ninocut_core::{FrameIndex, FrameRate, Time};
use serde::{Deserialize, Serialize};

use crate::time_util::{
    compare, subtract, validate_frame_rate, validate_non_negative, validate_positive,
};
use crate::{AnimError, AnimationChannel, ClipId, PropertyPath, TimeRange};

/// A named set of animation channels with a placement on a timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimationClip {
    pub id: ClipId,
    pub name: String,
    /// Timeline time at which the clip starts.
    #[serde(default = "crate::time_util::zero_time")]
    pub start: Time,
    /// Length of the clip. Must be greater than zero.
    pub duration: Time,
    #[serde(default)]
    pub channels: Vec<AnimationChannel>,
}

impl AnimationClip {
    pub fn new(
        id: ClipId,
        name: impl Into<String>,
        duration: Time,
    ) -> Result<Self, AnimError> {
        let clip = Self {
            id,
            name: name.into(),
            start: Time::ZERO,
            duration,
            channels: Vec::new(),
        };
        clip.validate()?;
        Ok(clip)
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        self.id.validate()?;
        validate_non_negative(self.start, "animation clip start")?;
        validate_positive(self.duration, "animation clip duration")?;
        let mut seen = BTreeSet::new();
        for channel in &self.channels {
            if !seen.insert(channel.path.clone()) {
                return Err(AnimError::DuplicateChannel {
                    path: channel.path.clone(),
                });
            }
            channel.validate()?;
            for keyframe in &channel.keyframes {
                if compare(keyframe.time, self.duration) == Ordering::Greater {
                    return Err(AnimError::KeyframeOutOfRange {
                        path: channel.path.clone(),
                        keyframe_time: keyframe.time,
                        clip_duration: self.duration,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn add_channel(&mut self, channel: AnimationChannel) -> Result<(), AnimError> {
        channel.validate()?;
        if self.channels.iter().any(|existing| existing.path == channel.path) {
            return Err(AnimError::DuplicateChannel {
                path: channel.path,
            });
        }
        if let Some(keyframe) = channel
            .keyframes
            .iter()
            .find(|keyframe| compare(keyframe.time, self.duration) == Ordering::Greater)
        {
            return Err(AnimError::KeyframeOutOfRange {
                path: channel.path.clone(),
                keyframe_time: keyframe.time,
                clip_duration: self.duration,
            });
        }
        self.channels.push(channel);
        Ok(())
    }

    #[must_use]
    pub fn channel(&self, path: &PropertyPath) -> Option<&AnimationChannel> {
        self.channels.iter().find(|channel| &channel.path == path)
    }

    pub fn end(&self) -> Result<Time, AnimError> {
        self.start.checked_add(self.duration).ok_or(AnimError::InvalidTime {
            context: "animation clip end",
            numerator: self.start.numerator,
            denominator: self.start.denominator,
            reason: "clip end overflows",
        })
    }

    pub fn time_range(&self) -> Result<TimeRange, AnimError> {
        TimeRange::new(self.start, self.duration)
    }

    /// Convert a timeline time into clip-local time, or `None` when outside
    /// the inclusive clip range `[start, end]`.
    pub fn local_time(&self, time: Time) -> Result<Option<Time>, AnimError> {
        if compare(time, self.start) == Ordering::Less {
            return Ok(None);
        }
        let end = self.end()?;
        if compare(time, end) == Ordering::Greater {
            return Ok(None);
        }
        Ok(Some(subtract(time, self.start).ok_or(AnimError::InvalidTime {
            context: "animation clip local time",
            numerator: time.numerator,
            denominator: time.denominator,
            reason: "timeline time is not representable",
        })?))
    }

    pub fn evaluate_local_time(&self, local_time: Time) -> Result<AnimationSample, AnimError> {
        let mut sample = AnimationSample::default();
        for channel in &self.channels {
            sample.insert(channel.path.clone(), channel.evaluate_at_time(local_time)?);
        }
        Ok(sample)
    }

    pub fn evaluate_local_frame(
        &self,
        frame: FrameIndex,
        rate: FrameRate,
    ) -> Result<AnimationSample, AnimError> {
        validate_frame_rate(rate)?;
        self.evaluate_local_time(Time::from_frames(frame, rate))
    }

    /// Evaluate at a timeline time. Returns `None` outside the clip range.
    pub fn evaluate_at_time(&self, time: Time) -> Result<Option<AnimationSample>, AnimError> {
        match self.local_time(time)? {
            Some(local) => Ok(Some(self.evaluate_local_time(local)?)),
            None => Ok(None),
        }
    }

    pub fn evaluate_at_frame(
        &self,
        frame: FrameIndex,
        rate: FrameRate,
    ) -> Result<Option<AnimationSample>, AnimError> {
        validate_frame_rate(rate)?;
        self.evaluate_at_time(Time::from_frames(frame, rate))
    }

    pub fn to_json(&self) -> Result<String, AnimError> {
        self.validate()?;
        serde_json::to_string(self).map_err(|error| AnimError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, AnimError> {
        let clip: Self = serde_json::from_str(json).map_err(|error| AnimError::Serialization {
            message: error.to_string(),
        })?;
        clip.validate()?;
        Ok(clip)
    }
}

/// Evaluated values of one or more channels.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimationSample {
    values: BTreeMap<PropertyPath, crate::AnimValue>,
}

impl AnimationSample {
    pub fn insert(
        &mut self,
        path: PropertyPath,
        value: crate::AnimValue,
    ) -> Option<crate::AnimValue> {
        self.values.insert(path, value)
    }

    #[must_use]
    pub fn get(&self, path: &PropertyPath) -> Option<&crate::AnimValue> {
        self.values.get(path)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&PropertyPath, &crate::AnimValue)> {
        self.values.iter()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Later samples override earlier ones for the same path.
    pub fn merge(&mut self, other: Self) {
        self.values.extend(other.values);
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{FrameRate, Time};
    use serde_json::json;

    use super::AnimationClip;
    use crate::{
        AnimationChannel, AnimError, AnimValue, ChannelModifier, ClipId, Keyframe, PropertyPath,
    };

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    fn opacity_clip() -> AnimationClip {
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::new(time(0, 1), AnimValue::scalar(0.0)),
                Keyframe::new(time(1, 1), AnimValue::scalar(1.0)),
            ],
        )
        .unwrap();
        let mut clip =
            AnimationClip::new(ClipId::new("fade").unwrap(), "Fade", time(2, 1)).unwrap();
        clip.start = time(1, 1);
        clip.add_channel(channel).unwrap();
        clip
    }

    #[test]
    fn samples_are_clip_relative() {
        let clip = opacity_clip();
        let sample = clip
            .evaluate_at_time(time(3, 2))
            .unwrap()
            .expect("inside clip");
        assert_eq!(
            sample.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(0.5))
        );
    }

    #[test]
    fn outside_the_clip_range_there_is_no_sample() {
        let clip = opacity_clip();
        assert!(clip.evaluate_at_time(time(1, 2)).unwrap().is_none());
        assert!(clip.evaluate_at_time(time(31, 10)).unwrap().is_none());
        assert!(clip.evaluate_at_time(time(3, 1)).unwrap().is_some());
    }

    #[test]
    fn frame_evaluation_matches_time_evaluation() {
        let clip = opacity_clip();
        let rate = FrameRate::new(30, 1).unwrap();
        let by_frame = clip.evaluate_at_frame(45, rate).unwrap();
        let by_time = clip.evaluate_at_time(time(3, 2)).unwrap();
        assert_eq!(by_frame, by_time);
    }

    #[test]
    fn clips_validate_duration_and_keyframe_range() {
        let id = ClipId::new("clip").unwrap();
        assert!(matches!(
            AnimationClip::new(id.clone(), "Bad", time(0, 1)),
            Err(AnimError::InvalidTime { .. })
        ));
        assert!(matches!(
            AnimationClip::new(id, "Bad", time(-1, 1)),
            Err(AnimError::InvalidTime { .. })
        ));

        let mut clip =
            AnimationClip::new(ClipId::new("clip").unwrap(), "Clip", time(1, 1)).unwrap();
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![Keyframe::new(time(2, 1), AnimValue::scalar(1.0))],
        )
        .unwrap();
        let error = clip.add_channel(channel).unwrap_err();
        assert!(matches!(
            error,
            AnimError::KeyframeOutOfRange {
                keyframe_time,
                clip_duration,
                ..
            } if keyframe_time == time(2, 1) && clip_duration == time(1, 1)
        ));
        assert_eq!(error.code(), "keyframe_out_of_range");
        let message = error.to_string();
        assert!(message.contains("opacity"), "message: {message}");
        assert!(message.contains("2/1"), "message: {message}");
        assert!(message.contains("1/1"), "message: {message}");
        assert!(message.contains("move the keyframe"), "message: {message}");
        assert!(message.contains("extend the clip"), "message: {message}");

        let over = AnimationClip {
            id: ClipId::new("over").unwrap(),
            name: "Over".to_owned(),
            start: Time::ZERO,
            duration: time(1, 1),
            channels: vec![AnimationChannel {
                path: PropertyPath::Opacity,
                keyframes: vec![Keyframe::new(time(3, 2), AnimValue::scalar(0.5))],
                modifiers: vec![],
            }],
        };
        let error = over.validate().unwrap_err();
        assert!(matches!(error, AnimError::KeyframeOutOfRange { .. }));
    }

    #[test]
    fn clip_evaluation_applies_loop_modifier_for_whole_clip_time() {
        let channel = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![
                Keyframe::new(time(0, 1), AnimValue::scalar(0.0)),
                Keyframe::new(time(1, 1), AnimValue::scalar(10.0)),
            ],
        )
        .unwrap()
        .with_modifiers(vec![ChannelModifier::looped(None)])
        .unwrap();
        let mut clip =
            AnimationClip::new(ClipId::new("loop").unwrap(), "Loop", time(3, 1)).unwrap();
        clip.start = time(1, 1);
        clip.add_channel(channel).unwrap();

        let sample = clip
            .evaluate_at_time(time(7, 2))
            .unwrap()
            .expect("inside clip");
        assert_eq!(
            sample.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(5.0))
        );
        let sample = clip
            .evaluate_at_time(time(3, 1))
            .unwrap()
            .expect("inside clip");
        assert_eq!(
            sample.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(10.0))
        );
        let sample = clip
            .evaluate_at_time(time(4, 1))
            .unwrap()
            .expect("inside clip inclusive end");
        assert_eq!(
            sample.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(10.0))
        );
        assert!(clip.evaluate_at_time(time(5, 1)).unwrap().is_none());
    }

    #[test]
    fn duplicate_channels_are_rejected() {
        let mut clip = opacity_clip();
        let duplicate = AnimationChannel::new(
            PropertyPath::Opacity,
            vec![Keyframe::new(time(0, 1), AnimValue::scalar(1.0))],
        )
        .unwrap();
        assert!(matches!(
            clip.add_channel(duplicate),
            Err(AnimError::DuplicateChannel { .. })
        ));
    }

    #[test]
    fn clip_json_round_trips() {
        let clip = opacity_clip();
        let json = clip.to_json().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["id"], json!("fade"));
        assert_eq!(value["channels"][0]["path"]["channel"], json!("opacity"));
        let back = AnimationClip::from_json(&json).unwrap();
        assert_eq!(back, clip);
    }

    #[test]
    fn sample_merge_overrides_earlier_paths() {
        let clip = opacity_clip();
        let mut merged = crate::AnimationSample::default();
        let first = clip.evaluate_local_time(time(0, 1)).unwrap();
        let second = clip.evaluate_local_time(time(1, 1)).unwrap();
        merged.merge(first);
        merged.merge(second);
        assert_eq!(
            merged.get(&PropertyPath::Opacity),
            Some(&AnimValue::scalar(1.0))
        );
    }
}