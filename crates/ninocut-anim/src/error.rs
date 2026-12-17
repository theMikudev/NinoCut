//! Typed errors for animation clips and timelines.

use std::fmt;

use ninocut_core::Time;

use crate::{PropertyPath, ValueKind};

/// Machine-readable failure from the animation and timeline model.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimError {
    InvalidId {
        kind: &'static str,
        value: String,
        reason: &'static str,
    },
    InvalidEasing {
        reason: &'static str,
    },
    InvalidFrameRate {
        numerator: u32,
        denominator: u32,
    },
    InvalidTime {
        context: &'static str,
        numerator: i64,
        denominator: i64,
        reason: &'static str,
    },
    InvalidChannelName {
        name: String,
        reason: &'static str,
    },
    EmptyKeyframes {
        path: PropertyPath,
    },
    DuplicateChannel {
        path: PropertyPath,
    },
    DuplicateKeyframeTime {
        path: PropertyPath,
        numerator: i64,
        denominator: i64,
    },
    UnsortedKeyframes {
        path: PropertyPath,
    },
    KeyframeOutOfRange {
        path: PropertyPath,
        keyframe_time: Time,
        clip_duration: Time,
    },
    InvalidChannelModifier {
        path: PropertyPath,
        reason: &'static str,
    },
    ValueTypeMismatch {
        path: PropertyPath,
        expected: ValueKind,
        found: ValueKind,
    },
    InconsistentValueType {
        path: PropertyPath,
        expected: ValueKind,
        found: ValueKind,
    },
    NonFiniteValue {
        path: PropertyPath,
    },
    InvalidClip {
        id: String,
        reason: String,
    },
    InvalidAssetId {
        value: String,
        reason: String,
    },
    DuplicateTrack {
        id: String,
    },
    DuplicateClip {
        id: String,
    },
    UnknownTrack {
        id: String,
    },
    UnknownClip {
        id: String,
    },
    UnsortedClips {
        track: String,
    },
    OverlappingClips {
        track: String,
        first: String,
        second: String,
    },
    ClipOutOfBounds {
        track: String,
        clip: String,
    },
    InvalidSpeed {
        clip: String,
        speed: f32,
    },
    InvalidSourceRange {
        clip: String,
    },
    InvalidTransition {
        clip: String,
        reason: String,
    },
    InvalidTrackKind {
        track: String,
        clip: String,
    },
    InvalidMarker {
        reason: String,
    },
    InvalidInOut {
        reason: String,
    },
    InvalidTimeline {
        reason: String,
    },
    Serialization {
        message: String,
    },
}

impl AnimError {
    /// Stable machine-readable code for reports and JSON envelopes.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidId { .. } => "invalid_id",
            Self::InvalidEasing { .. } => "invalid_easing",
            Self::InvalidFrameRate { .. } => "invalid_frame_rate",
            Self::InvalidTime { .. } => "invalid_time",
            Self::InvalidChannelName { .. } => "invalid_channel_name",
            Self::EmptyKeyframes { .. } => "empty_keyframes",
            Self::DuplicateChannel { .. } => "duplicate_channel",
            Self::DuplicateKeyframeTime { .. } => "duplicate_keyframe_time",
            Self::UnsortedKeyframes { .. } => "unsorted_keyframes",
            Self::KeyframeOutOfRange { .. } => "keyframe_out_of_range",
            Self::InvalidChannelModifier { .. } => "invalid_channel_modifier",
            Self::ValueTypeMismatch { .. } => "value_type_mismatch",
            Self::InconsistentValueType { .. } => "inconsistent_value_type",
            Self::NonFiniteValue { .. } => "non_finite_value",
            Self::InvalidClip { .. } => "invalid_clip",
            Self::InvalidAssetId { .. } => "invalid_asset_id",
            Self::DuplicateTrack { .. } => "duplicate_track",
            Self::DuplicateClip { .. } => "duplicate_clip",
            Self::UnknownTrack { .. } => "unknown_track",
            Self::UnknownClip { .. } => "unknown_clip",
            Self::UnsortedClips { .. } => "unsorted_clips",
            Self::OverlappingClips { .. } => "overlapping_clips",
            Self::ClipOutOfBounds { .. } => "clip_out_of_bounds",
            Self::InvalidSpeed { .. } => "invalid_speed",
            Self::InvalidSourceRange { .. } => "invalid_source_range",
            Self::InvalidTransition { .. } => "invalid_transition",
            Self::InvalidTrackKind { .. } => "invalid_track_kind",
            Self::InvalidMarker { .. } => "invalid_marker",
            Self::InvalidInOut { .. } => "invalid_in_out",
            Self::InvalidTimeline { .. } => "invalid_timeline",
            Self::Serialization { .. } => "serialization",
        }
    }
}

