//! OTIO document import, export, and validation warnings.

use serde::{Deserialize, Serialize};

use crate::error::OtioError;
use crate::items::{
    Clip, Gap, Marker, Stack, StackChild, Timeline, Track, TrackChild, Transition,
};
use crate::media::{check_reference_schema, MediaReference};
use crate::metadata::{self, Metadata};
use crate::schema::{expect_kind, SchemaKind, SchemaTag};
use crate::time::{RationalTime, TimeRange};

/// Machine-readable warning codes for constructs that cannot be fully mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    /// Document uses a newer schema version than this crate understands.
    VersionNewer,
    /// An `effects` array was preserved verbatim but not interpreted.
    EffectsPreserved,
    /// A child object was preserved verbatim without timeline semantics.
    UnsupportedChild,
    /// A clip or gap has no source range and therefore zero duration.
    MissingSourceRange,
    /// A transition does not sit between two timed items.
    TransitionAtBoundary,
    /// A track kind other than `Video` or `Audio` was preserved.
    UnknownTrackKind,
    /// A track has no children.
    EmptyTrack,
    /// Start and duration use different rates.
    RateMismatch,
    /// The `ninocut` metadata key is present but not valid.
    InvalidNinoCutMetadata,
    /// The document exposes no rate, so 24 fps was assumed for the timeline.
    MissingRate,
    /// A document rate is not exactly representable as an integer frame rate.
    RateApproximated,
    /// A clip could not be mapped to an asset and was skipped.
    MissingAsset,
    /// A zero-length clip was skipped because timeline clips need positive durations.
    ZeroDurationClip,
    /// A disabled item was skipped while its time was preserved.
    DisabledItem,
    /// A nested stack or composition was flattened into the host track.
    NestedStackFlattened,
    /// A nested layer could not be flattened onto the host track and was skipped.
    NestedTrackSkipped,
    /// A source-range trim cannot be represented and was ignored.
    TrimIgnored,
    /// A transition was shortened or dropped to satisfy clip bounds.
    TransitionClamped,
    /// A transition type has no NinoCut equivalent and fell back to a cross dissolve.
    UnknownTransitionType,
    /// A marker could not be placed on the destination timeline.
    MarkerDropped,
    /// A marker duration was discarded because timeline markers are instantaneous.
    MarkerDurationDropped,
    /// A sanitized asset identifier collided and received a deterministic suffix.
    AssetCollision,
    /// Adjacent transitions had different kinds; one kind was kept.
    TransitionKindMerged,
}

/// One warning produced during import, export, or validation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtioWarning {
    /// Machine-readable code.
    pub code: WarningCode,
    /// Dot-and-bracket path inside the document.
    pub path: String,
    /// Human-readable explanation.
    pub message: String,
}

impl OtioWarning {
    /// Create a warning.
    #[must_use]
    pub fn new(code: WarningCode, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            path: path.into(),
            message: message.into(),
        }
    }
}

/// Timeline plus everything that could not be fully mapped.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportResult {
    /// Parsed and validated timeline.
    pub timeline: Timeline,
    /// Warnings in document order.
    pub warnings: Vec<OtioWarning>,
}

/// Serialized timeline plus validation warnings.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportResult {
    /// JSON document.
    pub json: String,
    /// Warnings in document order.
    pub warnings: Vec<OtioWarning>,
}

/// Import an OTIO JSON document.
pub fn import_timeline(json: &str) -> Result<ImportResult, OtioError> {
    let timeline: Timeline = serde_json::from_str(json).map_err(OtioError::json)?;
    let warnings = validate_timeline(&timeline)?;
    Ok(ImportResult { timeline, warnings })
}

/// Export a timeline as pretty-printed OTIO JSON.
pub fn export_timeline(timeline: &Timeline) -> Result<ExportResult, OtioError> {
    let warnings = validate_timeline(timeline)?;
    let json = serde_json::to_string_pretty(timeline).map_err(OtioError::json)?;
    Ok(ExportResult { json, warnings })
}

/// Export a timeline as compact OTIO JSON.
pub fn export_timeline_compact(timeline: &Timeline) -> Result<ExportResult, OtioError> {
    let warnings = validate_timeline(timeline)?;
    let json = serde_json::to_string(timeline).map_err(OtioError::json)?;
    Ok(ExportResult { json, warnings })
}

