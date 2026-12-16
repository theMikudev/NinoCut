//! Conversion between OTIO documents and the NinoCut timeline model.
//!
//! The OTIO document is the interchange form; [`ninocut_anim::Timeline`] is
//! what the engine plays. This module maps one to the other while keeping every
//! time value rational: each OTIO `RationalTime` is converted through its exact
//! decimal fraction into a `Time` in seconds, and placement is accumulated with
//! checked rational addition. No floating-point seconds ever reach the timeline.
//!
//! Conversion is deterministic and lossy where the models differ. Anything that
//! cannot be represented is reported with a structured [`OtioWarning`] instead
//! of being dropped silently. The main simplifications are:
//!
//! - Gaps become empty time; gap markers are hoisted onto the timeline.
//! - Nested stacks are flattened onto the host track by taking the first
//!   compatible layer in document order; other layers are reported.
//! - Track and stack `source_range` trims are ignored with a warning.
//! - Clip markers are moved into timeline coordinates; their duration is lost.
//! - Transitions longer than their clip are shortened; a clip's incoming
//!   transition takes priority when both edges do not fit.
//! - Attached effects, disabled clips, and zero-length clips are reported and
//!   skipped while their time is preserved.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use ninocut_anim::{
    ClipId, ClipKind, Marker as AnimMarker, Timeline as AnimTimeline, TimelineClip, Track, TrackId,
    TrackKind, Transition as AnimTransition, TransitionKind,
};
use ninocut_core::{AssetId, FrameRate, Time};
use serde_json::Value;

use crate::error::OtioError;
use crate::io::{validate_timeline, OtioWarning, WarningCode};
use crate::items::{
    Clip, Marker, Stack, StackChild, Timeline, Track as OtioTrack, TrackChild,
    Transition as OtioTransition,
};
use crate::media::MediaReference;
use crate::metadata::{Metadata, NinoCutMetadata, NAMESPACE};
use crate::time::{fraction_from_f64, RationalTime};

/// Maximum byte length accepted by `AssetId`, `ClipId`, and `TrackId`.
const MAX_IDENTIFIER_LEN: usize = 128;

/// Default rate used when the document exposes no rate at all.
const FALLBACK_FPS: (u32, u32) = (24, 1);

/// Largest denominator tried when a rate is not exactly representable.
const MAX_APPROXIMATE_DENOMINATOR: u32 = 1001;

/// Largest relative error accepted for an approximated frame rate.
const APPROXIMATE_RATE_TOLERANCE: f64 = 1.0e-6;

/// A NinoCut timeline plus everything that could not be mapped exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineImport {
    /// Converted timeline. It has been validated.
    pub timeline: AnimTimeline,
    /// Warnings in document order, followed by conversion warnings.
    pub warnings: Vec<OtioWarning>,
    /// Asset identifiers mapped to the media target they were produced from.
    /// Use this to resolve project assets without re-sanitizing URLs.
    pub assets: BTreeMap<AssetId, String>,
}

/// An OTIO document plus everything that could not be mapped exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineExport {
    /// Converted OTIO document.
    pub timeline: Timeline,
    /// Warnings in conversion order.
    pub warnings: Vec<OtioWarning>,
}

/// Convert an OTIO timeline into a NinoCut anim timeline.
///
/// The returned timeline is validated, and its duration covers every clip,
/// gap, nested stack, and marker so nothing lies outside it.
pub fn to_timeline(document: &Timeline) -> Result<TimelineImport, OtioError> {
    let mut warnings = validate_timeline(document)?;
    if let Some(start) = document.global_start_time {
        if start.value != 0.0 {
            warnings.push(OtioWarning::new(
                WarningCode::TrimIgnored,
                "timeline.global_start_time",
                "non-zero global start time is not representable; item times are used as-is",
            ));
        }
    }
    let frame_rate = infer_frame_rate(document, &mut warnings)?;
    let mut converter = Converter::new(warnings);
    let tracks = converter.convert_stack(&document.tracks, "timeline.tracks", Time::ZERO)?;
    let mut markers = converter.markers;
    markers.sort_by(|left, right| compare_time(left.time, right.time));
    let mut duration = converter.content_end;
    for marker in &markers {
        if compare_time(marker.time, duration) == Ordering::Greater {
            duration = marker.time;
        }
    }
    let mut timeline = AnimTimeline::new(frame_rate, duration)
        .map_err(|error| OtioError::value("timeline", error.to_string()))?;
    timeline.tracks = tracks;
    timeline.markers = markers;
    if let Some(in_point) = read_extra_time(&document.metadata, "in_point") {
        if in_point.numerator >= 0 && compare_time(in_point, duration) != Ordering::Greater {
            timeline.in_point = Some(in_point);
        } else {
            converter.warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                "metadata.ninocut.in_point",
                "stored in point lies outside the timeline; ignored",
            ));
        }
    }
    if let Some(out_point) = read_extra_time(&document.metadata, "out_point") {
        if out_point.numerator >= 0 && compare_time(out_point, duration) != Ordering::Greater {
            timeline.out_point = Some(out_point);
        } else {
            converter.warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                "metadata.ninocut.out_point",
                "stored out point lies outside the timeline; ignored",
            ));
        }
    }
    if let (Some(in_point), Some(out_point)) = (timeline.in_point, timeline.out_point) {
        if compare_time(in_point, out_point) == Ordering::Greater {
            timeline.in_point = None;
            timeline.out_point = None;
            converter.warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                "metadata.ninocut",
                "stored in point lies after the out point; both were ignored",
            ));
        }
    }
    timeline
        .validate()
        .map_err(|error| OtioError::value("timeline", error.to_string()))?;
    let assets = converter
        .assets
        .by_target
        .iter()
        .map(|(target, id)| (id.clone(), target.clone()))
        .collect();
    Ok(TimelineImport {
        timeline,
        warnings: converter.warnings,
        assets,
    })
}

/// Convert a NinoCut anim timeline into an OTIO document.
///
/// `media` maps asset identifiers to the target URL written into the OTIO media
/// reference. Assets missing from the map are written as a relative target
/// equal to the asset identifier. NinoCut-only properties (stable IDs, clip
/// kind, speed, source out point, in/out points) are stored under the
/// `ninocut` metadata namespace so [`to_timeline`] can restore them.
pub fn from_timeline(
    timeline: &AnimTimeline,
    media: &BTreeMap<AssetId, String>,
) -> Result<TimelineExport, OtioError> {
    timeline
        .validate()
        .map_err(|error| OtioError::value("timeline", error.to_string()))?;
    let rate = timeline.frame_rate.fps();
    let mut converter = Exporter::new(rate, timeline.duration, media);
    let mut stack_children = Vec::with_capacity(timeline.tracks.len());
    for track in &timeline.tracks {
        stack_children.push(StackChild::Track(converter.track(track)?));
    }
    let mut stack = Stack::new("tracks").with_children(stack_children);
    for marker in &timeline.markers {
        stack.markers.push(converter.marker(marker)?);
    }
    let mut document = Timeline::new("NinoCut timeline").with_tracks(stack);
    document.global_start_time = Some(converter.exact_time(Time::ZERO, "timeline.global_start_time")?);
    let stable = NinoCutMetadata {
        scene_object_id: None,
        stable_id: None,
        source: Some("ninocut".to_owned()),
    };
    document.set_ninocut_metadata(&stable)?;
    if let Some(in_point) = timeline.in_point {
        write_extra(&mut document.metadata, "in_point", &time_value(in_point))?;
    }
    if let Some(out_point) = timeline.out_point {
        write_extra(&mut document.metadata, "out_point", &time_value(out_point))?;
    }
    Ok(TimelineExport {
        timeline: document,
        warnings: converter.warnings,
    })
}

// ---------------------------------------------------------------------------
// Identifier mapping
// ---------------------------------------------------------------------------

/// Deterministically sanitize a raw name into the ID character set.
///
/// Invalid characters and runs of them become a single `-`; runs of two or more
/// dots become `-` because identifiers reject `..`.
fn sanitize_component(raw: &str) -> String {
    let mut sanitized = String::with_capacity(raw.len());
    let mut previous_was_invalid = false;
    for character in raw.chars() {
        let allowed =
            character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | ':' | '-');
        if allowed {
            sanitized.push(character);
            previous_was_invalid = false;
        } else if !previous_was_invalid {
            sanitized.push('-');
            previous_was_invalid = true;
        }
    }
    while sanitized.contains("..") {
        sanitized = sanitized.replace("..", "-");
    }
    while sanitized.contains("--") {
        sanitized = sanitized.replace("--", "-");
    }
    sanitized
}

fn truncate_identifier(value: &str) -> String {
    if value.len() <= MAX_IDENTIFIER_LEN {
        value.to_owned()
    } else {
        value[..MAX_IDENTIFIER_LEN].to_owned()
    }
}

/// Allocates unique identifiers without consulting hash-map order.
struct IdAllocator {
    used: BTreeSet<String>,
}

impl IdAllocator {
    fn new() -> Self {
        Self {
            used: BTreeSet::new(),
        }
    }

