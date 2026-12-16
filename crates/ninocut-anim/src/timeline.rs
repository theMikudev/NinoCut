//! Multi-track timeline placement model.
//!
//! The timeline stores tracks, ordered non-overlapping clips, markers, and
//! in/out points. Placement arithmetic stays exact: every comparison is made
//! on rational [`Time`] values, never on accumulated floating-point seconds.

use std::cmp::Ordering;

use ninocut_core::{AssetId, FrameIndex, FrameRate, Time};
use serde::{Deserialize, Serialize};

use crate::time_util::{
    compare, subtract, validate_frame_rate, validate_non_negative, validate_positive,
};
use crate::{AnimError, ClipId, TimeRange, TrackId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Text,
    Group,
}

impl TrackKind {
    #[must_use]
    pub const fn accepts(self, clip: ClipKind) -> bool {
        match self {
            Self::Video => matches!(clip, ClipKind::Video | ClipKind::Image),
            Self::Audio => matches!(clip, ClipKind::Audio),
            Self::Text => matches!(clip, ClipKind::Text),
            Self::Group => matches!(clip, ClipKind::Group),
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Text => "text",
            Self::Group => "group",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Video,
    Audio,
    Text,
    Group,
    Image,
}

impl ClipKind {
    #[must_use]
    pub const fn is_media(self) -> bool {
        matches!(self, Self::Video | Self::Audio | Self::Image)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    CrossDissolve,
    Fade,
    Wipe,
    Slide,
    DipToColor,
}

/// A transition attached to one edge of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: Time,
}

impl Transition {
    pub fn new(kind: TransitionKind, duration: Time) -> Result<Self, AnimError> {
        let transition = Self { kind, duration };
        transition.validate()?;
        Ok(transition)
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        validate_positive(self.duration, "transition duration")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineClip {
    pub id: ClipId,
    #[serde(default)]
    pub name: String,
    pub kind: ClipKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<AssetId>,
    pub start: Time,
    pub duration: Time,
    /// Offset into the source asset.
    #[serde(default = "crate::time_util::zero_time")]
    pub source_in: Time,
    /// Exclusive source out point. `None` means "run to the end of the asset".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_out: Option<Time>,
    #[serde(default = "default_speed")]
    pub speed: f32,
    /// Linear gain applied to audio clips. 1.0 is unity.
    #[serde(default = "default_gain")]
    pub gain: f32,
    /// Linear fade-in duration at the clip start. Omitted when zero.
    #[serde(default = "crate::time_util::zero_time", skip_serializing_if = "is_zero_time")]
    pub fade_in: Time,
    /// Linear fade-out duration at the clip end. Omitted when zero.
    #[serde(default = "crate::time_util::zero_time", skip_serializing_if = "is_zero_time")]
    pub fade_out: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_out: Option<Transition>,
}

fn is_zero_time(time: &Time) -> bool {
    time.numerator == 0
}

const fn default_speed() -> f32 {
    1.0
}

const fn default_gain() -> f32 {
    1.0
}

impl TimelineClip {
    #[must_use]
    pub fn new(
        id: ClipId,
        name: impl Into<String>,
        kind: ClipKind,
        start: Time,
        duration: Time,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            asset: None,
            start,
            duration,
            source_in: Time::ZERO,
            source_out: None,
            speed: 1.0,
            gain: 1.0,
            fade_in: Time::ZERO,
            fade_out: Time::ZERO,
            transition_in: None,
            transition_out: None,
        }
    }

    #[must_use]
    pub fn with_asset(mut self, asset: AssetId) -> Self {
        self.asset = Some(asset);
        self
    }

    pub fn end(&self) -> Result<Time, AnimError> {
        self.start
            .checked_add(self.duration)
            .ok_or(AnimError::InvalidTime {
                context: "timeline clip end",
                numerator: self.start.numerator,
                denominator: self.start.denominator,
                reason: "clip end overflows",
            })
    }

    pub fn time_range(&self) -> Result<TimeRange, AnimError> {
        TimeRange::new(self.start, self.duration)
    }

    pub fn contains(&self, time: Time) -> Result<bool, AnimError> {
        if compare(time, self.start) == Ordering::Less {
            return Ok(false);
        }
        let end = self.end()?;
        Ok(compare(time, end) == Ordering::Less)
    }

    /// Linear fade envelope in `0.0..=1.0` at a clip-local time in seconds.
    ///
    /// During a non-zero `fade_in`, the factor ramps linearly from 0 at the
    /// clip start to 1 at `fade_in`; during a non-zero `fade_out`, it ramps
    /// linearly from 1 at `duration - fade_out` down to 0 at the clip end.
    /// Validated clips have non-overlapping fades. Outside the clip range the
    /// result is clamped to 0..=1. Non-finite input and malformed durations
    /// return 1.0 so rendering remains deterministic instead of panicking.
    #[must_use]
    pub fn fade_gain_at_local_seconds(&self, local_seconds: f64) -> f32 {
        if !local_seconds.is_finite() {
            return 1.0;
        }
        let duration = self.duration.as_seconds();
        if !duration.is_finite() || duration <= 0.0 {
            return 1.0;
        }
        let fade_in = self.fade_in.as_seconds();
        let fade_out = self.fade_out.as_seconds();
        let mut gain = 1.0f64;
        if fade_in.is_finite() && fade_in > 0.0 && local_seconds < fade_in {
            gain = gain.min((local_seconds / fade_in).clamp(0.0, 1.0));
        }
        if fade_out.is_finite() && fade_out > 0.0 {
            let fade_out_start = duration - fade_out;
            if local_seconds > fade_out_start {
                gain = gain.min(((duration - local_seconds) / fade_out).clamp(0.0, 1.0));
            }
        }
        if local_seconds < 0.0 || local_seconds > duration {
            gain = 0.0;
        }
        gain as f32
    }

    /// Linear fade envelope at a timeline time; see
    /// [`Self::fade_gain_at_local_seconds`].
    #[must_use]
    pub fn fade_gain_at(&self, time: Time) -> f32 {
        self.fade_gain_at_local_seconds(time.as_seconds() - self.start.as_seconds())
    }

    pub fn source_range(&self) -> Result<Option<TimeRange>, AnimError> {
        let source_out = match self.source_out {
            Some(source_out) => source_out,
            None => return Ok(None),
        };
        let duration = subtract(source_out, self.source_in).ok_or(AnimError::InvalidSourceRange {
            clip: self.id.to_string(),
        })?;
        if duration.numerator <= 0 {
            return Err(AnimError::InvalidSourceRange {
                clip: self.id.to_string(),
            });
        }
        Ok(Some(TimeRange::new(self.source_in, duration)?))
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        self.id.validate()?;
        validate_non_negative(self.start, "timeline clip start")?;
        validate_positive(self.duration, "timeline clip duration")?;
        validate_non_negative(self.source_in, "timeline clip source_in")?;
        if !self.speed.is_finite() || self.speed <= 0.0 {
            return Err(AnimError::InvalidSpeed {
                clip: self.id.to_string(),
                speed: self.speed,
            });
        }
        if !self.gain.is_finite() || self.gain < 0.0 {
            return Err(AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "audio gain must be finite and non-negative".to_owned(),
            });
        }
        validate_non_negative(self.fade_in, "timeline clip fade_in")?;
        validate_non_negative(self.fade_out, "timeline clip fade_out")?;
        let fade_total = self
            .fade_in
            .checked_add(self.fade_out)
            .ok_or_else(|| AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "clip fade durations overflow".to_owned(),
            })?;
        if compare(fade_total, self.duration) == Ordering::Greater {
            return Err(AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "combined fade durations are longer than the clip".to_owned(),
            });
        }
        if let Some(source_out) = self.source_out {
            validate_non_negative(source_out, "timeline clip source_out")?;
            if compare(source_out, self.source_in) != Ordering::Greater {
                return Err(AnimError::InvalidSourceRange {
                    clip: self.id.to_string(),
                });
            }
        }
        if self.kind.is_media() && self.asset.is_none() {
            return Err(AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "media clips require an asset reference".to_owned(),
            });
        }
        if let Some(asset) = &self.asset {
            AssetId::new(asset.as_str()).map_err(|error| AnimError::InvalidAssetId {
                value: asset.to_string(),
                reason: error.to_string(),
            })?;
        }

