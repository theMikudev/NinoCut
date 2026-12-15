//! Timeline, stacks, tracks, clips, gaps, transitions, and markers.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::OtioError;
use crate::media::MediaReference;
use crate::metadata::{self, Metadata, NinoCutMetadata};
use crate::schema::{SchemaKind, SchemaTag};
use crate::time::{RationalTime, TimeRange};

use ninocut_core::FrameRate;

/// A marker attached to a timeline, stack, track, clip, or gap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    /// `Marker.2`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Marker name.
    #[serde(default)]
    pub name: String,
    /// Time range the marker covers.
    pub marked_range: TimeRange,
    /// OTIO color name such as `RED`; preserved verbatim.
    #[serde(default)]
    pub color: Option<String>,
    /// Free-form comment.
    #[serde(default)]
    pub comment: Option<String>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Marker {
    /// Create a marker.
    #[must_use]
    pub fn new(name: impl Into<String>, marked_range: TimeRange) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Marker),
            metadata: Metadata::new(),
            name: name.into(),
            marked_range,
            color: None,
            comment: None,
            extra: Metadata::new(),
        }
    }

    /// Set the color name.
    #[must_use]
    pub fn with_color(mut self, color: impl Into<String>) -> Self {
        self.color = Some(color.into());
        self
    }
}

/// A clip with an optional source range and media reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// `Clip.2`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Clip name.
    #[serde(default)]
    pub name: String,
    /// Portion of the media used by this clip.
    #[serde(default)]
    pub source_range: Option<TimeRange>,
    /// Markers attached to the clip.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Whether the clip contributes to playback.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Media reference for the clip.
    #[serde(default)]
    pub media_reference: Option<MediaReference>,
    /// Active media reference key (Clip.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_media_reference_key: Option<String>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Clip {
    /// Create an empty clip.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Clip),
            metadata: Metadata::new(),
            name: name.into(),
            source_range: None,
            markers: Vec::new(),
            enabled: true,
            media_reference: None,
            active_media_reference_key: None,
            extra: Metadata::new(),
        }
    }

    /// Set the source range.
    #[must_use]
    pub fn with_source_range(mut self, source_range: TimeRange) -> Self {
        self.source_range = Some(source_range);
        self
    }

    /// Set the media reference.
    #[must_use]
    pub fn with_media_reference(mut self, reference: MediaReference) -> Self {
        self.media_reference = Some(reference);
        self
    }

    /// Attach a marker.
    #[must_use]
    pub fn with_marker(mut self, marker: Marker) -> Self {
        self.markers.push(marker);
        self
    }

    /// Duration on the timeline.
    #[must_use]
    pub fn duration(&self) -> Option<RationalTime> {
        self.source_range.map(|range| range.duration)
    }

    /// Read NinoCut metadata from the clip.
    pub fn ninocut_metadata(&self) -> Result<Option<NinoCutMetadata>, OtioError> {
        metadata::read(&self.metadata)
    }

    /// Write NinoCut metadata to the clip.
    pub fn set_ninocut_metadata(&mut self, value: &NinoCutMetadata) -> Result<(), OtioError> {
        metadata::write(&mut self.metadata, value)
    }
}

/// A gap that occupies time without media.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gap {
    /// `Gap.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Gap name.
    #[serde(default)]
    pub name: String,
    /// Length of the gap; defaults to zero.
    #[serde(default)]
    pub source_range: Option<TimeRange>,
    /// Markers attached to the gap.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Whether the gap is enabled.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Gap {
    /// Create a gap covering `source_range`.
    #[must_use]
    pub fn new(name: impl Into<String>, source_range: TimeRange) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Gap),
            metadata: Metadata::new(),
            name: name.into(),
            source_range: Some(source_range),
            markers: Vec::new(),
            enabled: true,
            extra: Metadata::new(),
        }
    }

    /// Duration of the gap.
    #[must_use]
    pub fn duration(&self) -> Option<RationalTime> {
        self.source_range.map(|range| range.duration)
    }
}