/// Convenience wrapper for callers that do not need export warnings.
pub fn timeline_to_json(timeline: &Timeline) -> Result<String, OtioError> {
    export_timeline(timeline).map(|result| result.json)
}

/// Convenience wrapper for callers that do not need import warnings.
pub fn timeline_from_json(json: &str) -> Result<Timeline, OtioError> {
    import_timeline(json).map(|result| result.timeline)
}

/// Validate schema tags, versions, times, and structural assumptions.
///
/// Returns warnings for constructs that are preserved but cannot be interpreted.
pub fn validate_timeline(timeline: &Timeline) -> Result<Vec<OtioWarning>, OtioError> {
    let mut warnings = Vec::new();
    check_tag(timeline.schema, SchemaKind::Timeline, "timeline", &mut warnings)?;
    check_effects(&timeline.extra, "timeline", &mut warnings);
    check_ninocut(&timeline.metadata, "timeline.metadata", &mut warnings);
    if let Some(start) = &timeline.global_start_time {
        start
            .seconds()
            .map_err(|_| OtioError::time("timeline.global_start_time", "invalid time"))?;
    }
    check_tag(
        timeline.tracks.schema,
        SchemaKind::Stack,
        "timeline.tracks",
        &mut warnings,
    )?;
    validate_stack(&timeline.tracks, "timeline.tracks", &mut warnings)?;
    Ok(warnings)
}

fn check_tag(
    tag: SchemaTag,
    kind: SchemaKind,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    expect_kind(tag, kind, path)?;
    if tag.is_newer_than_supported() {
        warnings.push(OtioWarning::new(
            WarningCode::VersionNewer,
            path,
            format!(
                "`{tag}` is newer than the supported `{}`; known fields were imported",
                SchemaTag::new(kind)
            ),
        ));
    }
    Ok(())
}

fn check_effects(extra: &Metadata, path: &str, warnings: &mut Vec<OtioWarning>) {
    if extra.contains_key("effects") {
        warnings.push(OtioWarning::new(
            WarningCode::EffectsPreserved,
            path,
            "`effects` is preserved verbatim but not interpreted by NinoCut",
        ));
    }
}

fn check_ninocut(metadata: &Metadata, path: &str, warnings: &mut Vec<OtioWarning>) {
    if let Err(error) = metadata::read(metadata) {
        warnings.push(OtioWarning::new(
            WarningCode::InvalidNinoCutMetadata,
            path,
            error.to_string(),
        ));
    }
}

fn validate_time(time: &RationalTime, path: &str) -> Result<(), OtioError> {
    time.seconds()
        .map(|_| ())
        .map_err(|_| OtioError::time(path, "time cannot be represented as an exact NinoCut value"))
}

fn validate_range(
    range: &TimeRange,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    if range.duration.value < 0.0 {
        return Err(OtioError::value(
            format!("{path}.duration"),
            "duration must not be negative",
        ));
    }
    validate_time(&range.start_time, &format!("{path}.start_time"))?;
    validate_time(&range.duration, &format!("{path}.duration"))?;
    if range.start_time.rate != range.duration.rate {
        warnings.push(OtioWarning::new(
            WarningCode::RateMismatch,
            path,
            format!(
                "start rate {} differs from duration rate {}",
                range.start_time.rate, range.duration.rate
            ),
        ));
    }
    Ok(())
}

fn validate_markers(
    markers: &[Marker],
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    for (index, marker) in markers.iter().enumerate() {
        let marker_path = format!("{path}.markers[{index}]");
        check_tag(marker.schema, SchemaKind::Marker, &marker_path, warnings)?;
        check_effects(&marker.extra, &marker_path, warnings);
        check_ninocut(&marker.metadata, &format!("{marker_path}.metadata"), warnings);
        validate_range(&marker.marked_range, &format!("{marker_path}.marked_range"), warnings)?;
    }
    Ok(())
}

fn validate_reference(
    reference: &MediaReference,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    let tag = check_reference_schema(reference, path)?;
    if tag.is_newer_than_supported() {
        warnings.push(OtioWarning::new(
            WarningCode::VersionNewer,
            path,
            format!("`{tag}` is newer than the supported version"),
        ));
    }
    if let Some(range) = reference.available_range() {
        validate_range(&range, &format!("{path}.available_range"), warnings)?;
    }
    Ok(())
}