    /// Reserve an identifier carried by document metadata.
    fn reserve(&mut self, value: &str) -> Option<String> {
        if self.used.contains(value) {
            return None;
        }
        self.used.insert(value.to_owned());
        Some(value.to_owned())
    }

    /// Derive a unique identifier from `raw` and `prefix`.
    fn allocate(&mut self, prefix: &str, raw: &str) -> String {
        let body = sanitize_component(raw);
        let base = if body.is_empty() {
            format!("{prefix}:unnamed")
        } else {
            format!("{prefix}:{body}")
        };
        let base = truncate_identifier(&base);
        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while self.used.contains(&candidate) {
            candidate = truncate_identifier(&format!("{base}-{suffix}"));
            suffix = suffix.saturating_add(1);
        }
        self.used.insert(candidate.clone());
        candidate
    }
}

/// Maps media targets to asset identifiers, reusing one ID per distinct target.
struct AssetAllocator {
    used: BTreeSet<String>,
    by_target: BTreeMap<String, AssetId>,
}

impl AssetAllocator {
    fn new() -> Self {
        Self {
            used: BTreeSet::new(),
            by_target: BTreeMap::new(),
        }
    }

    /// Reuse an asset identifier carried by NinoCut metadata.
    fn reused(&mut self, value: &str, path: &str) -> Result<AssetId, OtioError> {
        let id = AssetId::new(value).map_err(|error| OtioError::value(path, error.to_string()))?;
        self.used.insert(id.as_str().to_owned());
        Ok(id)
    }

    fn for_target(
        &mut self,
        raw: &str,
        path: &str,
        warnings: &mut Vec<OtioWarning>,
    ) -> Result<AssetId, OtioError> {
        if let Some(id) = self.by_target.get(raw) {
            return Ok(id.clone());
        }
        let sanitized = sanitize_component(raw);
        let base = if sanitized.is_empty() {
            "otio:unnamed".to_owned()
        } else if sanitized.starts_with("otio:") {
            sanitized
        } else {
            format!("otio:{sanitized}")
        };
        let base = truncate_identifier(&base);
        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while self.used.contains(&candidate) {
            candidate = truncate_identifier(&format!("{base}-{suffix}"));
            suffix = suffix.saturating_add(1);
        }
        if candidate != base {
            warnings.push(OtioWarning::new(
                WarningCode::AssetCollision,
                path,
                format!("asset identifier `{base}` is already in use; assigned `{candidate}`"),
            ));
        }
        let id = AssetId::new(&candidate)
            .map_err(|error| OtioError::value(path, error.to_string()))?;
        self.used.insert(candidate);
        self.by_target.insert(raw.to_owned(), id.clone());
        Ok(id)
    }
}

// ---------------------------------------------------------------------------
// Exact rational-time helpers
// ---------------------------------------------------------------------------

fn compare_time(left: Time, right: Time) -> Ordering {
    let left_denominator = i128::from(left.denominator);
    let right_denominator = i128::from(right.denominator);
    if left_denominator != 0 && right_denominator != 0 {
        return (i128::from(left.numerator) * right_denominator)
            .cmp(&(i128::from(right.numerator) * left_denominator));
    }
    left.numerator
        .cmp(&right.numerator)
        .then(left.denominator.cmp(&right.denominator))
}

fn max_time(left: Time, right: Time) -> Time {
    if compare_time(left, right) == Ordering::Less {
        right
    } else {
        left
    }
}

fn add_time(left: Time, right: Time, path: &str) -> Result<Time, OtioError> {
    left.checked_add(right)
        .ok_or_else(|| OtioError::time(path, "time addition overflows"))
}

fn subtract_time(left: Time, right: Time, path: &str) -> Result<Time, OtioError> {
    left.checked_sub(right)
        .ok_or_else(|| OtioError::time(path, "time subtraction overflows"))
}

fn seconds_of(time: RationalTime, path: &str) -> Result<Time, OtioError> {
    time.seconds().map_err(|_| {
        OtioError::time(
            path,
            "time cannot be represented as an exact NinoCut rational value",
        )
    })
}

fn is_zero(time: Time) -> bool {
    time.numerator == 0
}

// ---------------------------------------------------------------------------
// Frame-rate inference
// ---------------------------------------------------------------------------

/// Pick the timeline frame rate from the first rate the document exposes.
///
/// OTIO stores a rate on every time value but no timeline-level rate, so the
/// first rate in document order is used: global start time, then the track
/// stack and its children. A rate that is not exactly an integer fraction is
/// approximated with a denominator of at most 1001 (covering NTSC rates) and
/// reported. A document with no timed content falls back to 24 fps and reports
/// [`WarningCode::MissingRate`].
fn infer_frame_rate(
    document: &Timeline,
    warnings: &mut Vec<OtioWarning>,
) -> Result<FrameRate, OtioError> {
    let rate = document
        .global_start_time
        .map(|start| start.rate)
        .or_else(|| first_stack_rate(&document.tracks));
    let Some(rate) = rate else {
        warnings.push(OtioWarning::new(
            WarningCode::MissingRate,
            "timeline",
            "document exposes no rate; the timeline uses 24 fps for frame indexing",
        ));
        return fallback_rate();
    };
    if let Some((numerator, denominator)) = exact_rate_terms(rate) {
        return FrameRate::new(numerator, denominator)
            .map_err(|error| OtioError::value("timeline.frame_rate", error.to_string()));
    }
    match approximate_rate_terms(rate) {
        Some((numerator, denominator)) => {
            warnings.push(OtioWarning::new(
                WarningCode::RateApproximated,
                "timeline",
                format!(
                    "rate {rate} is not an exact integer frame rate; using {numerator}/{denominator} for frame indexing"
                ),
            ));
            FrameRate::new(numerator, denominator)
                .map_err(|error| OtioError::value("timeline.frame_rate", error.to_string()))
        }
        None => {
            warnings.push(OtioWarning::new(
                WarningCode::RateApproximated,
                "timeline",
                format!("rate {rate} has no usable frame rate; using 24 fps"),
            ));
            fallback_rate()
        }
    }
}

fn fallback_rate() -> Result<FrameRate, OtioError> {
    FrameRate::new(FALLBACK_FPS.0, FALLBACK_FPS.1)
        .map_err(|error| OtioError::value("timeline.frame_rate", error.to_string()))
}

fn exact_rate_terms(rate: f64) -> Option<(u32, u32)> {
    let (numerator, denominator) = fraction_from_f64(rate, "timeline.frame_rate").ok()?;
    if numerator <= 0 || denominator <= 0 {
        return None;
    }
    Some((
        u32::try_from(numerator).ok()?,
        u32::try_from(denominator).ok()?,
    ))
}

fn approximate_rate_terms(rate: f64) -> Option<(u32, u32)> {
    if !rate.is_finite() || rate <= 0.0 {
        return None;
    }
    let mut best: Option<(u32, u32, f64)> = None;
    for denominator in 1..=MAX_APPROXIMATE_DENOMINATOR {
        let scaled = (rate * f64::from(denominator)).round();
        if scaled < 1.0 || scaled > f64::from(u32::MAX) {
            continue;
        }
        // `scaled` is finite and inside the u32 range, so the cast is lossless.
        let numerator = scaled as u32;
        let candidate = f64::from(numerator) / f64::from(denominator);
        let error = (candidate - rate).abs() / rate;
        if best.map_or(true, |(_, _, best_error)| error < best_error) {
            best = Some((numerator, denominator, error));
        }
    }
    match best {
        Some((numerator, denominator, error)) if error <= APPROXIMATE_RATE_TOLERANCE => {
            Some((numerator, denominator))
        }
        _ => None,
    }
}

fn first_stack_rate(stack: &Stack) -> Option<f64> {
    if let Some(range) = stack.source_range {
        return Some(range.start_time.rate);
    }
    stack.children.iter().find_map(|child| match child {
        StackChild::Track(track) => first_track_rate(track),
        StackChild::Stack(nested) => first_stack_rate(nested),
        StackChild::Clip(clip) => first_clip_rate(clip),
        StackChild::Gap(gap) => gap.source_range.map(|range| range.start_time.rate),
        StackChild::Transition(transition) => Some(transition.in_offset.rate),
        StackChild::Unsupported(_) => None,
    })
}

fn first_track_rate(track: &OtioTrack) -> Option<f64> {
    if let Some(range) = track.source_range {
        return Some(range.start_time.rate);
    }
    track.children.iter().find_map(|child| match child {
        TrackChild::Clip(clip) => first_clip_rate(clip),
        TrackChild::Gap(gap) => gap.source_range.map(|range| range.start_time.rate),
        TrackChild::Transition(transition) => Some(transition.in_offset.rate),
        TrackChild::Stack(stack) => first_stack_rate(stack),
        TrackChild::Unsupported(_) => None,
    })
}

fn first_clip_rate(clip: &Clip) -> Option<f64> {
    clip.source_range
        .map(|range| range.start_time.rate)
        .or_else(|| {
            clip.media_reference
                .as_ref()
                .and_then(MediaReference::available_range)
                .map(|range| range.start_time.rate)
        })
}