/// A dissolve or other transition between two clips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// `Transition.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Transition name.
    #[serde(default)]
    pub name: String,
    /// Transition kind such as `SMPTE_Dissolve`.
    #[serde(default)]
    pub transition_type: String,
    /// Time before the cut.
    pub in_offset: RationalTime,
    /// Time after the cut.
    pub out_offset: RationalTime,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Transition {
    /// Create a transition with the given offsets.
    #[must_use]
    pub fn new(
        transition_type: impl Into<String>,
        in_offset: RationalTime,
        out_offset: RationalTime,
    ) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Transition),
            metadata: Metadata::new(),
            name: String::new(),
            transition_type: transition_type.into(),
            in_offset,
            out_offset,
            extra: Metadata::new(),
        }
    }

    /// Total transition length. Transitions occupy no additional timeline time.
    pub fn duration(&self) -> Result<RationalTime, OtioError> {
        self.in_offset.checked_add(self.out_offset)
    }
}

/// Child item of a track.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackChild {
    /// A clip.
    Clip(Clip),
    /// A gap.
    Gap(Gap),
    /// A transition.
    Transition(Transition),
    /// A nested stack.
    Stack(Stack),
    /// A construct NinoCut does not interpret but preserves verbatim.
    Unsupported(UnsupportedChild),
}

impl TrackChild {
    /// Author-facing name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Clip(clip) => &clip.name,
            Self::Gap(gap) => &gap.name,
            Self::Transition(transition) => &transition.name,
            Self::Stack(stack) => &stack.name,
            Self::Unsupported(child) => &child.schema,
        }
    }
}

impl From<Clip> for TrackChild {
    fn from(value: Clip) -> Self {
        Self::Clip(value)
    }
}

impl From<Gap> for TrackChild {
    fn from(value: Gap) -> Self {
        Self::Gap(value)
    }
}

impl From<Transition> for TrackChild {
    fn from(value: Transition) -> Self {
        Self::Transition(value)
    }
}

impl From<Stack> for TrackChild {
    fn from(value: Stack) -> Self {
        Self::Stack(value)
    }
}

/// Child item of a stack. Stacks usually contain tracks, but OTIO allows
/// clips and gaps directly.
#[derive(Debug, Clone, PartialEq)]
pub enum StackChild {
    /// A track.
    Track(Track),
    /// A nested stack.
    Stack(Stack),
    /// A clip.
    Clip(Clip),
    /// A gap.
    Gap(Gap),
    /// A transition.
    Transition(Transition),
    /// A construct NinoCut does not interpret but preserves verbatim.
    Unsupported(UnsupportedChild),
}

impl From<Track> for StackChild {
    fn from(value: Track) -> Self {
        Self::Track(value)
    }
}

impl From<Stack> for StackChild {
    fn from(value: Stack) -> Self {
        Self::Stack(value)
    }
}

impl From<Clip> for StackChild {
    fn from(value: Clip) -> Self {
        Self::Clip(value)
    }
}

impl From<Gap> for StackChild {
    fn from(value: Gap) -> Self {
        Self::Gap(value)
    }
}

/// Raw JSON for an unrecognized child object.
#[derive(Debug, Clone, PartialEq)]
pub struct UnsupportedChild {
    /// Original `OTIO_SCHEMA` string.
    pub schema: String,
    /// Original JSON object, preserved for lossless export.
    pub raw: Value,
}