fn validate_clip(
    clip: &Clip,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    check_tag(clip.schema, SchemaKind::Clip, path, warnings)?;
    check_effects(&clip.extra, path, warnings);
    check_ninocut(&clip.metadata, &format!("{path}.metadata"), warnings);
    match &clip.source_range {
        Some(range) => validate_range(range, &format!("{path}.source_range"), warnings)?,
        None => warnings.push(OtioWarning::new(
            WarningCode::MissingSourceRange,
            path,
            "clip has no source range; duration may be zero",
        )),
    }
    validate_markers(&clip.markers, path, warnings)?;
    if let Some(reference) = &clip.media_reference {
        validate_reference(reference, &format!("{path}.media_reference"), warnings)?;
    }
    Ok(())
}

fn validate_gap(
    gap: &Gap,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    check_tag(gap.schema, SchemaKind::Gap, path, warnings)?;
    check_effects(&gap.extra, path, warnings);
    check_ninocut(&gap.metadata, &format!("{path}.metadata"), warnings);
    match &gap.source_range {
        Some(range) => validate_range(range, &format!("{path}.source_range"), warnings)?,
        None => warnings.push(OtioWarning::new(
            WarningCode::MissingSourceRange,
            path,
            "gap has no source range; duration may be zero",
        )),
    }
    validate_markers(&gap.markers, path, warnings)
}

fn validate_transition(
    transition: &Transition,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    check_tag(transition.schema, SchemaKind::Transition, path, warnings)?;
    check_effects(&transition.extra, path, warnings);
    check_ninocut(&transition.metadata, &format!("{path}.metadata"), warnings);
    validate_time(&transition.in_offset, &format!("{path}.in_offset"))?;
    validate_time(&transition.out_offset, &format!("{path}.out_offset"))?;
    if transition.in_offset.value < 0.0 || transition.out_offset.value < 0.0 {
        return Err(OtioError::value(
            path,
            "transition offsets must not be negative",
        ));
    }
    Ok(())
}

fn validate_track(
    track: &Track,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    check_tag(track.schema, SchemaKind::Track, path, warnings)?;
    check_effects(&track.extra, path, warnings);
    check_ninocut(&track.metadata, &format!("{path}.metadata"), warnings);
    if !track.is_video() && !track.is_audio() {
        warnings.push(OtioWarning::new(
            WarningCode::UnknownTrackKind,
            path,
            format!("track kind `{}` is preserved but not interpreted", track.kind),
        ));
    }
    if track.children.is_empty() {
        warnings.push(OtioWarning::new(
            WarningCode::EmptyTrack,
            path,
            "track has no children",
        ));
    }
    if let Some(range) = &track.source_range {
        validate_range(range, &format!("{path}.source_range"), warnings)?;
    }
    validate_markers(&track.markers, path, warnings)?;
    for (index, child) in track.children.iter().enumerate() {
        let child_path = format!("{path}.children[{index}]");
        match child {
            TrackChild::Clip(clip) => validate_clip(clip, &child_path, warnings)?,
            TrackChild::Gap(gap) => validate_gap(gap, &child_path, warnings)?,
            TrackChild::Transition(transition) => {
                validate_transition(transition, &child_path, warnings)?;
                let previous = index
                    .checked_sub(1)
                    .and_then(|previous| track.children.get(previous));
                let next = track.children.get(index + 1);
                let previous_ok = matches!(
                    previous,
                    Some(TrackChild::Clip(_)) | Some(TrackChild::Gap(_))
                );
                let next_ok = matches!(next, Some(TrackChild::Clip(_)) | Some(TrackChild::Gap(_)));
                if !previous_ok || !next_ok {
                    warnings.push(OtioWarning::new(
                        WarningCode::TransitionAtBoundary,
                        child_path,
                        "transition does not sit between two timed items",
                    ));
                }
            }
            TrackChild::Stack(stack) => validate_stack(stack, &child_path, warnings)?,
            TrackChild::Unsupported(child) => warnings.push(OtioWarning::new(
                WarningCode::UnsupportedChild,
                child_path,
                format!(
                    "child schema `{}` is preserved verbatim and occupies no timeline time",
                    child.schema
                ),
            )),
        }
    }
    Ok(())
}