// ---------------------------------------------------------------------------
// NinoCut metadata extensions
// ---------------------------------------------------------------------------

fn read_extra<'a>(metadata: &'a Metadata, key: &str) -> Option<&'a Value> {
    metadata
        .get(NAMESPACE)
        .and_then(Value::as_object)
        .and_then(|object| object.get(key))
}

fn read_extra_string(metadata: &Metadata, key: &str) -> Option<String> {
    read_extra(metadata, key)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn read_extra_bool(metadata: &Metadata, key: &str) -> Option<bool> {
    read_extra(metadata, key).and_then(Value::as_bool)
}

fn read_extra_time(metadata: &Metadata, key: &str) -> Option<Time> {
    let values = read_extra(metadata, key)?.as_array()?;
    if values.len() != 2 {
        return None;
    }
    let numerator = values.first()?.as_i64()?;
    let denominator = values.get(1)?.as_i64()?;
    Time::new(numerator, denominator).ok()
}

fn time_value(time: Time) -> Value {
    Value::Array(vec![
        Value::from(time.numerator),
        Value::from(time.denominator),
    ])
}

fn write_extra(metadata: &mut Metadata, key: &str, value: &Value) -> Result<(), OtioError> {
    let Some(Value::Object(object)) = metadata.get_mut(NAMESPACE) else {
        return Err(OtioError::value(
            format!("metadata.{NAMESPACE}"),
            "NinoCut metadata namespace is not an object",
        ));
    };
    object.insert(key.to_owned(), value.clone());
    Ok(())
}
// ---------------------------------------------------------------------------
// OTIO -> NinoCut
// ---------------------------------------------------------------------------

struct ConvertedClip {
    clip: Option<TimelineClip>,
    end: Time,
}

struct Converter {
    warnings: Vec<OtioWarning>,
    assets: AssetAllocator,
    track_ids: IdAllocator,
    clip_ids: IdAllocator,
    markers: Vec<AnimMarker>,
    content_end: Time,
}

impl Converter {
    fn new(warnings: Vec<OtioWarning>) -> Self {
        Self {
            warnings,
            assets: AssetAllocator::new(),
            track_ids: IdAllocator::new(),
            clip_ids: IdAllocator::new(),
            markers: Vec::new(),
            content_end: Time::ZERO,
        }
    }

    fn warn(&mut self, code: WarningCode, path: &str, message: impl Into<String>) {
        self.warnings
            .push(OtioWarning::new(code, path, message));
    }

    fn convert_stack(
        &mut self,
        stack: &Stack,
        path: &str,
        offset: Time,
    ) -> Result<Vec<Track>, OtioError> {
        if stack.source_range.is_some() {
            self.warn(
                WarningCode::TrimIgnored,
                path,
                "stack source_range trim is not representable and was ignored",
            );
        }
        self.add_markers(&stack.markers, path, offset, None, None)?;
        let mut tracks = Vec::new();
        for (index, child) in stack.children.iter().enumerate() {
            let child_path = format!("{path}.children[{index}]");
            match child {
                StackChild::Track(track) => {
                    if let Some(track) = self.convert_track(track, &child_path)? {
                        tracks.push(track);
                    }
                }
                StackChild::Stack(nested) => {
                    self.warn(
                        WarningCode::NestedStackFlattened,
                        &child_path,
                        format!(
                            "nested stack `{}` was flattened into the timeline tracks",
                            nested.name
                        ),
                    );
                    tracks.extend(self.convert_stack(nested, &child_path, offset)?);
                }
                StackChild::Clip(clip) => {
                    self.warn(
                        WarningCode::NestedStackFlattened,
                        &child_path,
                        format!(
                            "clip `{}` sits directly in a stack and became its own video track",
                            clip.name
                        ),
                    );
                    let name = if clip.name.is_empty() {
                        stack.name.clone()
                    } else {
                        clip.name.clone()
                    };
                    let kind = TrackKind::Video;
                    let id = self.track_identifier(None, &name, &child_path)?;
                    let mut track = Track::new(id, name, kind);
                    let outcome =
                        self.convert_clip(clip, kind, offset, &child_path, None, None)?;
                    if let Some(converted) = outcome.clip {
                        track.clips.push(converted);
                    }
                    self.content_end = max_time(self.content_end, outcome.end);
                    tracks.push(track);
                }
                StackChild::Gap(gap) => {
                    let (origin, duration) = self.span_of(gap.source_range, &child_path)?;
                    self.add_markers(
                        &gap.markers,
                        &child_path,
                        offset,
                        Some(origin),
                        Some(duration),
                    )?;
                    let end = add_time(offset, duration, &child_path)?;
                    self.content_end = max_time(self.content_end, end);
                }
                StackChild::Transition(_) | StackChild::Unsupported(_) => {
                    // \`validate_timeline\` already reported both constructs.
                }
            }
        }
        Ok(tracks)
    }

    fn convert_track(
        &mut self,
        track: &OtioTrack,
        path: &str,
    ) -> Result<Option<Track>, OtioError> {
        let Some(kind) = track_kind_import(&track.kind) else {
            self.warn(
                WarningCode::UnknownTrackKind,
                path,
                format!(
                    "track kind `{}` is not supported; the whole track was skipped",
                    track.kind
                ),
            );
            return Ok(None);
        };
        if track.source_range.is_some() {
            self.warn(
                WarningCode::TrimIgnored,
                path,
                "track source_range trim is not representable and was ignored",
            );
        }
        let id = self.track_identifier(Some(&track.metadata), &track.name, path)?;
        let mut converted = Track::new(id, track.name.clone(), kind);
        converted.muted = !track.enabled;
        converted.locked = read_extra_bool(&track.metadata, "locked").unwrap_or(false);
        let end = self.convert_track_children(
            &track.children,
            kind,
            Time::ZERO,
            path,
            &mut converted.clips,
        )?;
        self.content_end = max_time(self.content_end, end);
        self.add_markers(&track.markers, path, Time::ZERO, None, None)?;
        Ok(Some(converted))
    }

    fn convert_track_children(
        &mut self,
        children: &[TrackChild],
        kind: TrackKind,
        start: Time,
        path: &str,
        clips: &mut Vec<TimelineClip>,
    ) -> Result<Time, OtioError> {
        let mut cursor = start;
        for (index, child) in children.iter().enumerate() {
            let child_path = format!("{path}.children[{index}]");
            match child {
                TrackChild::Transition(_) => {
                    // Transitions are applied to the clips on either side.
                }
                TrackChild::Clip(clip) => {
                    let incoming =
                        self.transition_neighbour(children, index, true, &child_path)?;
                    let outgoing =
                        self.transition_neighbour(children, index, false, &child_path)?;
                    let outcome =
                        self.convert_clip(clip, kind, cursor, &child_path, incoming, outgoing)?;
                    if let Some(converted) = outcome.clip {
                        clips.push(converted);
                    }
                    cursor = outcome.end;
                }
                TrackChild::Gap(gap) => {
                    if let Some(TrackChild::Transition(transition)) =
                        index.checked_sub(1).and_then(|previous| children.get(previous))
                    {
                        if transition.in_offset.value > 0.0 {
                            self.warn(
                                WarningCode::TransitionAtBoundary,
                                &child_path,
                                "transition before a gap has no clip to attach its in_offset to",
                            );
                        }
                    }
                    if let Some(TrackChild::Transition(transition)) = children.get(index + 1) {
                        if transition.out_offset.value > 0.0 {
                            self.warn(
                                WarningCode::TransitionAtBoundary,
                                &child_path,
                                "transition after a gap has no clip to attach its out_offset to",
                            );
                        }
                    }
                    let (origin, duration) = self.gap_span(gap, &child_path)?;
                    self.add_markers(
                        &gap.markers,
                        &child_path,
                        cursor,
                        Some(origin),
                        Some(duration),
                    )?;
                    cursor = add_time(cursor, duration, &child_path)?;
                }
                TrackChild::Stack(stack) => {
                    if let Some(TrackChild::Transition(transition)) =
                        index.checked_sub(1).and_then(|previous| children.get(previous))
                    {
                        if transition.in_offset.value > 0.0 {
                            self.warn(
                                WarningCode::TransitionAtBoundary,
                                &child_path,
                                "transition before a nested stack has no clip to attach its in_offset to",
                            );
                        }
                    }
                    if let Some(TrackChild::Transition(transition)) = children.get(index + 1) {
                        if transition.out_offset.value > 0.0 {
                            self.warn(
                                WarningCode::TransitionAtBoundary,
                                &child_path,
                                "transition after a nested stack has no clip to attach its out_offset to",
                            );
                        }
                    }
                    let declared = stack.duration()?;
                    let declared = seconds_of(declared, &child_path)?;
                    let nested_end =
                        self.convert_nested_stack(stack, kind, cursor, &child_path, clips)?;
                    let declared_end = add_time(cursor, declared, &child_path)?;
                    cursor = max_time(nested_end, declared_end);
                }
                TrackChild::Unsupported(_) => {
                    // \`validate_timeline\` reported it; it occupies no time.
                }
            }
            self.content_end = max_time(self.content_end, cursor);
        }
        Ok(cursor)
    }

    /// Flatten a stack nested inside a track onto the host track.
    ///
    /// A stack composites its children in parallel. The first compatible,
    /// enabled layer in document order is inlined from `start`; every other
    /// layer is reported as skipped. The caller advances the cursor by at least
    /// the nested stack's declared duration, so surrounding clips keep their
    /// placement.
    fn convert_nested_stack(
        &mut self,
        stack: &Stack,
        host: TrackKind,
        start: Time,
        path: &str,
        clips: &mut Vec<TimelineClip>,
    ) -> Result<Time, OtioError> {
        if stack.source_range.is_some() {
            self.warn(
                WarningCode::TrimIgnored,
                path,
                "nested stack source_range trim is not representable and was ignored",
            );
        }
        self.add_markers(&stack.markers, path, start, None, None)?;
        self.warn(
            WarningCode::NestedStackFlattened,
            path,
            format!(
                "nested stack `{}` was flattened onto the {} track",
                stack.name,
                host.label()
            ),
        );
        let mut cursor = start;
        let mut chosen = false;
        for (index, child) in stack.children.iter().enumerate() {
            let child_path = format!("{path}.children[{index}]");
            if chosen {
                self.warn(
                    WarningCode::NestedTrackSkipped,
                    &child_path,
                    "parallel layer was not inlined because another layer was chosen first",
                );
                continue;
            }
            match child {
                StackChild::Track(track)
                    if track_kind_import(&track.kind).is_some_and(|kind| kind == host)
                        && track.enabled =>
                {
                    if track.source_range.is_some() {
                        self.warn(
                            WarningCode::TrimIgnored,
                            &child_path,
                            "track source_range trim is not representable and was ignored",
                        );
                    }
                    cursor = self.convert_track_children(
                        &track.children,
                        host,
                        start,
                        &child_path,
                        clips,
                    )?;
                    chosen = true;
                }
                StackChild::Track(_) => {
                    self.warn(
                        WarningCode::NestedTrackSkipped,
                        &child_path,
                        "nested track is disabled or of another kind and was skipped",
                    );
                }
                StackChild::Clip(clip) => {
                    let outcome =
                        self.convert_clip(clip, host, start, &child_path, None, None)?;
                    if let Some(converted) = outcome.clip {
                        clips.push(converted);
                    }
                    cursor = max_time(cursor, outcome.end);
                    chosen = true;
                }
                StackChild::Stack(nested) => {
                    let nested_end = self.convert_nested_stack(
                        nested,
                        host,
                        start,
                        &child_path,
                        clips,
                    )?;
                    cursor = max_time(cursor, nested_end);
                    chosen = true;
                }
                StackChild::Gap(_) | StackChild::Transition(_) | StackChild::Unsupported(_) => {
                    self.warn(
                        WarningCode::NestedTrackSkipped,
                        &child_path,
                        "layer is not a compatible timed track and was skipped",
                    );
                }
            }
        }
        self.content_end = max_time(self.content_end, cursor);
        Ok(cursor)
    }

    fn convert_clip(
        &mut self,
        clip: &Clip,
        track_kind: TrackKind,
        start: Time,
        path: &str,
        incoming: Option<(TransitionKind, Time)>,
        outgoing: Option<(TransitionKind, Time)>,
    ) -> Result<ConvertedClip, OtioError> {
        let (wire_in, wire_duration) = match clip.source_range {
            Some(range) => (
                seconds_of(range.start_time, path)?,
                seconds_of(range.duration, path)?,
            ),
            None => match clip.media_reference.as_ref().and_then(MediaReference::available_range) {
                Some(range) => (
                    seconds_of(range.start_time, path)?,
                    seconds_of(range.duration, path)?,
                ),
                None => (Time::ZERO, Time::ZERO),
            },
        };
        let frame_duration = read_extra_time(&clip.metadata, "duration");
        let duration = self.valid_positive_extra(frame_duration, path).unwrap_or(wire_duration);
        let frame_in = read_extra_time(&clip.metadata, "source_in");
        let source_in = self.valid_non_negative_extra(frame_in, path).unwrap_or(wire_in);
        let end = add_time(start, duration, path)?;
        self.content_end = max_time(self.content_end, end);

        if !clip.enabled {
            self.warn(
                WarningCode::DisabledItem,
                path,
                format!("clip `{}` is disabled; skipped", clip.name),
            );
            return Ok(ConvertedClip { clip: None, end });
        }
        if is_zero(duration) {
            self.warn(
                WarningCode::ZeroDurationClip,
                path,
                format!("clip `{}` has zero duration; skipped", clip.name),
            );
            return Ok(ConvertedClip { clip: None, end });
        }

        let kind = clip_kind_import(clip, track_kind, path, &mut self.warnings);
        if !track_kind.accepts(kind) {
            self.warn(
                WarningCode::UnsupportedChild,
                path,
                format!(
                    "clip `{}` maps to {} but the track only accepts {} clips; skipped",
                    clip.name,
                    clip_kind_label(kind),
                    track_kind.label()
                ),
            );
            return Ok(ConvertedClip { clip: None, end });
        }
        let asset = self.clip_asset(clip, path)?;
        if kind.is_media() && asset.is_none() {
            self.warn(
                WarningCode::MissingAsset,
                path,
                format!(
                    "clip `{}` has no usable media reference; skipped",
                    clip.name
                ),
            );
            return Ok(ConvertedClip { clip: None, end });
        }

        let id = self.clip_identifier(Some(&clip.metadata), &clip.name, path)?;
        let mut converted = TimelineClip::new(id, clip.name.clone(), kind, start, duration);
        converted.source_in = source_in;
        let open_source = read_extra_bool(&clip.metadata, "open_source").unwrap_or(false);
        let frame_out = read_extra_time(&clip.metadata, "source_out");
        converted.source_out = if open_source {
            None
        } else {
            Some(match frame_out {
                Some(source_out)
                    if source_out.numerator > 0
                        && compare_time(source_out, source_in) == Ordering::Greater =>
                {
                    source_out
                }
                _ => add_time(source_in, duration, path)?,
            })
        };
        converted.asset = asset;
        converted.speed = extra_speed(&clip.metadata, path, &mut self.warnings);
        self.attach_transitions(&mut converted, incoming, outgoing, path)?;
        if converted.speed == 1.0 {
            self.add_markers(
                &clip.markers,
                path,
                start,
                Some(source_in),
                Some(duration),
            )?;
        } else {
            for (index, _) in clip.markers.iter().enumerate() {
                self.warn(
                    WarningCode::MarkerDropped,
                    &format!("{path}.markers[{index}]"),
                    "clip speed is not 1, so the marker cannot be mapped to timeline time",
                );
            }
        }
        Ok(ConvertedClip {
            clip: Some(converted),
            end,
        })
    }

    fn clip_asset(&mut self, clip: &Clip, path: &str) -> Result<Option<AssetId>, OtioError> {
        if let Some(value) = read_extra_string(&clip.metadata, "asset") {
            return self.assets.reused(&value, path).map(Some);
        }
        let Some(reference) = &clip.media_reference else {
            return Ok(None);
        };
        let raw = match reference {
            MediaReference::External(reference) => non_empty(&reference.target_url),
            MediaReference::ImageSequence(reference) => non_empty(&reference.target_url_base),
            MediaReference::Generator(reference) => non_empty(&reference.generator_kind),
            MediaReference::Missing(_) => None,
        };
        match raw {
            Some(raw) => self
                .assets
                .for_target(raw, path, &mut self.warnings)
                .map(Some),
            None => Ok(None),
        }
    }

    fn transition_neighbour(
        &mut self,
        children: &[TrackChild],
        index: usize,
        before: bool,
        path: &str,
    ) -> Result<Option<(TransitionKind, Time)>, OtioError> {
        let neighbour = if before {
            index
                .checked_sub(1)
                .and_then(|previous| children.get(previous))
        } else {
            children.get(index + 1)
        };
        let Some(TrackChild::Transition(transition)) = neighbour else {
            return Ok(None);
        };
        let offset = if before {
            transition.out_offset
        } else {
            transition.in_offset
        };
        let stored_key = if before { "out_offset" } else { "in_offset" };
        let duration = match read_extra_time(&transition.metadata, stored_key) {
            Some(value) if value.numerator >= 0 && value.denominator > 0 => value,
            _ => seconds_of(offset, path)?,
        };
        let kind = import_transition_kind(transition, path, &mut self.warnings);
        Ok(Some((kind, duration)))
    }

    fn attach_transitions(
        &mut self,
        clip: &mut TimelineClip,
        incoming: Option<(TransitionKind, Time)>,
        outgoing: Option<(TransitionKind, Time)>,
        path: &str,
    ) -> Result<(), OtioError> {
        let incoming = match incoming {
            Some((kind, requested)) => {
                let duration = clamp_transition(requested, clip.duration);
                if compare_time(duration, requested) == Ordering::Less {
                    self.warn(
                        WarningCode::TransitionClamped,
                        path,
                        format!(
                            "incoming transition shortened from {requested} to {duration} to fit the clip"
                        ),
                    );
                }
                if is_zero(duration) {
                    None
                } else {
                    Some(AnimTransition { kind, duration })
                }
            }
            None => None,
        };
        let remaining = match &incoming {
            Some(transition) => subtract_time(clip.duration, transition.duration, path)?,
            None => clip.duration,
        };
        let outgoing = match outgoing {
            Some((kind, requested)) => {
                let duration = clamp_transition(requested, remaining);
                if compare_time(duration, requested) == Ordering::Less {
                    self.warn(
                        WarningCode::TransitionClamped,
                        path,
                        format!(
                            "outgoing transition shortened from {requested} to {duration} to fit the clip"
                        ),
                    );
                }
                if is_zero(duration) {
                    None
                } else {
                    Some(AnimTransition { kind, duration })
                }
            }
            None => None,
        };
        clip.transition_in = incoming;
        clip.transition_out = outgoing;
        Ok(())
    }

    fn add_markers(
        &mut self,
        markers: &[Marker],
        path: &str,
        offset: Time,
        origin: Option<Time>,
        extent: Option<Time>,
    ) -> Result<(), OtioError> {
        for (index, marker) in markers.iter().enumerate() {
            let marker_path = format!("{path}.markers[{index}]");
            let wire = seconds_of(marker.marked_range.start_time, &marker_path)?;
            let position = read_extra_time(&marker.metadata, "time").unwrap_or(wire);
            let relative = match origin {
                Some(origin) => subtract_time(position, origin, &marker_path)?,
                None => position,
            };
            if relative.numerator < 0 {
                self.warn(
                    WarningCode::MarkerDropped,
                    &marker_path,
                    format!(
                        "marker `{}` lies before its parent range and was dropped",
                        marker.name
                    ),
                );
                continue;
            }
            if let Some(extent) = extent {
                if compare_time(relative, extent) != Ordering::Less {
                    self.warn(
                        WarningCode::MarkerDropped,
                        &marker_path,
                        format!(
                            "marker `{}` lies outside its parent range and was dropped",
                            marker.name
                        ),
                    );
                    continue;
                }
            }
            if marker.marked_range.duration.value > 0.0 {
                self.warn(
                    WarningCode::MarkerDurationDropped,
                    &marker_path,
                    "timeline markers are instantaneous; marker duration was dropped",
                );
            }
            let time = add_time(offset, relative, &marker_path)?;
            let name = if marker.name.is_empty() {
                "marker".to_owned()
            } else {
                marker.name.clone()
            };
            self.markers.push(AnimMarker::new(time, name));
            self.content_end = max_time(self.content_end, time);
        }
        Ok(())
    }

    fn span_of(
        &self,
        range: Option<crate::time::TimeRange>,
        path: &str,
    ) -> Result<(Time, Time), OtioError> {
        match range {
            Some(range) => Ok((
                seconds_of(range.start_time, path)?,
                seconds_of(range.duration, path)?,
            )),
            None => Ok((Time::ZERO, Time::ZERO)),
        }
    }

    fn gap_span(
        &self,
        gap: &crate::items::Gap,
        path: &str,
    ) -> Result<(Time, Time), OtioError> {
        let (origin, wire) = self.span_of(gap.source_range, path)?;
        let duration = read_extra_time(&gap.metadata, "duration").unwrap_or(wire);
        Ok((origin, duration))
    }

    fn valid_positive_extra(&mut self, value: Option<Time>, path: &str) -> Option<Time> {
        match value {
            Some(time) if time.numerator > 0 && time.denominator > 0 => Some(time),
            Some(_) => {
                self.warn(
                    WarningCode::InvalidNinoCutMetadata,
                    path,
                    "stored clip duration is not positive; using the OTIO source range",
                );
                None
            }
            None => None,
        }
    }

    fn valid_non_negative_extra(&mut self, value: Option<Time>, path: &str) -> Option<Time> {
        match value {
            Some(time) if time.numerator >= 0 && time.denominator > 0 => Some(time),
            Some(_) => {
                self.warn(
                    WarningCode::InvalidNinoCutMetadata,
                    path,
                    "stored source in point is negative; using the OTIO source range",
                );
                None
            }
            None => None,
        }
    }

    fn track_identifier(
        &mut self,
        metadata: Option<&Metadata>,
        name: &str,
        path: &str,
    ) -> Result<TrackId, OtioError> {
        if let Some(metadata) = metadata {
            if let Some(stable) = ninocut_stable_id(metadata) {
                if TrackId::new(&stable).is_ok() {
                    if let Some(reserved) = self.track_ids.reserve(&stable) {
                        return TrackId::new(reserved)
                            .map_err(|error| OtioError::value(path, error.to_string()));
                    }
                }
            }
        }
        TrackId::new(self.track_ids.allocate("track", name))
            .map_err(|error| OtioError::value(path, error.to_string()))
    }

    fn clip_identifier(
        &mut self,
        metadata: Option<&Metadata>,
        name: &str,
        path: &str,
    ) -> Result<ClipId, OtioError> {
        if let Some(metadata) = metadata {
            if let Some(stable) = ninocut_stable_id(metadata) {
                if ClipId::new(&stable).is_ok() {
                    if let Some(reserved) = self.clip_ids.reserve(&stable) {
                        return ClipId::new(reserved)
                            .map_err(|error| OtioError::value(path, error.to_string()));
                    }
                }
            }
        }
        ClipId::new(self.clip_ids.allocate("clip", name))
            .map_err(|error| OtioError::value(path, error.to_string()))
    }
}

fn ninocut_stable_id(metadata: &Metadata) -> Option<String> {
    crate::metadata::read(metadata)
        .ok()
        .flatten()
        .and_then(|value| value.stable_id)
        .filter(|value| !value.is_empty())
}

fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn clamp_transition(requested: Time, limit: Time) -> Time {
    if compare_time(requested, limit) == Ordering::Greater {
        limit
    } else {
        requested
    }
}

fn track_kind_import(kind: &str) -> Option<TrackKind> {
    match kind {
        "Video" => Some(TrackKind::Video),
        "Audio" => Some(TrackKind::Audio),
        "Text" => Some(TrackKind::Text),
        "Group" => Some(TrackKind::Group),
        _ => None,
    }
}

fn default_clip_kind(clip: &Clip, track_kind: TrackKind) -> ClipKind {
    match track_kind {
        TrackKind::Video => {
            let is_image = clip
                .media_reference
                .as_ref()
                .and_then(MediaReference::target_url)
                .is_some_and(looks_like_image);
            if is_image {
                ClipKind::Image
            } else {
                ClipKind::Video
            }
        }
        TrackKind::Audio => ClipKind::Audio,
        TrackKind::Text => ClipKind::Text,
        TrackKind::Group => ClipKind::Group,
    }
}

fn looks_like_image(target: &str) -> bool {
    let extension = target
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .unwrap_or_default()
        .trim_end_matches(|character: char| !character.is_ascii_alphanumeric())
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "exr" | "tif" | "tiff" | "bmp" | "webp" | "gif" | "hdr" | "dpx"
    )
}