impl Serialize for TrackChild {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Clip(value) => value.serialize(serializer),
            Self::Gap(value) => value.serialize(serializer),
            Self::Transition(value) => value.serialize(serializer),
            Self::Stack(value) => value.serialize(serializer),
            Self::Unsupported(value) => value.raw.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for TrackChild {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let text = schema_text(&value).map_err(serde::de::Error::custom)?;
        if is_unknown_kind(text) {
            return Ok(Self::Unsupported(UnsupportedChild {
                schema: text.to_string(),
                raw: value,
            }));
        }
        let tag = SchemaTag::parse(text).map_err(serde::de::Error::custom)?;
        match tag.kind {
            SchemaKind::Clip => serde_json::from_value(value)
                .map(Self::Clip)
                .map_err(serde::de::Error::custom),
            SchemaKind::Gap => serde_json::from_value(value)
                .map(Self::Gap)
                .map_err(serde::de::Error::custom),
            SchemaKind::Transition => serde_json::from_value(value)
                .map(Self::Transition)
                .map_err(serde::de::Error::custom),
            SchemaKind::Stack => serde_json::from_value(value)
                .map(Self::Stack)
                .map_err(serde::de::Error::custom),
            _ => Ok(Self::Unsupported(UnsupportedChild {
                schema: text.to_string(),
                raw: value,
            })),
        }
    }
}

impl Serialize for StackChild {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Track(value) => value.serialize(serializer),
            Self::Stack(value) => value.serialize(serializer),
            Self::Clip(value) => value.serialize(serializer),
            Self::Gap(value) => value.serialize(serializer),
            Self::Transition(value) => value.serialize(serializer),
            Self::Unsupported(value) => value.raw.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for StackChild {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let text = schema_text(&value).map_err(serde::de::Error::custom)?;
        if is_unknown_kind(text) {
            return Ok(Self::Unsupported(UnsupportedChild {
                schema: text.to_string(),
                raw: value,
            }));
        }
        let tag = SchemaTag::parse(text).map_err(serde::de::Error::custom)?;
        match tag.kind {
            SchemaKind::Track => serde_json::from_value(value)
                .map(Self::Track)
                .map_err(serde::de::Error::custom),
            SchemaKind::Stack => serde_json::from_value(value)
                .map(Self::Stack)
                .map_err(serde::de::Error::custom),
            SchemaKind::Clip => serde_json::from_value(value)
                .map(Self::Clip)
                .map_err(serde::de::Error::custom),
            SchemaKind::Gap => serde_json::from_value(value)
                .map(Self::Gap)
                .map_err(serde::de::Error::custom),
            SchemaKind::Transition => serde_json::from_value(value)
                .map(Self::Transition)
                .map_err(serde::de::Error::custom),
            _ => Ok(Self::Unsupported(UnsupportedChild {
                schema: text.to_string(),
                raw: value,
            })),
        }
    }
}

fn schema_text(value: &Value) -> Result<&str, OtioError> {
    value.get("OTIO_SCHEMA").and_then(Value::as_str).ok_or_else(|| {
        OtioError::schema("child", "object is missing OTIO_SCHEMA")
    })
}

/// True when the tag names a schema kind this crate deliberately preserves raw.
fn is_unknown_kind(text: &str) -> bool {
    text.rsplit_once('.')
        .map(|(name, _)| SchemaKind::from_name(name).is_none())
        .unwrap_or(false)
}