fn validate_stack(
    stack: &Stack,
    path: &str,
    warnings: &mut Vec<OtioWarning>,
) -> Result<(), OtioError> {
    check_tag(stack.schema, SchemaKind::Stack, path, warnings)?;
    check_effects(&stack.extra, path, warnings);
    check_ninocut(&stack.metadata, &format!("{path}.metadata"), warnings);
    if let Some(range) = &stack.source_range {
        validate_range(range, &format!("{path}.source_range"), warnings)?;
    }
    validate_markers(&stack.markers, path, warnings)?;
    for (index, child) in stack.children.iter().enumerate() {
        let child_path = format!("{path}.children[{index}]");
        match child {
            StackChild::Track(track) => validate_track(track, &child_path, warnings)?,
            StackChild::Stack(nested) => validate_stack(nested, &child_path, warnings)?,
            StackChild::Clip(clip) => validate_clip(clip, &child_path, warnings)?,
            StackChild::Gap(gap) => validate_gap(gap, &child_path, warnings)?,
            StackChild::Transition(transition) => {
                validate_transition(transition, &child_path, warnings)?;
                warnings.push(OtioWarning::new(
                    WarningCode::UnsupportedChild,
                    child_path,
                    "transition outside a track is preserved but has no placement",
                ));
            }
            StackChild::Unsupported(child) => warnings.push(OtioWarning::new(
                WarningCode::UnsupportedChild,
                child_path,
                format!(
                    "child schema `{}` is preserved verbatim and occupies no timeline time",
                    child.schema
                ),
            )),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        export_timeline, import_timeline, validate_timeline, WarningCode,
    };
    use crate::items::{
        Clip, Gap, Marker, Stack, StackChild, Timeline, Track, TrackChild, Transition,
    };
    use crate::media::{ExternalReference, MediaReference};
    use crate::metadata::NinoCutMetadata;
    use crate::time::{RationalTime, TimeRange};
    use serde_json::Value;

    fn rate() -> f64 {
        24.0
    }

    fn range(start: f64, duration: f64) -> TimeRange {
        TimeRange::new(
            RationalTime::new(start, rate()).unwrap(),
            RationalTime::new(duration, rate()).unwrap(),
        )
        .unwrap()
    }

    fn sample_timeline() -> Timeline {
        let intro = Clip::new("intro")
            .with_source_range(range(0.0, 48.0))
            .with_media_reference(MediaReference::External(ExternalReference::new(
                "media/intro.mov",
            )))
            .with_marker(Marker::new("title-in", range(12.0, 0.0)));
        let main = Clip::new("main")
            .with_source_range(range(100.0, 240.0))
            .with_media_reference(MediaReference::External(ExternalReference::new(
                "media/main.mov",
            )));
        let transition = Transition::new(
            "SMPTE_Dissolve",
            RationalTime::new(12.0, rate()).unwrap(),
            RationalTime::new(12.0, rate()).unwrap(),
        );
        let video = Track::video("V1").with_children(vec![
            TrackChild::Clip(intro),
            TrackChild::Gap(Gap::new("gap", range(0.0, 24.0))),
            TrackChild::Transition(transition),
            TrackChild::Clip(main),
        ]);
        let audio = Track::audio("A1").with_children(vec![TrackChild::Clip(
            Clip::new("music").with_source_range(range(0.0, 312.0)),
        )]);
        let tracks = Stack::new("tracks")
            .with_children(vec![StackChild::Track(video), StackChild::Track(audio)])
            .with_marker(Marker::new("act-2", range(120.0, 0.0)).with_color("BLUE"));
        Timeline::new("demo")
            .with_global_start_time(RationalTime::new(0.0, rate()).unwrap())
            .with_tracks(tracks)
    }

    #[test]
    fn timeline_round_trips_through_json() {
        let timeline = sample_timeline();
        let first = export_timeline(&timeline).unwrap();
        assert!(first.json.contains("\"OTIO_SCHEMA\": \"Timeline.1\""));
        let imported = import_timeline(&first.json).unwrap();
        assert_eq!(imported.timeline, timeline);
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);

        let second = export_timeline(&imported.timeline).unwrap();
        assert_eq!(second.json, first.json);
    }

    #[test]
    fn timelines_keep_markers_transitions_and_gaps() {
        let timeline = sample_timeline();
        let imported = import_timeline(&timeline_to_string(&timeline)).unwrap();
        let video = imported.timeline.video_tracks()[0];
        assert_eq!(video.children.len(), 4);
        match &video.children[0] {
            TrackChild::Clip(clip) => {
                assert_eq!(clip.markers.len(), 1);
                assert_eq!(clip.markers[0].name, "title-in");
                assert_eq!(clip.markers[0].marked_range.start_time.value, 12.0);
            }
            other => panic!("expected clip, got {other:?}"),
        }
        match &video.children[1] {
            TrackChild::Gap(gap) => assert_eq!(gap.duration().unwrap().value, 24.0),
            other => panic!("expected gap, got {other:?}"),
        }
        match &video.children[2] {
            TrackChild::Transition(transition) => {
                assert_eq!(transition.in_offset.value, 12.0);
                assert_eq!(transition.out_offset.value, 12.0);
                assert_eq!(transition.transition_type, "SMPTE_Dissolve");
            }
            other => panic!("expected transition, got {other:?}"),
        }
        assert_eq!(imported.timeline.tracks.markers.len(), 1);
        assert_eq!(imported.timeline.tracks.markers[0].color.as_deref(), Some("BLUE"));
        assert_eq!(imported.timeline.duration().unwrap().value, 312.0);
    }

    fn timeline_to_string(timeline: &Timeline) -> String {
        export_timeline(timeline).unwrap().json
    }

    #[test]
    fn placement_uses_rational_frame_numbers() {
        let timeline = sample_timeline();
        let video = timeline.video_tracks()[0];
        let frames = video
            .placement_frames(ninocut_core::FrameRate::new(24, 1).unwrap())
            .unwrap();
        assert_eq!(frames.len(), 4);
        assert_eq!(frames[0].start, 0);
        assert_eq!(frames[0].duration, 48);
        assert_eq!(frames[1].start, 48);
        assert_eq!(frames[1].duration, 24);
        assert_eq!(frames[2].start, 72);
        assert_eq!(frames[2].duration, 0);
        assert_eq!(frames[3].start, 72);
        assert_eq!(frames[3].duration, 240);
    }

    #[test]
    fn namespaced_metadata_survives_the_round_trip() {
        let mut timeline = sample_timeline();
        let value = NinoCutMetadata {
            scene_object_id: Some("scene:timeline".to_string()),
            stable_id: Some("timeline-1".to_string()),
            source: Some("ninocut".to_string()),
        };
        timeline.set_ninocut_metadata(&value).unwrap();
        let json = timeline_to_string(&timeline);
        assert!(json.contains("\"ninocut\""));
        let imported = import_timeline(&json).unwrap();
        assert_eq!(imported.timeline.ninocut_metadata().unwrap(), Some(value));
    }

    #[test]
    fn unknown_fields_are_preserved_verbatim() {
        let timeline = sample_timeline();
        let mut value: Value = serde_json::from_str(&timeline_to_string(&timeline)).unwrap();
        value["custom_flags"] = serde_json::json!({ "draft": true });
        value["tracks"]["children"][0]["children"][0]["custom_clip_note"] =
            serde_json::json!("hello");
        let json = serde_json::to_string(&value).unwrap();
        let imported = import_timeline(&json).unwrap();
        let exported = export_timeline(&imported.timeline).unwrap();
        let value: Value = serde_json::from_str(&exported.json).unwrap();
        assert_eq!(value["custom_flags"]["draft"], true);
        assert_eq!(
            value["tracks"]["children"][0]["children"][0]["custom_clip_note"],
            "hello"
        );
    }

    #[test]
    fn unsupported_children_warn_and_round_trip() {
        let timeline = sample_timeline();
        let mut value: Value = serde_json::from_str(&timeline_to_string(&timeline)).unwrap();
        value["tracks"]["children"][0]["children"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "OTIO_SCHEMA": "Effect.1",
                "name": "glow",
                "effect_name": "Glow"
            }));
        let json = serde_json::to_string(&value).unwrap();
        let imported = import_timeline(&json).unwrap();
        assert!(imported.warnings.iter().any(|warning| warning.code
            == WarningCode::UnsupportedChild
            && warning.path.contains("children[4]")));
        let exported = export_timeline(&imported.timeline).unwrap();
        assert!(exported.json.contains("\"Effect.1\""));
        assert!(exported.json.contains("effect_name"));
    }

    #[test]
    fn effects_and_newer_versions_only_warn() {
        let timeline = sample_timeline();
        let mut value: Value = serde_json::from_str(&timeline_to_string(&timeline)).unwrap();
        value["OTIO_SCHEMA"] = serde_json::json!("Timeline.2");
        value["tracks"]["children"][0]["effects"] =
            serde_json::json!([{ "OTIO_SCHEMA": "Effect.1", "effect_name": "Blur" }]);
        let json = serde_json::to_string(&value).unwrap();
        let imported = import_timeline(&json).unwrap();
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.code == WarningCode::VersionNewer));
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.code == WarningCode::EffectsPreserved));
        assert_eq!(imported.timeline.schema.as_string(), "Timeline.2");
        let exported = export_timeline(&imported.timeline).unwrap();
        assert!(exported.json.contains("\"Timeline.2\""));
        assert!(exported.json.contains("Blur"));
    }

    #[test]
    fn transitions_at_boundaries_warn() {
        let timeline = Timeline::new("bad").with_tracks(Stack::new("tracks").with_children(
            vec![StackChild::Track(Track::video("V").with_children(vec![
                TrackChild::Transition(Transition::new(
                    "SMPTE_Dissolve",
                    RationalTime::new(4.0, rate()).unwrap(),
                    RationalTime::new(4.0, rate()).unwrap(),
                )),
            ]))],
        ));
        let warnings = validate_timeline(&timeline).unwrap();
        assert!(warnings
            .iter()
            .any(|warning| warning.code == WarningCode::TransitionAtBoundary));
    }

    #[test]
    fn invalid_documents_are_rejected() {
        assert!(import_timeline("not json").is_err());
        assert!(import_timeline("[]").is_err());
        assert!(import_timeline(r#"{"OTIO_SCHEMA":"Timeline.1"}"#).is_err());
        assert!(import_timeline(
            r#"{"OTIO_SCHEMA":"Track.1","name":"V","children":[],"tracks":null}"#
        )
        .is_err());

        let wrong_root = r#"{
            "OTIO_SCHEMA": "Track.1",
            "name": "V1",
            "children": [],
            "tracks": {"OTIO_SCHEMA": "Stack.1", "name": "tracks", "children": []}
        }"#;
        let error = import_timeline(wrong_root).unwrap_err();
        assert!(error.to_string().contains("expected `Timeline.1`"));

        let unknown_child = r#"{"OTIO_SCHEMA":"Timeline.1","name":"x","tracks":{"OTIO_SCHEMA":"Stack.1","name":"tracks","children":[{"OTIO_SCHEMA":"Sandwich.1","name":"future"}]}}"#;
        let imported = import_timeline(unknown_child).unwrap();
        assert!(imported
            .warnings
            .iter()
            .any(|warning| warning.code == WarningCode::UnsupportedChild));

        assert!(import_timeline(
            r#"{"OTIO_SCHEMA":"Timeline.1","name":"x","tracks":{"OTIO_SCHEMA":"Stack.1","name":"tracks","children":[{"OTIO_SCHEMA":"Sandwich"}]}}"#
        )
        .is_err());
        assert!(import_timeline(
            r#"{"OTIO_SCHEMA":"Timeline.1","name":"x","tracks":{"OTIO_SCHEMA":"Stack.1","name":"tracks","children":[{"name":"no-schema"}]}}"#
        )
        .is_err());
    }

    #[test]
    fn invalid_times_are_rejected() {
        let timer = r#"{"OTIO_SCHEMA":"RationalTime.1","value":0,"rate":0}"#;
        assert!(serde_json::from_str::<RationalTime>(timer).is_err());
        let negative = r#"{
            "OTIO_SCHEMA": "Clip.2",
            "name": "c",
            "source_range": {
                "OTIO_SCHEMA": "TimeRange.1",
                "start_time": {"OTIO_SCHEMA":"RationalTime.1","value":0,"rate":24},
                "duration": {"OTIO_SCHEMA":"RationalTime.1","value":-4,"rate":24}
            }
        }"#;
        assert!(serde_json::from_str::<Clip>(negative).is_err());
    }

    #[test]
    fn warning_serialization_is_stable() {
        let warning = super::OtioWarning::new(WarningCode::EmptyTrack, "tracks.children[0]", "empty");
        let json = serde_json::to_string(&warning).unwrap();
        assert!(json.contains("\"code\":\"empty_track\""));
        assert_eq!(
            serde_json::from_str::<super::OtioWarning>(&json).unwrap(),
            warning
        );
    }
}