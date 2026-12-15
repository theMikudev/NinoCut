//! Timeline placement sampling and clip overlay compositing.
//!
//! The timeline is data, not an animation: a frame selects at most one clip per
//! track and maps the playhead onto the source asset. Sampling is exact for
//! `speed == 1.0`; other speeds use microsecond rationals so repeated renders
//! of the same frame always produce the same source time.

use std::sync::Arc;

use ninocut_anim::{ClipKind, Timeline, TimelineClip, TransitionKind};
use ninocut_core::{AssetId, NodeId, Time};
use ninocut_render::Frame;
use serde::Serialize;

use crate::{EngineError, EngineResult};

/// One active clip at a playhead position.
#[derive(Debug, Clone, Serialize)]
pub struct TimelineClipSample {
    pub track: String,
    pub clip: String,
    pub name: String,
    pub kind: ClipKind,
    pub asset: Option<AssetId>,
    /// Time inside the source asset.
    pub source_time: Time,
    /// Transition-adjusted opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Transition responsible for a non-default opacity.
    pub transition: Option<TransitionKind>,
    /// Visible fraction of a wipe transition in 0.0..=1.0.
    pub transition_progress: Option<f32>,
}

/// A decoded image or video frame placed on top of the scene.
#[derive(Debug, Clone)]
pub struct TimelineOverlay {
    pub id: NodeId,
    pub frame: Arc<Frame>,
    pub opacity: f32,
    /// Wipe transition applied by clipping the overlay horizontally.
    pub transition: Option<TimelineOverlayTransition>,
}

/// A wipe reveals an overlay from the left as its visible fraction grows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineOverlayTransition {
    pub kind: TransitionKind,
    pub visible: f32,
}

/// Sample every media clip under the playhead.
pub fn sample_timeline(timeline: &Timeline, time: Time) -> EngineResult<Vec<TimelineClipSample>> {
    timeline
        .validate()
        .map_err(|error| EngineError::invalid(format!("invalid timeline: {error}")))?;
    let mut samples = Vec::new();
    for track in &timeline.tracks {
        if track.muted || !matches!(track.kind, ninocut_anim::TrackKind::Video) {
            continue;
        }
        let clip = track
            .clip_at(time)
            .map_err(|error| EngineError::invalid(format!("timeline lookup: {error}")))?;
        let Some(clip) = clip else {
            continue;
        };
        if !matches!(clip.kind, ClipKind::Video | ClipKind::Image) {
            continue;
        }
        samples.push(sample_clip(track.id.as_str(), clip, time)?);
    }
    Ok(samples)
}

/// Sample every audio clip under the playhead.
pub fn sample_timeline_audio(
    timeline: &Timeline,
    time: Time,
) -> EngineResult<Vec<TimelineClipSample>> {
    timeline
        .validate()
        .map_err(|error| EngineError::invalid(format!("invalid timeline: {error}")))?;
    let mut samples = Vec::new();
    for track in &timeline.tracks {
        if track.muted || !matches!(track.kind, ninocut_anim::TrackKind::Audio) {
            continue;
        }
        let clip = track
            .clip_at(time)
            .map_err(|error| EngineError::invalid(format!("timeline lookup: {error}")))?;
        let Some(clip) = clip else {
            continue;
        };
        if !matches!(clip.kind, ClipKind::Audio) {
            continue;
        }
        samples.push(sample_clip(track.id.as_str(), clip, time)?);
    }
    Ok(samples)
}
fn sample_clip(track: &str, clip: &TimelineClip, time: Time) -> EngineResult<TimelineClipSample> {
    let offset = time.checked_sub(clip.start).ok_or_else(|| {
        EngineError::invalid(format!(
            "timeline clip `{}` offset is not representable",
            clip.id
        ))
    })?;
    let source_offset = scale_time(offset, clip.speed)?;
    let source_time = clip.source_in.checked_add(source_offset).ok_or_else(|| {
        EngineError::invalid(format!(
            "timeline clip `{}` source time overflows",
            clip.id
        ))
    })?;
    let (opacity, transition, transition_progress) = clip_opacity(clip, time)?;
    Ok(TimelineClipSample {
        track: track.to_string(),
        clip: clip.id.as_str().to_string(),
        name: clip.name.clone(),
        kind: clip.kind,
        asset: clip.asset.clone(),
        source_time,
        opacity,
        transition,
        transition_progress,
    })
}

fn scale_time(offset: Time, speed: f32) -> EngineResult<Time> {
    if !speed.is_finite() || speed <= 0.0 {
        return Err(EngineError::invalid("timeline clip speed must be positive"));
    }
    if (speed - 1.0).abs() <= f32::EPSILON {
        return Ok(offset);
    }
    let seconds = offset.as_seconds() * f64::from(speed);
    if !seconds.is_finite() {
        return Err(EngineError::invalid("timeline source time is not finite"));
    }
    Time::new((seconds * 1_000_000.0).round() as i64, 1_000_000)
        .map_err(|error| EngineError::invalid(format!("timeline source time: {error}")))
}