/// A track containing clips, gaps, and transitions in playback order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    /// `Track.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Track name.
    #[serde(default)]
    pub name: String,
    /// Optional trim of the track content.
    #[serde(default)]
    pub source_range: Option<TimeRange>,
    /// Markers attached to the track.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Whether the track participates in playback.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// `Video` or `Audio`; other values are preserved with a warning.
    #[serde(default = "default_track_kind")]
    pub kind: String,
    /// Ordered children.
    #[serde(default)]
    pub children: Vec<TrackChild>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Track {
    /// Create an empty track of `kind`.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Track),
            metadata: Metadata::new(),
            name: name.into(),
            source_range: None,
            markers: Vec::new(),
            enabled: true,
            kind: kind.into(),
            children: Vec::new(),
            extra: Metadata::new(),
        }
    }

    /// Create a video track.
    #[must_use]
    pub fn video(name: impl Into<String>) -> Self {
        Self::new(name, "Video")
    }

    /// Create an audio track.
    #[must_use]
    pub fn audio(name: impl Into<String>) -> Self {
        Self::new(name, "Audio")
    }

    /// Set the children in playback order.
    #[must_use]
    pub fn with_children(mut self, children: Vec<TrackChild>) -> Self {
        self.children = children;
        self
    }

    /// Attach a marker.
    #[must_use]
    pub fn with_marker(mut self, marker: Marker) -> Self {
        self.markers.push(marker);
        self
    }

    /// True for video tracks.
    #[must_use]
    pub fn is_video(&self) -> bool {
        self.kind == "Video"
    }

    /// True for audio tracks.
    #[must_use]
    pub fn is_audio(&self) -> bool {
        self.kind == "Audio"
    }

    fn content_rate(&self) -> Option<f64> {
        self.source_range
            .map(|range| range.start_time.rate)
            .or_else(|| self.children.iter().find_map(|child| track_child_rate(child)))
    }

    /// Track duration. A track source range overrides the content duration.
    pub fn duration(&self) -> Result<RationalTime, OtioError> {
        if let Some(range) = self.source_range {
            return Ok(range.duration);
        }
        let rate = self.content_rate().unwrap_or(24.0);
        let mut cursor = RationalTime::zero(rate)?;
        for child in &self.children {
            if let TrackChild::Transition(_) = child {
                continue;
            }
            if let Some(duration) = track_child_duration(child)? {
                cursor = cursor.checked_add(duration.rescaled(rate)?)?;
            }
        }
        Ok(cursor)
    }

    /// Ordered placements in the track coordinate system.
    ///
    /// Transitions are placed at the cut point with zero duration; clips and
    /// gaps advance the cursor. Unknown children cannot be placed and advance
    /// no time.
    pub fn placements(&self) -> Result<Vec<Placement>, OtioError> {
        let rate = self.content_rate().unwrap_or(24.0);
        let mut cursor = RationalTime::zero(rate)?;
        let mut placements = Vec::with_capacity(self.children.len());
        for (index, child) in self.children.iter().enumerate() {
            let (kind, name) = match child {
                TrackChild::Clip(clip) => (PlacementKind::Clip, clip.name.clone()),
                TrackChild::Gap(gap) => (PlacementKind::Gap, gap.name.clone()),
                TrackChild::Transition(transition) => {
                    (PlacementKind::Transition, transition.name.clone())
                }
                TrackChild::Stack(stack) => (PlacementKind::Stack, stack.name.clone()),
                TrackChild::Unsupported(child) => {
                    (PlacementKind::Unsupported, child.schema.clone())
                }
            };
            let duration = match child {
                TrackChild::Transition(_) | TrackChild::Unsupported(_) => {
                    RationalTime::zero(rate)?
                }
                _ => track_child_duration(child)?
                    .map(|duration| duration.rescaled(rate))
                    .transpose()?
                    .unwrap_or(RationalTime::zero(rate)?),
            };
            placements.push(Placement {
                index,
                kind,
                name,
                start: cursor,
                duration,
            });
            if !matches!(
                kind,
                PlacementKind::Transition | PlacementKind::Unsupported
            ) {
                cursor = cursor.checked_add(duration)?;
            }
        }
        Ok(placements)
    }

    /// Frame numbers of all placements at `rate`.
    pub fn placement_frames(&self, rate: FrameRate) -> Result<Vec<FramePlacement>, OtioError> {
        let mut frames = Vec::new();
        for placement in self.placements()? {
            frames.push(FramePlacement {
                index: placement.index,
                kind: placement.kind,
                name: placement.name,
                start: placement.start.frame_index_round(rate)?,
                duration: placement.duration.frame_index_round(rate)?,
            });
        }
        Ok(frames)
    }
}