        let mut transition_total = Time::ZERO;
        if let Some(transition) = &self.transition_in {
            transition.validate()?;
            if compare(transition.duration, self.duration) == Ordering::Greater {
                return Err(AnimError::InvalidTransition {
                    clip: self.id.to_string(),
                    reason: "transition is longer than the clip".to_owned(),
                });
            }
            transition_total = transition_total
                .checked_add(transition.duration)
                .ok_or(AnimError::InvalidTransition {
                    clip: self.id.to_string(),
                    reason: "transition durations overflow".to_owned(),
                })?;
        }
        if let Some(transition) = &self.transition_out {
            transition.validate()?;
            if compare(transition.duration, self.duration) == Ordering::Greater {
                return Err(AnimError::InvalidTransition {
                    clip: self.id.to_string(),
                    reason: "transition is longer than the clip".to_owned(),
                });
            }
            transition_total = transition_total
                .checked_add(transition.duration)
                .ok_or(AnimError::InvalidTransition {
                    clip: self.id.to_string(),
                    reason: "transition durations overflow".to_owned(),
                })?;
        }
        if compare(transition_total, self.duration) == Ordering::Greater {
            return Err(AnimError::InvalidTransition {
                clip: self.id.to_string(),
                reason: "combined transitions are longer than the clip".to_owned(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    #[serde(default)]
    pub name: String,
    pub kind: TrackKind,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub locked: bool,
    /// Linear track gain for audio mixing. 1.0 is unity; omitted at unity.
    #[serde(default = "default_gain", skip_serializing_if = "is_unity_gain")]
    pub gain: f32,
    /// Stereo balance in -1..=1. 0 is center; omitted at center.
    #[serde(default, skip_serializing_if = "is_center_pan")]
    pub pan: f32,
    /// When any non-muted track of a media kind is soloed, only soloed tracks
    /// of that kind are sampled or mixed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub solo: bool,
    #[serde(default)]
    pub clips: Vec<TimelineClip>,
}

fn is_unity_gain(gain: &f32) -> bool {
    *gain == 1.0
}

fn is_center_pan(pan: &f32) -> bool {
    *pan == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl Track {
    #[must_use]
    pub fn new(id: TrackId, name: impl Into<String>, kind: TrackKind) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            muted: false,
            locked: false,
            gain: 1.0,
            pan: 0.0,
            solo: false,
            clips: Vec::new(),
        }
    }

    pub fn validate(&self, timeline_duration: Time) -> Result<(), AnimError> {
        self.id.validate()?;
        validate_non_negative(timeline_duration, "timeline duration")?;
        if !self.gain.is_finite() || self.gain < 0.0 {
            return Err(AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "track gain must be finite and non-negative".to_owned(),
            });
        }
        if !self.pan.is_finite() || !(-1.0..=1.0).contains(&self.pan) {
            return Err(AnimError::InvalidClip {
                id: self.id.to_string(),
                reason: "track pan must be finite and within -1..=1".to_owned(),
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut previous: Option<(&ClipId, Time)> = None;
        let mut previous_start: Option<Time> = None;
        for clip in &self.clips {
            if !seen.insert(clip.id.clone()) {
                return Err(AnimError::DuplicateClip {
                    id: clip.id.to_string(),
                });
            }
            if let Some(start) = previous_start {
                if compare(clip.start, start) == Ordering::Less {
                    return Err(AnimError::UnsortedClips {
                        track: self.id.to_string(),
                    });
                }
            }
            previous_start = Some(clip.start);
            clip.validate()?;
            if !self.kind.accepts(clip.kind) {
                return Err(AnimError::InvalidTrackKind {
                    track: self.id.to_string(),
                    clip: clip.id.to_string(),
                });
            }
            let end = clip.end()?;
            if compare(end, timeline_duration) == Ordering::Greater {
                return Err(AnimError::ClipOutOfBounds {
                    track: self.id.to_string(),
                    clip: clip.id.to_string(),
                });
            }
            if let Some((previous_id, previous_end)) = previous {
                if compare(clip.start, previous_end) == Ordering::Less {
                    return Err(AnimError::OverlappingClips {
                        track: self.id.to_string(),
                        first: previous_id.to_string(),
                        second: clip.id.to_string(),
                    });
                }
            }
            previous = Some((&clip.id, end));
        }
        Ok(())
    }

    #[must_use]
    pub fn clip(&self, id: &ClipId) -> Option<&TimelineClip> {
        self.clips.iter().find(|clip| &clip.id == id)
    }

    pub fn clip_at(&self, time: Time) -> Result<Option<&TimelineClip>, AnimError> {
        for clip in &self.clips {
            if compare(time, clip.start) == Ordering::Less {
                break;
            }
            if clip.contains(time)? {
                return Ok(Some(clip));
            }
        }
        Ok(None)
    }

    /// Gaps on this track, including leading and trailing gaps up to the
    /// timeline duration.
    pub fn gaps(&self, timeline_duration: Time) -> Result<Vec<TimeRange>, AnimError> {
        validate_non_negative(timeline_duration, "timeline duration")?;
        let mut gaps = Vec::new();
        let mut cursor = Time::ZERO;
        for clip in &self.clips {
            if compare(clip.start, cursor) == Ordering::Greater {
                let duration =
                    subtract(clip.start, cursor).ok_or(AnimError::InvalidTime {
                        context: "timeline gap",
                        numerator: clip.start.numerator,
                        denominator: clip.start.denominator,
                        reason: "gap duration is not representable",
                    })?;
                gaps.push(TimeRange::new(cursor, duration)?);
            }
            let end = clip.end()?;
            if compare(end, cursor) == Ordering::Greater {
                cursor = end;
            }
        }
        if compare(cursor, timeline_duration) == Ordering::Less {
            let duration = subtract(timeline_duration, cursor).ok_or(AnimError::InvalidTime {
                context: "timeline gap",
                numerator: timeline_duration.numerator,
                denominator: timeline_duration.denominator,
                reason: "gap duration is not representable",
            })?;
            gaps.push(TimeRange::new(cursor, duration)?);
        }
        Ok(gaps)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    #[serde(default)]
    pub name: String,
    pub time: Time,
}

impl Marker {
    #[must_use]
    pub fn new(time: Time, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            time,
        }
    }

    fn validate(&self, timeline_duration: Time) -> Result<(), AnimError> {
        validate_non_negative(self.time, "marker time")?;
        if compare(self.time, timeline_duration) == Ordering::Greater {
            return Err(AnimError::InvalidMarker {
                reason: "marker lies outside the timeline".to_owned(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub frame_rate: FrameRate,
    pub duration: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_point: Option<Time>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_point: Option<Time>,
    #[serde(default)]
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
}

impl Timeline {
    pub fn new(frame_rate: FrameRate, duration: Time) -> Result<Self, AnimError> {
        validate_frame_rate(frame_rate)?;
        validate_non_negative(duration, "timeline duration")?;
        Ok(Self {
            frame_rate,
            duration,
            in_point: None,
            out_point: None,
            tracks: Vec::new(),
            markers: Vec::new(),
        })
    }

    pub fn validate(&self) -> Result<(), AnimError> {
        validate_frame_rate(self.frame_rate)?;
        validate_non_negative(self.duration, "timeline duration")?;
        if let Some(in_point) = self.in_point {
            validate_non_negative(in_point, "timeline in point")?;
            if compare(in_point, self.duration) == Ordering::Greater {
                return Err(AnimError::InvalidInOut {
                    reason: "in point lies outside the timeline".to_owned(),
                });
            }
        }
        if let Some(out_point) = self.out_point {
            validate_non_negative(out_point, "timeline out point")?;
            if compare(out_point, self.duration) == Ordering::Greater {
                return Err(AnimError::InvalidInOut {
                    reason: "out point lies outside the timeline".to_owned(),
                });
            }
        }
        if let (Some(in_point), Some(out_point)) = (self.in_point, self.out_point) {
            if compare(in_point, out_point) == Ordering::Greater {
                return Err(AnimError::InvalidInOut {
                    reason: "in point must not be after the out point".to_owned(),
                });
            }
        }

        let mut track_ids = std::collections::BTreeSet::new();
        let mut clip_ids = std::collections::BTreeSet::new();
        for track in &self.tracks {
            if !track_ids.insert(track.id.clone()) {
                return Err(AnimError::DuplicateTrack {
                    id: track.id.to_string(),
                });
            }
            track.validate(self.duration)?;
            for clip in &track.clips {
                if !clip_ids.insert(clip.id.clone()) {
                    return Err(AnimError::DuplicateClip {
                        id: clip.id.to_string(),
                    });
                }
            }
        }

        let mut previous_time: Option<Time> = None;
        for marker in &self.markers {
            marker.validate(self.duration)?;
            if let Some(previous_time) = previous_time {
                if compare(previous_time, marker.time) == Ordering::Greater {
                    return Err(AnimError::InvalidMarker {
                        reason: "markers must be ordered by time".to_owned(),
                    });
                }
            }
            previous_time = Some(marker.time);
        }
        Ok(())
    }

    #[must_use]
    pub fn duration_frames(&self) -> FrameIndex {
        self.frame_rate.frames_in(self.duration)
    }

    pub fn time_at_frame(&self, frame: FrameIndex) -> Result<Time, AnimError> {
        validate_frame_rate(self.frame_rate)?;
        Ok(Time::from_frames(frame, self.frame_rate))
    }

    #[must_use]
    pub fn track(&self, id: &TrackId) -> Option<&Track> {
        self.tracks.iter().find(|track| &track.id == id)
    }

    #[must_use]
    pub fn clip(&self, id: &ClipId) -> Option<(&Track, &TimelineClip)> {
        self.tracks.iter().find_map(|track| {
            track
                .clip(id)
                .map(|clip| (track, clip))
        })
    }

    pub fn clip_at(
        &self,
        track_id: &TrackId,
        time: Time,
    ) -> Result<Option<&TimelineClip>, AnimError> {
        let track = self.track(track_id).ok_or(AnimError::UnknownTrack {
            id: track_id.to_string(),
        })?;
        track.clip_at(time)
    }

    pub fn gaps(&self, track_id: &TrackId) -> Result<Vec<TimeRange>, AnimError> {
        let track = self.track(track_id).ok_or(AnimError::UnknownTrack {
            id: track_id.to_string(),
        })?;
        track.gaps(self.duration)
    }

    pub fn add_track(&mut self, mut track: Track) -> Result<(), AnimError> {
        if self.track(&track.id).is_some() {
            return Err(AnimError::DuplicateTrack {
                id: track.id.to_string(),
            });
        }
        let backup = self.clone();
        track
            .clips
            .sort_by(|left, right| compare(left.start, right.start));
        self.tracks.push(track);
        if let Err(error) = self.validate() {
            *self = backup;
            return Err(error);
        }
        Ok(())
    }

    pub fn remove_track(&mut self, track_id: &TrackId) -> Result<Track, AnimError> {
        let position = self
            .tracks
            .iter()
            .position(|track| &track.id == track_id)
            .ok_or(AnimError::UnknownTrack {
                id: track_id.to_string(),
            })?;
        Ok(self.tracks.remove(position))
    }

    pub fn add_clip(
        &mut self,
        track_id: &TrackId,
        clip: TimelineClip,
    ) -> Result<(), AnimError> {
        clip.validate()?;
        let backup = self.clone();
        let track = self
            .tracks
            .iter_mut()
            .find(|track| &track.id == track_id)
            .ok_or(AnimError::UnknownTrack {
                id: track_id.to_string(),
            })?;
        if track.clip(&clip.id).is_some() {
            return Err(AnimError::DuplicateClip {
                id: clip.id.to_string(),
            });
        }
        track.clips.push(clip);
        track
            .clips
            .sort_by(|left, right| compare(left.start, right.start));
        if let Err(error) = self.validate() {
            *self = backup;
            return Err(error);
        }
        Ok(())
    }

    pub fn remove_clip(&mut self, clip_id: &ClipId) -> Result<TimelineClip, AnimError> {
        for track in &mut self.tracks {
            if let Some(position) = track.clips.iter().position(|clip| &clip.id == clip_id) {
                return Ok(track.clips.remove(position));
            }
        }
        Err(AnimError::UnknownClip {
            id: clip_id.to_string(),
        })
    }

    pub fn add_marker(&mut self, marker: Marker) -> Result<(), AnimError> {
        marker.validate(self.duration)?;
        self.markers.push(marker);
        self.markers
            .sort_by(|left, right| compare(left.time, right.time));
        Ok(())
    }

    pub fn set_in_out(
        &mut self,
        in_point: Option<Time>,
        out_point: Option<Time>,
    ) -> Result<(), AnimError> {
        let backup = self.clone();
        self.in_point = in_point;
        self.out_point = out_point;
        if let Err(error) = self.validate() {
            *self = backup;
            return Err(error);
        }
        Ok(())
    }

    pub fn set_duration(&mut self, duration: Time) -> Result<(), AnimError> {
        let backup = self.clone();
        self.duration = duration;
        if let Err(error) = self.validate() {
            *self = backup;
            return Err(error);
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, AnimError> {
        self.validate()?;
        serde_json::to_string(self).map_err(|error| AnimError::Serialization {
            message: error.to_string(),
        })
    }

    pub fn from_json(json: &str) -> Result<Self, AnimError> {
        let mut timeline: Self =
            serde_json::from_str(json).map_err(|error| AnimError::Serialization {
                message: error.to_string(),
            })?;
        // Placement order is derived data, not identity: canonicalize clips so
        // a hand-authored document with unsorted arrays loads correctly.
        for track in &mut timeline.tracks {
            track
                .clips
                .sort_by(|left, right| compare(left.start, right.start));
        }
        timeline
            .markers
            .sort_by(|left, right| compare(left.time, right.time));
        timeline.validate()?;
        Ok(timeline)
    }
}

#[cfg(test)]
mod tests {
    use ninocut_core::{AssetId, FrameRate, Time};
    use serde_json::json;

    use super::{
        ClipKind, Marker, Timeline, TimelineClip, Track, TrackKind, Transition, TransitionKind,
    };
    use crate::{AnimError, ClipId, TrackId};

    fn time(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    fn track_id() -> TrackId {
        TrackId::new("video.main").unwrap()
    }

    fn clip_id(value: &str) -> ClipId {
        ClipId::new(value).unwrap()
    }

    fn video_clip(id: &str, start: Time, duration: Time) -> TimelineClip {
        TimelineClip::new(clip_id(id), id, ClipKind::Video, start, duration)
            .with_asset(AssetId::new("clip.mp4").unwrap())
    }

    fn base_timeline() -> Timeline {
        let mut timeline = Timeline::new(FrameRate::new(30, 1).unwrap(), time(10, 1)).unwrap();
        timeline
            .add_track(Track::new(track_id(), "Video", TrackKind::Video))
            .unwrap();
        timeline
    }

    #[test]
    fn clips_are_placed_and_sorted_by_start() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("b", time(4, 1), time(2, 1)))
            .unwrap();
        timeline
            .add_clip(&track_id(), video_clip("a", time(1, 1), time(2, 1)))
            .unwrap();
        let track = timeline.track(&track_id()).unwrap();
        assert_eq!(
            track.clips.iter().map(|clip| clip.id.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        assert_eq!(track.gaps(time(10, 1)).unwrap().len(), 3);
    }

    #[test]
    fn clip_lookup_is_half_open_and_exact() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("a", time(1, 1), time(2, 1)))
            .unwrap();
        timeline
            .add_clip(&track_id(), video_clip("b", time(3, 1), time(1, 1)))
            .unwrap();

        assert_eq!(
            timeline
                .clip_at(&track_id(), time(1, 1))
                .unwrap()
                .unwrap()
                .id
                .as_str(),
            "a"
        );
        assert_eq!(
            timeline
                .clip_at(&track_id(), time(2, 1))
                .unwrap()
                .unwrap()
                .id
                .as_str(),
            "a"
        );
        // Exactly at the boundary the next clip owns the time.
        assert_eq!(
            timeline
                .clip_at(&track_id(), time(3, 1))
                .unwrap()
                .unwrap()
                .id
                .as_str(),
            "b"
        );
        assert!(timeline
            .clip_at(&track_id(), time(4, 1))
            .unwrap()
            .is_none());
    }

    #[test]
    fn overlapping_clips_are_rejected_and_rolled_back() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("a", time(1, 1), time(2, 1)))
            .unwrap();
        let error = timeline
            .add_clip(&track_id(), video_clip("b", time(2, 1), time(2, 1)))
            .unwrap_err();
        assert!(matches!(error, AnimError::OverlappingClips { .. }));
        assert_eq!(timeline.track(&track_id()).unwrap().clips.len(), 1);
    }

    #[test]
    fn negative_and_zero_durations_are_rejected() {
        let mut timeline = base_timeline();
        assert!(matches!(
            timeline.add_clip(
                &track_id(),
                video_clip("zero", time(0, 1), time(0, 1))
            ),
            Err(AnimError::InvalidTime { .. })
        ));
        assert!(matches!(
            timeline.add_clip(
                &track_id(),
                video_clip("negative", time(0, 1), time(-1, 1))
            ),
            Err(AnimError::InvalidTime { .. })
        ));
    }

    #[test]
    fn clips_outside_the_timeline_are_rejected() {
        let mut timeline = base_timeline();
        let error = timeline
            .add_clip(&track_id(), video_clip("long", time(9, 1), time(2, 1)))
            .unwrap_err();
        assert!(matches!(error, AnimError::ClipOutOfBounds { .. }));
    }

    #[test]
    fn track_kinds_reject_incompatible_clips() {
        let mut timeline = base_timeline();
        let mut audio = TimelineClip::new(
            clip_id("music"),
            "Music",
            ClipKind::Audio,
            time(0, 1),
            time(1, 1),
        )
        .with_asset(AssetId::new("music.wav").unwrap());
        audio.source_out = Some(time(5, 1));
        let error = timeline.add_clip(&track_id(), audio).unwrap_err();
        assert!(matches!(error, AnimError::InvalidTrackKind { .. }));
    }

    #[test]
    fn media_clips_require_assets() {
        let mut timeline = base_timeline();
        let clip = TimelineClip::new(
            clip_id("missing"),
            "Missing",
            ClipKind::Video,
            time(0, 1),
            time(1, 1),
        );
        assert!(matches!(
            timeline.add_clip(&track_id(), clip),
            Err(AnimError::InvalidClip { .. })
        ));
    }

    #[test]
    fn speed_and_source_ranges_are_validated() {
        let mut timeline = base_timeline();
        let mut bad_speed = video_clip("speed", time(0, 1), time(1, 1));
        bad_speed.speed = 0.0;
        assert!(matches!(
            timeline.add_clip(&track_id(), bad_speed),
            Err(AnimError::InvalidSpeed { .. })
        ));

        let mut bad_range = video_clip("range", time(0, 1), time(1, 1));
        bad_range.source_in = time(2, 1);
        bad_range.source_out = Some(time(1, 1));
        assert!(matches!(
            timeline.add_clip(&track_id(), bad_range),
            Err(AnimError::InvalidSourceRange { .. })
        ));
    }

    #[test]
    fn transitions_must_fit_the_clip() {
        let mut timeline = base_timeline();
        let mut clip = video_clip("fade", time(0, 1), time(1, 1));
        clip.transition_in = Some(
            Transition::new(TransitionKind::CrossDissolve, time(1, 2)).unwrap(),
        );
        clip.transition_out = Some(
            Transition::new(TransitionKind::Fade, time(1, 2)).unwrap(),
        );
        timeline.add_clip(&track_id(), clip).unwrap();

        let mut too_long = video_clip("long", time(2, 1), time(1, 1));
        too_long.transition_in = Some(
            Transition::new(TransitionKind::Wipe, time(2, 1)).unwrap(),
        );
        assert!(matches!(
            timeline.add_clip(&track_id(), too_long),
            Err(AnimError::InvalidTransition { .. })
        ));
    }

    #[test]
    fn markers_and_in_out_points_validate() {
        let mut timeline = base_timeline();
        timeline.add_marker(Marker::new(time(5, 1), "middle")).unwrap();
        timeline.add_marker(Marker::new(time(1, 1), "start")).unwrap();
        assert_eq!(timeline.markers[0].name, "start");

        assert!(timeline.add_marker(Marker::new(time(11, 1), "late")).is_err());
        assert!(timeline
            .set_in_out(Some(time(4, 1)), Some(time(2, 1)))
            .is_err());
        timeline
            .set_in_out(Some(time(2, 1)), Some(time(4, 1)))
            .unwrap();
        assert_eq!(timeline.in_point, Some(time(2, 1)));
    }

    #[test]
    fn frames_map_to_exact_rational_time() {
        let timeline = Timeline::new(FrameRate::new(30000, 1001).unwrap(), time(10, 1)).unwrap();
        assert_eq!(timeline.time_at_frame(30000).unwrap(), time(1001, 1));
        assert_eq!(timeline.duration_frames(), 299);
    }

    #[test]
    fn timeline_json_round_trips() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("a", time(1, 1), time(2, 1)))
            .unwrap();
        timeline.add_marker(Marker::new(time(2, 1), "mark")).unwrap();
        timeline
            .set_in_out(Some(time(1, 1)), Some(time(5, 1)))
            .unwrap();
        let json = timeline.to_json().unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["tracks"][0]["kind"], json!("video"));
        assert_eq!(value["tracks"][0]["clips"][0]["kind"], json!("video"));
        let back = Timeline::from_json(&json).unwrap();
        assert_eq!(back, timeline);
    }

    #[test]
    fn duplicate_track_and_clip_ids_are_rejected() {
        let mut timeline = base_timeline();
        assert!(matches!(
            timeline.add_track(Track::new(track_id(), "Again", TrackKind::Video)),
            Err(AnimError::DuplicateTrack { .. })
        ));

        timeline
            .add_clip(&track_id(), video_clip("a", time(0, 1), time(1, 1)))
            .unwrap();
        let mut second = Track::new(
            TrackId::new("overlay").unwrap(),
            "Overlay",
            TrackKind::Video,
        );
        second.clips.push(video_clip("a", time(2, 1), time(1, 1)));
        assert!(matches!(
            timeline.add_track(second),
            Err(AnimError::DuplicateClip { .. })
        ));
    }

    #[test]
    fn unsorted_clips_are_rejected_but_sorted_on_load() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("a", time(1, 1), time(1, 1)))
            .unwrap();
        timeline
            .add_clip(&track_id(), video_clip("b", time(4, 1), time(1, 1)))
            .unwrap();

        let mut unsorted = timeline.clone();
        if let Some(track) = unsorted.tracks.first_mut() {
            track.clips.reverse();
        }
        assert!(matches!(
            unsorted.validate(),
            Err(AnimError::UnsortedClips { .. })
        ));

        let json = serde_json::to_string(&unsorted).unwrap();
        let loaded = Timeline::from_json(&json).unwrap();
        assert_eq!(
            loaded
                .track(&track_id())
                .unwrap()
                .clips
                .iter()
                .map(|clip| clip.id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b"]
        );
    }

    #[test]
    fn gaps_cover_leading_inner_and_trailing_ranges() {
        let mut timeline = base_timeline();
        timeline
            .add_clip(&track_id(), video_clip("a", time(2, 1), time(2, 1)))
            .unwrap();
        let gaps = timeline.gaps(&track_id()).unwrap();
        assert_eq!(gaps.len(), 2);
        assert_eq!(gaps[0].start, time(0, 1));
        assert_eq!(gaps[0].duration, time(2, 1));
        assert_eq!(gaps[1].start, time(4, 1));
        assert_eq!(gaps[1].duration, time(6, 1));
    }

    #[test]
    fn clip_fades_validate_and_ramp_linearly() {
        let mut clip = video_clip("fade", time(1, 1), time(4, 1));
        clip.fade_in = time(1, 1);
        clip.fade_out = time(2, 1);
        clip.validate().unwrap();
        assert_eq!(clip.fade_gain_at(time(1, 1)), 0.0);
        assert!((clip.fade_gain_at(time(3, 2)) - 0.5).abs() < 1.0e-6);
        assert_eq!(clip.fade_gain_at(time(3, 1)), 1.0);
        assert!((clip.fade_gain_at(time(4, 1)) - 0.5).abs() < 1.0e-6);
        assert!((clip.fade_gain_at(time(9, 2)) - 0.25).abs() < 1.0e-6);
        assert_eq!(clip.fade_gain_at(time(5, 1)), 0.0);

        let mut too_long = video_clip("long", time(0, 1), time(1, 1));
        too_long.fade_in = time(3, 4);
        too_long.fade_out = time(1, 2);
        assert!(too_long.validate().is_err());
        too_long.fade_out = time(1, 4);
        too_long.validate().unwrap();

        let mut negative = video_clip("negative", time(0, 1), time(1, 1));
        negative.fade_in = time(-1, 2);
        assert!(negative.validate().is_err());
    }

    #[test]
    fn track_gain_pan_and_solo_validate_and_omit_defaults() {
        let mut timeline = base_timeline();
        let track = timeline.track(&track_id()).unwrap();
        assert_eq!(track.gain, 1.0);
        assert_eq!(track.pan, 0.0);
        assert!(!track.solo);
        let json = timeline.to_json().unwrap();
        assert!(!json.contains("\"gain\""));
        assert!(!json.contains("\"pan\""));
        assert!(!json.contains("\"solo\""));
        assert!(!json.contains("\"fade_in\""));

        timeline.tracks[0].gain = 0.5;
        timeline.tracks[0].pan = -0.25;
        timeline.tracks[0].solo = true;
        timeline.tracks[0].clips.push(video_clip("a", time(0, 1), time(1, 1)));
        let clip = &mut timeline.tracks[0].clips[0];
        clip.fade_in = time(1, 4);
        clip.fade_out = time(1, 4);
        let json = timeline.to_json().unwrap();
        assert!(json.contains("\"fade_in\""));
        assert!(json.contains("\"fade_out\""));
        let loaded = Timeline::from_json(&json).unwrap();
        assert_eq!(loaded, timeline);

        timeline.tracks[0].gain = -1.0;
        assert!(timeline.validate().is_err());
        timeline.tracks[0].gain = 1.0;
        timeline.tracks[0].pan = 1.5;
        assert!(timeline.validate().is_err());
        timeline.tracks[0].pan = 0.0;
        timeline.validate().unwrap();
    }

    #[test]
    fn slide_and_dip_to_color_transition_kinds_round_trip() {
        let mut timeline = base_timeline();
        let mut clip = video_clip("slide", time(0, 1), time(2, 1));
        clip.transition_in = Some(
            Transition::new(TransitionKind::Slide, time(1, 2)).unwrap(),
        );
        clip.transition_out = Some(
            Transition::new(TransitionKind::DipToColor, time(1, 2)).unwrap(),
        );
        timeline.add_clip(&track_id(), clip).unwrap();
        let json = timeline.to_json().unwrap();
        assert!(json.contains("slide"));
        assert!(json.contains("dip_to_color"));
        let loaded = Timeline::from_json(&json).unwrap();
        assert_eq!(loaded, timeline);
    }
}