fn clip_opacity(
    clip: &TimelineClip,
    time: Time,
) -> EngineResult<(f32, Option<TransitionKind>, Option<f32>)> {
    let mut opacity = 1.0f32;
    let mut transition = None;
    let mut progress = None;
    if let Some(item) = &clip.transition_in {
        let duration = item.duration.as_seconds();
        if duration > 0.0 {
            let elapsed = time.as_seconds() - clip.start.as_seconds();
            let visible = (elapsed / duration).clamp(0.0, 1.0) as f32;
            opacity *= visible;
            transition = Some(item.kind);
            progress = Some(visible);
        }
    }
    if let Some(item) = &clip.transition_out {
        let duration = item.duration.as_seconds();
        if duration > 0.0 {
            let end = clip
                .end()
                .map_err(|error| EngineError::invalid(format!("timeline clip end: {error}")))?;
            let remaining = end.as_seconds() - time.as_seconds();
            let visible = (remaining / duration).clamp(0.0, 1.0) as f32;
            opacity *= visible;
            transition = Some(item.kind);
            progress = Some(visible);
        }
    }
    Ok((opacity.clamp(0.0, 1.0), transition, progress))
}

#[cfg(test)]
mod tests {
    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId};
    use ninocut_core::{AssetId, FrameRate, Time};

    use super::sample_timeline;

    fn timeline() -> Timeline {
        let mut timeline = Timeline::new(FrameRate::new(30, 1).unwrap(), Time::new(4, 1).unwrap()).unwrap();
        let mut track = Track::new(
            TrackId::new("video").unwrap(),
            "Video",
            ninocut_anim::TrackKind::Video,
        );
        let clip = TimelineClip::new(
            ClipId::new("intro").unwrap(),
            "Intro",
            ClipKind::Image,
            Time::new(1, 1).unwrap(),
            Time::new(2, 1).unwrap(),
        )
        .with_asset(AssetId::new("still").unwrap());
        track.clips.push(clip);
        timeline.add_track(track).unwrap();
        timeline
    }

    #[test]
    fn samples_the_active_clip_with_an_exact_source_time() {
        let timeline = timeline();
        let samples = sample_timeline(&timeline, Time::new(3, 2).unwrap()).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].clip, "intro");
        assert_eq!(samples[0].source_time, Time::new(1, 2).unwrap());
        assert!((samples[0].opacity - 1.0).abs() < f32::EPSILON);
        assert!(sample_timeline(&timeline, Time::new(7, 2).unwrap())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn applies_fade_transitions_and_reports_the_kind() {
        let mut timeline = timeline();
        timeline.tracks[0].clips[0].transition_in =
            Some(ninocut_anim::Transition::new(
                ninocut_anim::TransitionKind::Fade,
                Time::new(1, 1).unwrap(),
            )
            .unwrap());
        let samples = sample_timeline(&timeline, Time::new(5, 4).unwrap()).unwrap();
        assert!((samples[0].opacity - 0.25).abs() < 0.001);
        assert_eq!(
            samples[0].transition,
            Some(ninocut_anim::TransitionKind::Fade)
        );
        assert!((samples[0].transition_progress.unwrap() - 0.25).abs() < 0.001);
    }

    #[test]
    fn muted_tracks_are_skipped() {
        let mut timeline = timeline();
        timeline.tracks[0].muted = true;
        assert!(sample_timeline(&timeline, Time::new(3, 2).unwrap())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn audio_tracks_are_sampled_separately_from_video() {
        use ninocut_anim::{ClipId, ClipKind, TimelineClip, Track, TrackId, TrackKind};

        let mut timeline = timeline();
        let mut audio = Track::new(TrackId::new("audio").unwrap(), "Audio", TrackKind::Audio);
        audio.clips.push(
            TimelineClip::new(
                ClipId::new("music").unwrap(),
                "Music",
                ClipKind::Audio,
                Time::ZERO,
                Time::new(1, 1).unwrap(),
            )
            .with_asset(AssetId::new("song").unwrap()),
        );
        timeline.add_track(audio).unwrap();
        let samples =
            super::sample_timeline_audio(&timeline, Time::new(1, 2).unwrap()).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].clip, "music");
        assert_eq!(samples[0].kind, ClipKind::Audio);
    }
    #[test]
    fn speed_scales_the_source_time() {
        let mut timeline = timeline();
        timeline.tracks[0].clips[0].speed = 2.0;
        let samples = sample_timeline(&timeline, Time::new(3, 2).unwrap()).unwrap();
        assert_eq!(samples[0].source_time, Time::new(1, 1).unwrap());
    }
}