/// A stack of tracks, used as the timeline track container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stack {
    /// `Stack.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Stack name.
    #[serde(default)]
    pub name: String,
    /// Optional trim of the stack content.
    #[serde(default)]
    pub source_range: Option<TimeRange>,
    /// Markers attached to the stack.
    #[serde(default)]
    pub markers: Vec<Marker>,
    /// Whether the stack participates in playback.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Ordered children.
    #[serde(default)]
    pub children: Vec<StackChild>,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Stack {
    /// Create an empty stack.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Stack),
            metadata: Metadata::new(),
            name: name.into(),
            source_range: None,
            markers: Vec::new(),
            enabled: true,
            children: Vec::new(),
            extra: Metadata::new(),
        }
    }

    /// Set the children.
    #[must_use]
    pub fn with_children(mut self, children: Vec<StackChild>) -> Self {
        self.children = children;
        self
    }

    /// Attach a marker.
    #[must_use]
    pub fn with_marker(mut self, marker: Marker) -> Self {
        self.markers.push(marker);
        self
    }

    fn content_rate(&self) -> Option<f64> {
        self.source_range
            .map(|range| range.start_time.rate)
            .or_else(|| self.children.iter().find_map(stack_child_rate))
    }

    /// Stack duration. A stack source range overrides the content duration.
    pub fn duration(&self) -> Result<RationalTime, OtioError> {
        if let Some(range) = self.source_range {
            return Ok(range.duration);
        }
        let rate = self.content_rate().unwrap_or(24.0);
        let mut longest = RationalTime::zero(rate)?;
        for child in &self.children {
            if let Some(duration) = stack_child_duration(child)? {
                let duration = duration.rescaled(rate)?;
                if duration.value > longest.value {
                    longest = duration;
                }
            }
        }
        Ok(longest)
    }

    /// Tracks directly contained in the stack.
    pub fn tracks(&self) -> impl Iterator<Item = &Track> {
        self.children.iter().filter_map(|child| match child {
            StackChild::Track(track) => Some(track),
            _ => None,
        })
    }
}

/// Root OTIO timeline object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// `Timeline.1`
    #[serde(rename = "OTIO_SCHEMA")]
    pub schema: SchemaTag,
    /// OTIO metadata map.
    #[serde(default)]
    pub metadata: Metadata,
    /// Timeline name.
    #[serde(default)]
    pub name: String,
    /// Start time offset of the timeline.
    #[serde(default)]
    pub global_start_time: Option<RationalTime>,
    /// Track container.
    pub tracks: Stack,
    /// Unknown fields preserved verbatim.
    #[serde(flatten)]
    pub extra: Metadata,
}

impl Timeline {
    /// Create an empty timeline with a `tracks` stack.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            schema: SchemaTag::new(SchemaKind::Timeline),
            metadata: Metadata::new(),
            name: name.into(),
            global_start_time: None,
            tracks: Stack::new("tracks"),
            extra: Metadata::new(),
        }
    }

    /// Replace the track stack.
    #[must_use]
    pub fn with_tracks(mut self, tracks: Stack) -> Self {
        self.tracks = tracks;
        self
    }

    /// Set the global start time.
    #[must_use]
    pub fn with_global_start_time(mut self, start: RationalTime) -> Self {
        self.global_start_time = Some(start);
        self
    }

    /// Attach a timeline-level marker.
    #[must_use]
    pub fn with_marker(mut self, marker: Marker) -> Self {
        self.tracks.markers.push(marker);
        self
    }

    /// Timeline duration.
    pub fn duration(&self) -> Result<RationalTime, OtioError> {
        self.tracks.duration()
    }

    /// Timeline duration in frames at `rate`.
    pub fn duration_frames(&self, rate: FrameRate) -> Result<i64, OtioError> {
        self.duration()?.frame_index_round(rate)
    }

    /// Video tracks in stack order.
    pub fn video_tracks(&self) -> Vec<&Track> {
        self.tracks.tracks().filter(|track| track.is_video()).collect()
    }

    /// Audio tracks in stack order.
    pub fn audio_tracks(&self) -> Vec<&Track> {
        self.tracks.tracks().filter(|track| track.is_audio()).collect()
    }

    /// Read NinoCut metadata from the timeline.
    pub fn ninocut_metadata(&self) -> Result<Option<NinoCutMetadata>, OtioError> {
        metadata::read(&self.metadata)
    }

    /// Write NinoCut metadata to the timeline.
    pub fn set_ninocut_metadata(&mut self, value: &NinoCutMetadata) -> Result<(), OtioError> {
        metadata::write(&mut self.metadata, value)
    }
}