impl fmt::Display for AnimError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId {
                kind,
                value,
                reason,
            } => write!(formatter, "invalid {kind} '{value}': {reason}"),
            Self::InvalidEasing { reason } => write!(formatter, "invalid easing: {reason}"),
            Self::InvalidFrameRate {
                numerator,
                denominator,
            } => write!(
                formatter,
                "invalid frame rate {numerator}/{denominator}: both terms must be positive"
            ),
            Self::InvalidTime {
                context,
                numerator,
                denominator,
                reason,
            } => write!(
                formatter,
                "invalid time {numerator}/{denominator} for {context}: {reason}"
            ),
            Self::InvalidChannelName { name, reason } => {
                write!(formatter, "invalid channel name '{name}': {reason}")
            }
            Self::EmptyKeyframes { path } => {
                write!(formatter, "channel '{path}' has no keyframes")
            }
            Self::DuplicateChannel { path } => {
                write!(formatter, "channel '{path}' is declared more than once")
            }
            Self::DuplicateKeyframeTime {
                path,
                numerator,
                denominator,
            } => write!(
                formatter,
                "channel '{path}' has more than one keyframe at {numerator}/{denominator}"
            ),
            Self::UnsortedKeyframes { path } => {
                write!(
                    formatter,
                    "keyframes in channel '{path}' are not strictly increasing"
                )
            }
            Self::KeyframeOutOfRange {
                path,
                keyframe_time,
                clip_duration,
            } => write!(
                formatter,
                "channel '{path}' has a keyframe at {keyframe_time} outside the clip duration {clip_duration}; move the keyframe or extend the clip"
            ),
            Self::InvalidChannelModifier { path, reason } => {
                write!(formatter, "channel '{path}' has an invalid modifier: {reason}")
            }
            Self::ValueTypeMismatch {
                path,
                expected,
                found,
            } => write!(
                formatter,
                "channel '{path}' expects {expected} values but holds {found}"
            ),
            Self::InconsistentValueType {
                path,
                expected,
                found,
            } => write!(
                formatter,
                "channel '{path}' mixes {expected} and {found} keyframe values"
            ),
            Self::NonFiniteValue { path } => {
                write!(formatter, "channel '{path}' contains a non-finite value")
            }
            Self::InvalidClip { id, reason } => write!(formatter, "invalid clip '{id}': {reason}"),
            Self::InvalidAssetId { value, reason } => {
                write!(formatter, "invalid asset id '{value}': {reason}")
            }
            Self::DuplicateTrack { id } => write!(formatter, "track '{id}' is declared twice"),
            Self::DuplicateClip { id } => write!(formatter, "clip '{id}' is declared twice"),
            Self::UnknownTrack { id } => write!(formatter, "track '{id}' does not exist"),
            Self::UnknownClip { id } => write!(formatter, "clip '{id}' does not exist"),
            Self::UnsortedClips { track } => {
                write!(formatter, "clips on track '{track}' are not ordered by start time")
            }
            Self::OverlappingClips {
                track,
                first,
                second,
            } => write!(
                formatter,
                "clips '{first}' and '{second}' overlap on track '{track}'"
            ),
            Self::ClipOutOfBounds { track, clip } => write!(
                formatter,
                "clip '{clip}' on track '{track}' extends outside the timeline"
            ),
            Self::InvalidSpeed { clip, speed } => {
                write!(formatter, "clip '{clip}' has invalid speed {speed}")
            }
            Self::InvalidSourceRange { clip } => {
                write!(formatter, "clip '{clip}' has an invalid source in/out range")
            }
            Self::InvalidTransition { clip, reason } => {
                write!(
                    formatter,
                    "clip '{clip}' has an invalid transition: {reason}"
                )
            }
            Self::InvalidTrackKind { track, clip } => write!(
                formatter,
                "clip '{clip}' is not allowed on {track} track"
            ),
            Self::InvalidMarker { reason } => write!(formatter, "invalid marker: {reason}"),
            Self::InvalidInOut { reason } => write!(formatter, "invalid in/out points: {reason}"),
            Self::InvalidTimeline { reason } => write!(formatter, "invalid timeline: {reason}"),
            Self::Serialization { message } => {
                write!(formatter, "animation serialization failed: {message}")
            }
        }
    }
}

impl std::error::Error for AnimError {}