fn clip_kind_import(
    clip: &Clip,
    track_kind: TrackKind,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> ClipKind {
    if let Some(value) = read_extra_string(&clip.metadata, "clip_kind") {
        let parsed = match value.as_str() {
            "video" => Some(ClipKind::Video),
            "audio" => Some(ClipKind::Audio),
            "image" => Some(ClipKind::Image),
            "text" => Some(ClipKind::Text),
            "group" => Some(ClipKind::Group),
            _ => None,
        };
        match parsed {
            Some(kind) if track_kind.accepts(kind) => return kind,
            Some(kind) => warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                path,
                format!(
                    "stored clip kind `{}` is not allowed on a {} track; derived from the media",
                    clip_kind_label(kind),
                    track_kind.label()
                ),
            )),
            None => warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                path,
                format!("stored clip kind `{value}` is unknown; derived from the media"),
            )),
        }
    }
    default_clip_kind(clip, track_kind)
}

fn clip_kind_label(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Video => "video",
        ClipKind::Audio => "audio",
        ClipKind::Text => "text",
        ClipKind::Group => "group",
        ClipKind::Image => "image",
    }
}

fn import_transition_kind(
    transition: &OtioTransition,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> TransitionKind {
    let value = transition.transition_type.as_str();
    match value {
        "SMPTE_Dissolve" | "Dissolve" | "CrossDissolve" | "Cross Dissolve" => {
            TransitionKind::CrossDissolve
        }
        "Fade" | "Custom_Fade" | "SMPTE_Fade" => TransitionKind::Fade,
        "Wipe" | "Custom_Wipe" | "SMPTE_Wipe" => TransitionKind::Wipe,
        "Slide" | "Custom_Slide" | "SMPTE_Slide" => TransitionKind::Slide,
        "DipToColor" | "Custom_DipToColor" | "SMPTE_DipToColor" | "Dip to Color" => {
            TransitionKind::DipToColor
        }
        _ => {
            warnings.push(OtioWarning::new(
                WarningCode::UnknownTransitionType,
                path,
                format!(
                    "transition type `{value}` has no NinoCut equivalent; using a cross dissolve"
                ),
            ));
            TransitionKind::CrossDissolve
        }
    }
}

fn extra_speed(
    metadata: &Metadata,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> f32 {
    match read_extra(metadata, "speed").and_then(Value::as_f64) {
        Some(value) if value.is_finite() && value > 0.0 && value <= f64::from(f32::MAX) => {
            value as f32
        }
        Some(_) => {
            warnings.push(OtioWarning::new(
                WarningCode::InvalidNinoCutMetadata,
                path,
                "stored clip speed is not a positive finite number; using 1.0",
            ));
            1.0
        }
        None => 1.0,
    }
}
// ---------------------------------------------------------------------------
// NinoCut -> OTIO
// ---------------------------------------------------------------------------

struct Exporter<'a> {
    rate: f64,
    duration: Time,
    media: &'a BTreeMap<AssetId, String>,
    warnings: Vec<OtioWarning>,
}

impl<'a> Exporter<'a> {
    fn new(rate: f64, duration: Time, media: &'a BTreeMap<AssetId, String>) -> Self {
        Self {
            rate,
            duration,
            media,
            warnings: Vec::new(),
        }
    }

    fn warn(&mut self, code: WarningCode, path: &str, message: impl Into<String>) {
        self.warnings
            .push(OtioWarning::new(code, path, message));
    }

    fn exact_time(&self, time: Time, path: &str) -> Result<RationalTime, OtioError> {
        // One division keeps the shortest decimal form of the frame value
        // instead of accumulating a rounding error in `seconds * rate`.
        let value = (time.numerator as f64 * self.rate) / time.denominator as f64;
        RationalTime::new(value, self.rate)
            .map_err(|error| OtioError::time(path, error.to_string()))
    }

    fn track(&mut self, track: &Track) -> Result<OtioTrack, OtioError> {
        let mut document = OtioTrack::new(track.name.clone(), track_kind_label(track.kind));
        document.enabled = !track.muted;
        let stable = NinoCutMetadata {
            scene_object_id: None,
            stable_id: Some(track.id.as_str().to_owned()),
            source: Some("ninocut".to_owned()),
        };
        crate::metadata::write(&mut document.metadata, &stable)?;
        write_extra(&mut document.metadata, "locked", &Value::from(track.locked))?;

        let mut children = Vec::new();
        let mut cursor = Time::ZERO;
        let mut previous: Option<&TimelineClip> = None;
        for clip in &track.clips {
            if compare_time(clip.start, cursor) == Ordering::Greater {
                if previous.is_some_and(|previous| previous.transition_out.is_some()) {
                    self.warn(
                        WarningCode::TransitionAtBoundary,
                        "track.clips",
                        "a gap separates this clip from its transition_out; the offset attaches to the gap side",
                    );
                }
                let gap = subtract_time(clip.start, cursor, "track.clip.start")?;
                children.push(TrackChild::Gap(self.gap(gap)?));
            }
            match previous {
                Some(previous_clip) => {
                    if previous_clip.transition_out.is_some() || clip.transition_in.is_some() {
                        let transition = self.transition(previous_clip, clip)?;
                        children.push(TrackChild::Transition(transition));
                    }
                }
                None => {
                    if clip.transition_in.is_some() {
                        self.warn(
                            WarningCode::TransitionAtBoundary,
                            "track.clips",
                            "first clip has a transition_in with no preceding clip; dropped",
                        );
                    }
                }
            }
            children.push(TrackChild::Clip(self.clip(clip)?));
            cursor = clip
                .end()
                .map_err(|error| OtioError::value("track.clip", error.to_string()))?;
            previous = Some(clip);
        }
        if let Some(previous) = previous {
            if previous.transition_out.is_some() {
                self.warn(
                    WarningCode::TransitionAtBoundary,
                    "track.clips",
                    "last clip has a transition_out with no following clip; dropped",
                );
            }
        }
        if compare_time(cursor, self.duration) == Ordering::Less {
            let gap = subtract_time(self.duration, cursor, "track.duration")?;
            children.push(TrackChild::Gap(self.gap(gap)?));
        }
        document.children = children;
        Ok(document)
    }

    fn gap(&mut self, duration: Time) -> Result<crate::items::Gap, OtioError> {
        let start = self.exact_time(Time::ZERO, "gap.start_time")?;
        let wire = self.exact_time(duration, "gap.duration")?;
        let range = crate::time::TimeRange::new(start, wire)
            .map_err(|error| OtioError::value("gap.source_range", error.to_string()))?;
        let mut gap = crate::items::Gap::new("gap", range);
        let stable = NinoCutMetadata {
            scene_object_id: None,
            stable_id: None,
            source: Some("ninocut".to_owned()),
        };
        crate::metadata::write(&mut gap.metadata, &stable)?;
        write_extra(&mut gap.metadata, "duration", &time_value(duration))?;
        Ok(gap)
    }

    fn marker(&mut self, marker: &AnimMarker) -> Result<Marker, OtioError> {
        let start = self.exact_time(marker.time, "marker.time")?;
        let duration = self.exact_time(Time::ZERO, "marker.duration")?;
        let range = crate::time::TimeRange::new(start, duration)
            .map_err(|error| OtioError::value("marker.marked_range", error.to_string()))?;
        let mut document = Marker::new(marker.name.clone(), range);
        let stable = NinoCutMetadata {
            scene_object_id: None,
            stable_id: None,
            source: Some("ninocut".to_owned()),
        };
        crate::metadata::write(&mut document.metadata, &stable)?;
        write_extra(&mut document.metadata, "time", &time_value(marker.time))?;
        Ok(document)
    }

    fn transition(
        &mut self,
        previous: &TimelineClip,
        next: &TimelineClip,
    ) -> Result<OtioTransition, OtioError> {
        let outgoing = previous.transition_out;
        let incoming = next.transition_in;
        let kind = match (outgoing, incoming) {
            (Some(outgoing), Some(incoming)) if outgoing.kind != incoming.kind => {
                self.warn(
                    WarningCode::TransitionKindMerged,
                    "track.transitions",
                    format!(
                        "adjacent transitions differ ({} and {}); keeping {}",
                        transition_kind_label(outgoing.kind),
                        transition_kind_label(incoming.kind),
                        transition_kind_label(outgoing.kind)
                    ),
                );
                outgoing.kind
            }
            (Some(outgoing), _) => outgoing.kind,
            (None, Some(incoming)) => incoming.kind,
            (None, None) => TransitionKind::CrossDissolve,
        };
        let in_duration = outgoing.map_or(Time::ZERO, |transition| transition.duration);
        let out_duration = incoming.map_or(Time::ZERO, |transition| transition.duration);
        let in_offset = self.exact_time(in_duration, "transition.in_offset")?;
        let out_offset = self.exact_time(out_duration, "transition.out_offset")?;
        let mut document = OtioTransition::new(transition_kind_label(kind), in_offset, out_offset);
        document.name = format!("{} -> {}", previous.name, next.name);
        let stable = NinoCutMetadata {
            scene_object_id: None,
            stable_id: None,
            source: Some("ninocut".to_owned()),
        };
        crate::metadata::write(&mut document.metadata, &stable)?;
        write_extra(&mut document.metadata, "in_offset", &time_value(in_duration))?;
        write_extra(
            &mut document.metadata,
            "out_offset",
            &time_value(out_duration),
        )?;
        Ok(document)
    }

    fn clip(&mut self, clip: &TimelineClip) -> Result<Clip, OtioError> {
        let mut document = Clip::new(clip.name.clone());
        let source_duration = match clip.source_out {
            Some(source_out) => subtract_time(source_out, clip.source_in, "clip.source_out")?,
            None => clip.duration,
        };
        let start = self.exact_time(clip.source_in, "clip.source_range.start_time")?;
        let duration = self.exact_time(source_duration, "clip.source_range.duration")?;
        document.source_range = Some(
            crate::time::TimeRange::new(start, duration)
                .map_err(|error| OtioError::value("clip.source_range", error.to_string()))?,
        );
        if let Some(asset) = &clip.asset {
            let target = self
                .media
                .get(asset)
                .cloned()
                .unwrap_or_else(|| asset.as_str().to_owned());
            document.media_reference = Some(MediaReference::External(
                crate::media::ExternalReference::new(target),
            ));
        }
        let stable = NinoCutMetadata {
            scene_object_id: None,
            stable_id: Some(clip.id.as_str().to_owned()),
            source: Some("ninocut".to_owned()),
        };
        document.set_ninocut_metadata(&stable)?;
        write_extra(
            &mut document.metadata,
            "clip_kind",
            &Value::from(clip_kind_label(clip.kind)),
        )?;
        write_extra(
            &mut document.metadata,
            "speed",
            &Value::from(f64::from(clip.speed)),
        )?;
        if let Some(asset) = &clip.asset {
            write_extra(
                &mut document.metadata,
                "asset",
                &Value::from(asset.as_str()),
            )?;
        }
        write_extra(
            &mut document.metadata,
            "source_in",
            &time_value(clip.source_in),
        )?;
        write_extra(
            &mut document.metadata,
            "duration",
            &time_value(clip.duration),
        )?;
        match clip.source_out {
            Some(source_out) => write_extra(
                &mut document.metadata,
                "source_out",
                &time_value(source_out),
            )?,
            None => write_extra(
                &mut document.metadata,
                "open_source",
                &Value::from(true),
            )?,
        }
        Ok(document)
    }
}

fn track_kind_label(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "Video",
        TrackKind::Audio => "Audio",
        TrackKind::Text => "Text",
        TrackKind::Group => "Group",
    }
}