/// Kind of one placement in a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementKind {
    /// Clip.
    Clip,
    /// Gap.
    Gap,
    /// Transition.
    Transition,
    /// Nested stack.
    Stack,
    /// Unsupported child preserved verbatim.
    Unsupported,
}

/// Position and duration of one track child.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// Index in the track child list.
    pub index: usize,
    /// Child kind.
    pub kind: PlacementKind,
    /// Child name.
    pub name: String,
    /// Start time in the track coordinate system.
    pub start: RationalTime,
    /// Duration; zero for transitions and unsupported children.
    pub duration: RationalTime,
}

impl Placement {
    /// End time of the placement.
    pub fn end(&self) -> Result<RationalTime, OtioError> {
        self.start.checked_add(self.duration)
    }
}

/// Placement expressed in whole frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FramePlacement {
    /// Index in the track child list.
    pub index: usize,
    /// Child kind.
    pub kind: PlacementKind,
    /// Child name.
    pub name: String,
    /// First frame of the placement.
    pub start: i64,
    /// Duration in frames.
    pub duration: i64,
}

fn default_enabled() -> bool {
    true
}

fn default_track_kind() -> String {
    "Video".to_string()
}

fn track_child_rate(child: &TrackChild) -> Option<f64> {
    match child {
        TrackChild::Clip(clip) => clip.source_range.map(|range| range.start_time.rate),
        TrackChild::Gap(gap) => gap.source_range.map(|range| range.start_time.rate),
        TrackChild::Transition(transition) => Some(transition.in_offset.rate),
        TrackChild::Stack(stack) => stack.content_rate(),
        TrackChild::Unsupported(_) => None,
    }
}

fn track_child_duration(child: &TrackChild) -> Result<Option<RationalTime>, OtioError> {
    Ok(match child {
        TrackChild::Clip(clip) => clip.duration(),
        TrackChild::Gap(gap) => gap.duration(),
        TrackChild::Transition(transition) => Some(transition.duration()?),
        TrackChild::Stack(stack) => Some(stack.duration()?),
        TrackChild::Unsupported(_) => None,
    })
}

fn stack_child_rate(child: &StackChild) -> Option<f64> {
    match child {
        StackChild::Track(track) => track.source_range.map(|range| range.start_time.rate),
        StackChild::Stack(stack) => stack.content_rate(),
        StackChild::Clip(clip) => clip.source_range.map(|range| range.start_time.rate),
        StackChild::Gap(gap) => gap.source_range.map(|range| range.start_time.rate),
        StackChild::Transition(transition) => Some(transition.in_offset.rate),
        StackChild::Unsupported(_) => None,
    }
}