fn transition_kind_label(kind: TransitionKind) -> &'static str {
    match kind {
        TransitionKind::CrossDissolve => "SMPTE_Dissolve",
        TransitionKind::Fade => "Fade",
        TransitionKind::Wipe => "Wipe",
        TransitionKind::Slide => "Slide",
        TransitionKind::DipToColor => "DipToColor",
    }
}
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ninocut_anim::{
        ClipId, ClipKind, Marker as AnimMarker, Timeline as AnimTimeline, TimelineClip,
        Track as AnimTrack, TrackId, TrackKind, Transition as AnimTransition, TransitionKind,
    };
    use ninocut_core::{AssetId, FrameRate, Time};

    use super::{from_timeline, to_timeline, TimelineImport};
    use crate::io::WarningCode;
    use crate::items::{
        Clip, Gap, Marker, Stack, StackChild, Timeline, Track, TrackChild, Transition,
    };
    use crate::media::{ExternalReference, MediaReference, MissingReference};
    use crate::metadata::Metadata;
    use crate::time::{RationalTime, TimeRange};

    fn exact(numerator: i64, denominator: i64) -> Time {
        Time::new(numerator, denominator).unwrap()
    }

    fn rt(value: f64, rate: f64) -> RationalTime {
        RationalTime::new(value, rate).unwrap()
    }

    fn tr(start: f64, duration: f64, rate: f64) -> TimeRange {
        TimeRange::new(rt(start, rate), rt(duration, rate)).unwrap()
    }

    fn external(target: &str) -> MediaReference {
        MediaReference::External(ExternalReference::new(target))
    }

    fn media_clip(
        name: &str,
        source_start: f64,
        duration: f64,
        rate: f64,
        target: &str,
    ) -> Clip {
        Clip::new(name)
            .with_source_range(tr(source_start, duration, rate))
            .with_media_reference(external(target))
    }

    fn has_code(import: &TimelineImport, code: WarningCode) -> bool {
        import.warnings.iter().any(|warning| warning.code == code)
    }

    fn sample_document() -> Timeline {
        let intro = media_clip("intro", 0.0, 48.0, 24.0, "media\\intro clip.mov").with_marker(
            Marker::new("title-in", tr(12.0, 0.0, 24.0)),
        );
        let main = media_clip("main", 30.0, 150.0, 30.0, "media/outro.mov");
        let transition = Transition::new(
            "SMPTE_Dissolve",
            rt(6.0, 24.0),
            rt(12.0, 30.0),
        );
        let mut gap = Gap::new("pause", tr(0.0, 24.0, 24.0));
        gap.markers.push(Marker::new("hold", tr(6.0, 0.0, 24.0)));

        let video = Track::video("V1")
            .with_children(vec![
                TrackChild::Clip(intro),
                TrackChild::Transition(transition),
                TrackChild::Clip(main),
                TrackChild::Gap(gap),
            ])
            .with_marker(Marker::new("cut", tr(24.0, 0.0, 24.0)));
        let audio = Track::audio("A1").with_children(vec![TrackChild::Clip(media_clip(
            "music",
            0.0,
            192.0,
            24.0,
            "music:theme (v2).wav",
        ))]);
        let tracks = Stack::new("tracks")
            .with_children(vec![StackChild::Track(video), StackChild::Track(audio)])
            .with_marker(Marker::new("act-2", tr(120.0, 0.0, 24.0)));
        Timeline::new("demo")
            .with_global_start_time(rt(0.0, 24.0))
            .with_tracks(tracks)
    }

    #[test]
    fn converts_two_tracks_with_exact_placement() {
        let result = to_timeline(&sample_document()).unwrap();
        let timeline = &result.timeline;
        assert_eq!(timeline.frame_rate, FrameRate::new(24, 1).unwrap());
        assert_eq!(timeline.duration, exact(8, 1));
        assert_eq!(timeline.tracks.len(), 2);
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);

        let video = &timeline.tracks[0];
        assert_eq!(video.id.as_str(), "track:V1");
        assert_eq!(video.kind, TrackKind::Video);
        assert_eq!(video.clips.len(), 2);

        let intro = &video.clips[0];
        assert_eq!(intro.start, Time::ZERO);
        assert_eq!(intro.duration, exact(2, 1));
        assert_eq!(intro.source_in, Time::ZERO);
        assert_eq!(intro.source_out, Some(exact(2, 1)));
        assert_eq!(
            intro.asset.as_ref().map(AssetId::as_str),
            Some("otio:media-intro-clip.mov")
        );
        let outgoing = intro.transition_out.unwrap();
        assert_eq!(outgoing.kind, TransitionKind::CrossDissolve);
        assert_eq!(outgoing.duration, exact(1, 4));
        assert!(intro.transition_in.is_none());

        let main = &video.clips[1];
        assert_eq!(main.start, exact(2, 1));
        assert_eq!(main.duration, exact(5, 1));
        assert_eq!(main.source_in, exact(1, 1));
        assert_eq!(main.source_out, Some(exact(6, 1)));
        assert_eq!(
            main.asset.as_ref().map(AssetId::as_str),
            Some("otio:media-outro.mov")
        );
        let incoming = main.transition_in.unwrap();
        assert_eq!(incoming.kind, TransitionKind::CrossDissolve);
        assert_eq!(incoming.duration, exact(2, 5));
        assert!(main.transition_out.is_none());

        let audio = &timeline.tracks[1];
        assert_eq!(audio.kind, TrackKind::Audio);
        assert_eq!(audio.clips.len(), 1);
        let music = &audio.clips[0];
        assert_eq!(music.kind, ClipKind::Audio);
        assert_eq!(music.duration, exact(8, 1));
        let asset = music.asset.as_ref().unwrap().as_str();
        assert!(asset.starts_with("otio:music:theme"));
        assert!(asset
            .chars()
            .all(|character| character.is_ascii_alphanumeric()
                || "._:-".contains(character)));
        assert!(!asset.contains(".."));

        let marker_times: Vec<Time> = timeline.markers.iter().map(|marker| marker.time).collect();
        assert_eq!(
            marker_times,
            vec![exact(1, 2), exact(1, 1), exact(5, 1), exact(29, 4)]
        );
        let marker_names: Vec<&str> = timeline
            .markers
            .iter()
            .map(|marker| marker.name.as_str())
            .collect();
        assert_eq!(marker_names, vec!["title-in", "cut", "act-2", "hold"]);
        timeline.validate().unwrap();
    }

    #[test]
    fn asset_ids_are_sanitized_and_deduplicated() {
        let track = Track::video("V1").with_children(vec![
            TrackChild::Clip(media_clip("first", 0.0, 24.0, 24.0, "a/b.mov")),
            TrackChild::Clip(media_clip("second", 0.0, 24.0, 24.0, "a?b.mov")),
            TrackChild::Clip(media_clip("third", 0.0, 24.0, 24.0, "a/b.mov")),
        ]);
        let document = Timeline::new("assets")
            .with_tracks(Stack::new("tracks").with_children(vec![StackChild::Track(track)]));
        let result = to_timeline(&document).unwrap();
        let clips = &result.timeline.tracks[0].clips;
        assert_eq!(
            clips[0].asset.as_ref().map(AssetId::as_str),
            Some("otio:a-b.mov")
        );
        assert_eq!(
            clips[1].asset.as_ref().map(AssetId::as_str),
            Some("otio:a-b.mov-2")
        );
        assert_eq!(
            clips[2].asset.as_ref().map(AssetId::as_str),
            Some("otio:a-b.mov")
        );
        assert!(has_code(&result, WarningCode::AssetCollision));
        for clip in clips {
            let asset = clip.asset.as_ref().unwrap();
            assert!(asset
                .as_str()
                .chars()
                .all(|character| character.is_ascii_alphanumeric()
                    || "._:-".contains(character)));
            assert!(!asset.as_str().contains(".."));
            assert!(asset.as_str().len() <= 128);
        }
    }

    #[test]
    fn nested_stacks_flatten_with_warnings() {
        let inner_track = Track::video("V2").with_children(vec![TrackChild::Clip(media_clip(
            "inner",
            0.0,
            24.0,
            24.0,
            "inner.mov",
        ))]);
        let audio_layer = Track::audio("A2").with_children(vec![TrackChild::Clip(media_clip(
            "nested-audio",
            0.0,
            24.0,
            24.0,
            "nested.wav",
        ))]);
        let inner = Stack::new("nested")
            .with_children(vec![
                StackChild::Track(inner_track),
                StackChild::Track(audio_layer),
            ])
            .with_marker(Marker::new("nested-mark", tr(12.0, 0.0, 24.0)));
        let host = Track::video("V1").with_children(vec![
            TrackChild::Clip(media_clip("before", 0.0, 24.0, 24.0, "before.mov")),
            TrackChild::Stack(inner),
            TrackChild::Clip(media_clip("after", 0.0, 24.0, 24.0, "after.mov")),
        ]);
        let document = Timeline::new("nested")
            .with_tracks(Stack::new("tracks").with_children(vec![StackChild::Track(host)]));
        let result = to_timeline(&document).unwrap();
        let clips = &result.timeline.tracks[0].clips;
        assert_eq!(clips.len(), 3);
        assert_eq!(
            clips.iter().map(|clip| clip.start).collect::<Vec<_>>(),
            vec![Time::ZERO, exact(1, 1), exact(2, 1)]
        );
        assert_eq!(clips[1].name, "inner");
        assert!(result
            .timeline
            .markers
            .iter()
            .any(|marker| marker.name == "nested-mark" && marker.time == exact(3, 2)));
        assert!(has_code(&result, WarningCode::NestedStackFlattened));
        assert!(has_code(&result, WarningCode::NestedTrackSkipped));
    }

    #[test]
    fn unsupported_constructs_produce_structured_warnings() {
        let zero = Clip::new("zero");
        let mut disabled = media_clip("disabled", 0.0, 24.0, 24.0, "disabled.mov");
        disabled.enabled = false;
        let mut effects = media_clip("effects", 0.0, 24.0, 24.0, "effects.mov");
        let mut extra = Metadata::new();
        extra.insert(
            "effects".to_owned(),
            serde_json::json!([{ "OTIO_SCHEMA": "Effect.1", "effect_name": "Blur" }]),
        );
        effects.extra = extra;
        let missing = Clip::new("missing-media")
            .with_source_range(tr(0.0, 24.0, 24.0))
            .with_media_reference(MediaReference::Missing(MissingReference::new()));
        let mut available = ExternalReference::new("fallback.mov");
        available.available_range = Some(tr(0.0, 24.0, 24.0));
        let fallback = Clip::new("fallback")
            .with_media_reference(MediaReference::External(available));

        let video = Track::video("V1").with_children(vec![
            TrackChild::Clip(zero),
            TrackChild::Clip(disabled),
            TrackChild::Clip(effects),
            TrackChild::Clip(missing),
            TrackChild::Clip(fallback),
        ]);
        let trimmed = Track {
            source_range: Some(tr(0.0, 12.0, 24.0)),
            ..Track::video("V2").with_children(vec![TrackChild::Clip(media_clip(
                "trimmed",
                0.0,
                24.0,
                24.0,
                "trimmed.mov",
            ))])
        };
        let unknown_kind = Track::new("Subtitles", "Subtitle").with_children(vec![
            TrackChild::Clip(media_clip("caption", 0.0, 24.0, 24.0, "caption.mov")),
        ]);
        let glitch = Track::video("V3").with_children(vec![
            TrackChild::Clip(media_clip("left", 0.0, 24.0, 24.0, "left.mov")),
            TrackChild::Transition(Transition::new(
                "Custom_Glitch",
                rt(6.0, 24.0),
                rt(6.0, 24.0),
            )),
            TrackChild::Clip(media_clip("right", 0.0, 24.0, 24.0, "right.mov")),
        ]);
        let document = Timeline::new("unsupported").with_tracks(Stack::new("tracks").with_children(
            vec![
                StackChild::Track(video),
                StackChild::Track(trimmed),
                StackChild::Track(unknown_kind),
                StackChild::Track(glitch),
            ],
        ));
        let result = to_timeline(&document).unwrap();
        assert!(has_code(&result, WarningCode::MissingSourceRange));
        assert!(has_code(&result, WarningCode::ZeroDurationClip));
        assert!(has_code(&result, WarningCode::DisabledItem));
        assert!(has_code(&result, WarningCode::EffectsPreserved));
        assert!(has_code(&result, WarningCode::MissingAsset));
        assert!(has_code(&result, WarningCode::UnknownTrackKind));
        assert!(has_code(&result, WarningCode::TrimIgnored));
        assert!(has_code(&result, WarningCode::UnknownTransitionType));

        assert_eq!(result.timeline.tracks.len(), 3);
        let video = &result.timeline.tracks[0];
        let names: Vec<&str> = video
            .clips
            .iter()
            .map(|clip| clip.name.as_str())
            .collect();
        assert_eq!(names, vec!["effects", "fallback"]);
        let fallback = &video.clips[1];
        assert_eq!(fallback.duration, exact(1, 1));
        assert_eq!(fallback.source_in, Time::ZERO);
        assert!(fallback.asset.is_some());
        result.timeline.validate().unwrap();
    }

    #[test]
    fn empty_documents_warn_about_the_missing_rate() {
        let document = Timeline::new("empty");
        let result = to_timeline(&document).unwrap();
        assert!(has_code(&result, WarningCode::MissingRate));
        assert_eq!(result.timeline.frame_rate, FrameRate::new(24, 1).unwrap());
        assert_eq!(result.timeline.duration, Time::ZERO);
        assert!(result.timeline.tracks.is_empty());
        result.timeline.validate().unwrap();
    }

    #[test]
    fn conversion_is_deterministic() {
        let document = sample_document();
        let first = to_timeline(&document).unwrap();
        let second = to_timeline(&document).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            serde_json::to_string(&first.timeline).unwrap(),
            serde_json::to_string(&second.timeline).unwrap()
        );
    }

    fn sample_anim_timeline() -> AnimTimeline {
        let mut intro = TimelineClip::new(
            ClipId::new("clip:intro").unwrap(),
            "intro",
            ClipKind::Video,
            Time::ZERO,
            exact(2, 1),
        );
        intro.asset = Some(AssetId::new("asset:intro").unwrap());
        intro.source_out = Some(exact(2, 1));
        intro.transition_out = Some(AnimTransition {
            kind: TransitionKind::CrossDissolve,
            duration: exact(1, 4),
        });
        let mut main = TimelineClip::new(
            ClipId::new("clip:main").unwrap(),
            "main",
            ClipKind::Video,
            exact(2, 1),
            exact(5, 1),
        );
        main.asset = Some(AssetId::new("asset:main").unwrap());
        main.source_in = exact(1, 1);
        main.source_out = Some(exact(6, 1));
        main.transition_in = Some(AnimTransition {
            kind: TransitionKind::CrossDissolve,
            duration: exact(2, 5),
        });
        let mut video = AnimTrack::new(
            TrackId::new("video.main").unwrap(),
            "V1",
            TrackKind::Video,
        );
        let mut speed = TimelineClip::new(
            ClipId::new("clip:speed").unwrap(),
            "speed",
            ClipKind::Video,
            exact(7, 1),
            exact(1, 1),
        );
        speed.asset = Some(AssetId::new("asset:speed").unwrap());
        speed.speed = 2.0;
        video.clips = vec![intro, main, speed];

        let mut music = TimelineClip::new(
            ClipId::new("clip:music").unwrap(),
            "music",
            ClipKind::Audio,
            Time::ZERO,
            exact(8, 1),
        );
        music.asset = Some(AssetId::new("asset:music").unwrap());
        music.source_out = Some(exact(8, 1));
        let mut audio = AnimTrack::new(
            TrackId::new("audio.main").unwrap(),
            "A1",
            TrackKind::Audio,
        );
        audio.clips = vec![music];

        let mut timeline = AnimTimeline::new(FrameRate::new(24, 1).unwrap(), exact(8, 1)).unwrap();
        timeline.tracks = vec![video, audio];
        timeline.markers = vec![AnimMarker::new(exact(1, 2), "beat")];
        timeline.in_point = Some(exact(1, 2));
        timeline.out_point = Some(exact(15, 2));
        timeline.validate().unwrap();
        timeline
    }

    fn sample_media() -> BTreeMap<AssetId, String> {
        let mut media = BTreeMap::new();
        media.insert(
            AssetId::new("asset:intro").unwrap(),
            "media/intro clip.mov".to_owned(),
        );
        media.insert(
            AssetId::new("asset:main").unwrap(),
            "media/main.mov".to_owned(),
        );
        media.insert(
            AssetId::new("asset:music").unwrap(),
            "media/music.wav".to_owned(),
        );
        media.insert(
            AssetId::new("asset:speed").unwrap(),
            "media/speed.mov".to_owned(),
        );
        media
    }

    #[test]
    fn ninocut_timelines_round_trip_through_otio() {
        let original = sample_anim_timeline();
        let exported = from_timeline(&original, &sample_media()).unwrap();
        assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
        assert!(exported
            .timeline
            .metadata
            .contains_key(crate::metadata::NAMESPACE));
        let imported = to_timeline(&exported.timeline).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        assert_eq!(imported.timeline, original);
    }
}