fn stack_child_duration(child: &StackChild) -> Result<Option<RationalTime>, OtioError> {
    Ok(match child {
        StackChild::Track(track) => Some(track.duration()?),
        StackChild::Stack(stack) => Some(stack.duration()?),
        StackChild::Clip(clip) => clip.duration(),
        StackChild::Gap(gap) => gap.duration(),
        StackChild::Transition(transition) => Some(transition.duration()?),
        StackChild::Unsupported(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Clip, Gap, Marker, PlacementKind, Stack, StackChild, Timeline, Track, TrackChild,
        Transition,
    };
    use crate::media::{ExternalReference, MediaReference};
    use crate::time::{RationalTime, TimeRange};
    use ninocut_core::FrameRate;

    fn range(start: f64, duration: f64, rate: f64) -> TimeRange {
        TimeRange::new(
            RationalTime::new(start, rate).unwrap(),
            RationalTime::new(duration, rate).unwrap(),
        )
        .unwrap()
    }

    fn frame_rate() -> FrameRate {
        FrameRate::new(24, 1).unwrap()
    }

    fn sample_track() -> Track {
        Track::video("V1").with_children(vec![
            TrackChild::Clip(
                Clip::new("intro")
                    .with_source_range(range(0.0, 24.0, 24.0))
                    .with_media_reference(MediaReference::External(ExternalReference::new(
                        "media/intro.mov",
                    ))),
            ),
            TrackChild::Gap(Gap::new("pause", range(0.0, 12.0, 24.0))),
            TrackChild::Transition(Transition::new(
                "SMPTE_Dissolve",
                RationalTime::new(6.0, 24.0).unwrap(),
                RationalTime::new(6.0, 24.0).unwrap(),
            )),
            TrackChild::Clip(Clip::new("outro").with_source_range(range(0.0, 48.0, 24.0))),
        ])
    }

    #[test]
    fn track_duration_excludes_transitions() {
        let track = sample_track();
        assert_eq!(track.duration().unwrap().value, 84.0);
        let timeline = Timeline::new("demo").with_tracks(
            Stack::new("tracks").with_children(vec![StackChild::Track(track)]),
        );
        assert_eq!(timeline.duration().unwrap().value, 84.0);
        assert_eq!(timeline.duration_frames(frame_rate()).unwrap(), 84);
    }

    #[test]
    fn placements_advance_by_exact_durations() {
        let placements = sample_track().placements().unwrap();
        assert_eq!(placements.len(), 4);
        assert_eq!(placements[0].kind, PlacementKind::Clip);
        assert_eq!(placements[0].start.value, 0.0);
        assert_eq!(placements[0].duration.value, 24.0);
        assert_eq!(placements[1].kind, PlacementKind::Gap);
        assert_eq!(placements[1].start.value, 24.0);
        assert_eq!(placements[2].kind, PlacementKind::Transition);
        assert_eq!(placements[2].start.value, 36.0);
        assert_eq!(placements[2].duration.value, 0.0);
        assert_eq!(placements[3].start.value, 36.0);
        assert_eq!(placements[3].duration.value, 48.0);
        assert_eq!(placements[3].end().unwrap().value, 84.0);

        let frames = sample_track().placement_frames(frame_rate()).unwrap();
        assert_eq!(frames[0].start, 0);
        assert_eq!(frames[1].start, 24);
        assert_eq!(frames[2].start, 36);
        assert_eq!(frames[3].start, 36);
        assert_eq!(frames[3].duration, 48);
    }

    #[test]
    fn markers_and_metadata_attach_to_items() {
        let marker = Marker::new("hit", range(6.0, 0.0, 24.0)).with_color("RED");
        let timeline = Timeline::new("demo").with_marker(marker.clone());
        assert_eq!(timeline.tracks.markers, vec![marker]);
        let value = crate::metadata::NinoCutMetadata {
            scene_object_id: Some("scene:1".to_string()),
            stable_id: None,
            source: Some("ninocut".to_string()),
        };
        let mut timeline = timeline;
        timeline.set_ninocut_metadata(&value).unwrap();
        assert_eq!(timeline.ninocut_metadata().unwrap(), Some(value));
    }

    #[test]
    fn tracks_are_classified_by_kind() {
        let timeline = Timeline::new("demo").with_tracks(
            Stack::new("tracks").with_children(vec![
                StackChild::Track(Track::video("V1")),
                StackChild::Track(Track::audio("A1")),
                StackChild::Track(Track::video("V2")),
            ]),
        );
        assert_eq!(timeline.video_tracks().len(), 2);
        assert_eq!(timeline.audio_tracks().len(), 1);
    }

    #[test]
    fn nested_stack_duration_propagates() {
        let inner = Stack::new("inner").with_children(vec![StackChild::Track(
            Track::video("V").with_children(vec![TrackChild::Clip(
                Clip::new("c").with_source_range(range(0.0, 30.0, 24.0)),
            )]),
        )]);
        let track = Track::video("V").with_children(vec![TrackChild::Stack(inner)]);
        assert_eq!(track.duration().unwrap().value, 30.0);
    }
}