//! Timeline metadata for current-frame HTML export.
//!
//! The engine renderer consumes decoded overlay frames, so the HTML exporter
//! receives an optional metadata snapshot built from the project timeline.
//! This keeps clip fades, track gain/pan/solo, and transition state in frame and
//! overlay comments without adding timeline fields to `TimelineOverlay` or
//! duplicating pixel compositing logic.

use ninocut_anim::{
    ClipKind, Timeline, TimelineClip, Track, TrackKind, Transition, TransitionKind,
};
use ninocut_core::Time;
use serde::Serialize;

use crate::timeline::{sample_timeline, sample_timeline_audio, TimelineClipSample};
use crate::{EngineError, EngineResult};

/// How track mute/solo selection is applied to video/audio sampling.
pub const SOLO_RULE: &str = "muted tracks are always skipped; if any non-muted track of a media kind (video or audio) has solo, only soloed tracks of that kind are sampled/mixed";

/// Per-track timeline state at export time.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlTrackMetadata {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub muted: bool,
    pub locked: bool,
    pub solo: bool,
    pub gain: f32,
    pub pan: f32,
    /// Whether mute/solo selection includes this track for its media kind.
    pub included_by_mute_and_solo: bool,
}

/// A transition specification and its state at the exported frame.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlTransitionMetadata {
    pub kind: String,
    pub duration: Time,
    /// True when the playhead lies inside this transition's duration window.
    pub active: bool,
    /// Linear transition progress at the exported frame (clamped 0..=1).
    pub progress: Option<f32>,
}

/// One active timeline clip at the exported frame.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlClipMetadata {
    pub track: String,
    pub track_name: String,
    pub clip: String,
    pub name: String,
    pub kind: String,
    pub asset: Option<String>,
    pub start: Time,
    pub duration: Time,
    pub end: Time,
    pub source_in: Time,
    pub source_out: Option<Time>,
    pub speed: f32,
    pub clip_gain: f32,
    pub track_gain: f32,
    pub fade_in: Time,
    pub fade_out: Time,
    pub fade_gain: f32,
    pub effective_gain: f32,
    pub source_time: Time,
    /// Visual opacity after fade and transition opacity (video/image clips only).
    pub sampled_opacity: Option<f32>,
    /// Transition selected by the engine's clip-opacity sampler at this frame.
    pub transition: Option<String>,
    pub transition_progress: Option<f32>,
    pub transition_in: Option<HtmlTransitionMetadata>,
    pub transition_out: Option<HtmlTransitionMetadata>,
    pub active: bool,
}

/// Timeline state snapshot for the exported frame.
#[derive(Debug, Clone, Serialize)]
pub struct HtmlTimelineMetadata {
    pub solo_rule: String,
    pub tracks: Vec<HtmlTrackMetadata>,
    /// Active video/image clips in deterministic track/clip sample order.
    pub active_video_clips: Vec<HtmlClipMetadata>,
    /// Active audio clips in deterministic track/clip sample order.
    pub active_audio_clips: Vec<HtmlClipMetadata>,
}

impl HtmlTimelineMetadata {
    /// Sample the timeline at `time` and capture track/active-clip metadata.
    pub fn from_timeline(timeline: &Timeline, time: Time) -> EngineResult<Self> {
        let video_samples = sample_timeline(timeline, time)?;
        let audio_samples = sample_timeline_audio(timeline, time)?;
        let any_solo_video = timeline
            .tracks
            .iter()
            .any(|track| track.kind == TrackKind::Video && track.solo && !track.muted);
        let any_solo_audio = timeline
            .tracks
            .iter()
            .any(|track| track.kind == TrackKind::Audio && track.solo && !track.muted);
        let tracks: Vec<HtmlTrackMetadata> = timeline
            .tracks
            .iter()
            .map(|track| HtmlTrackMetadata {
                id: track.id.as_str().to_owned(),
                name: track.name.clone(),
                kind: track_kind_name(track.kind).to_owned(),
                muted: track.muted,
                locked: track.locked,
                solo: track.solo,
                gain: track.gain,
                pan: track.pan,
                included_by_mute_and_solo: included_by_mute_and_solo(
                    track,
                    any_solo_video,
                    any_solo_audio,
                ),
            })
            .collect();
        let active_video_clips = video_samples
            .iter()
            .map(|sample| clip_metadata_from_sample(timeline, sample, time, true))
            .collect::<EngineResult<Vec<_>>>()?;
        let active_audio_clips = audio_samples
            .iter()
            .map(|sample| clip_metadata_from_sample(timeline, sample, time, false))
            .collect::<EngineResult<Vec<_>>>()?;
        Ok(Self {
            solo_rule: SOLO_RULE.to_owned(),
            tracks,
            active_video_clips,
            active_audio_clips,
        })
    }

    /// Active visual clip metadata by clip id.
    #[must_use]
    pub fn active_video_clip(&self, clip_id: &str) -> Option<&HtmlClipMetadata> {
        self.active_video_clips
            .iter()
            .find(|clip| clip.clip == clip_id)
    }

    /// Any active clip metadata by clip id.
    #[must_use]
    pub fn active_clip(&self, clip_id: &str) -> Option<&HtmlClipMetadata> {
        self.active_video_clips
            .iter()
            .chain(self.active_audio_clips.iter())
            .find(|clip| clip.clip == clip_id)
    }

    /// Track metadata by track id.
    #[must_use]
    pub fn track(&self, track_id: &str) -> Option<&HtmlTrackMetadata> {
        self.tracks.iter().find(|track| track.id == track_id)
    }
}

fn included_by_mute_and_solo(track: &Track, any_solo_video: bool, any_solo_audio: bool) -> bool {
    if track.muted {
        return false;
    }
    match track.kind {
        TrackKind::Video => !any_solo_video || track.solo,
        TrackKind::Audio => !any_solo_audio || track.solo,
        TrackKind::Text | TrackKind::Group => true,
    }
}

fn clip_metadata_from_sample(
    timeline: &Timeline,
    sample: &TimelineClipSample,
    time: Time,
    visual: bool,
) -> EngineResult<HtmlClipMetadata> {
    let track = timeline
        .tracks
        .iter()
        .find(|track| track.id.as_str() == sample.track)
        .ok_or_else(|| EngineError::invalid(format!("timeline sample references missing track {}", sample.track)))?;
    let clip = track
        .clips
        .iter()
        .find(|clip| clip.id.as_str() == sample.clip)
        .ok_or_else(|| EngineError::invalid(format!("timeline sample references missing clip {}", sample.clip)))?;
    let end = clip.end().map_err(EngineError::Anim)?;
    let transition_in = clip
        .transition_in
        .map(|transition| transition_metadata(transition, true, clip, end, time));
    let transition_out = clip
        .transition_out
        .map(|transition| transition_metadata(transition, false, clip, end, time));
    Ok(HtmlClipMetadata {
        track: track.id.as_str().to_owned(),
        track_name: track.name.clone(),
        clip: clip.id.as_str().to_owned(),
        name: clip.name.clone(),
        kind: clip_kind_name(clip.kind).to_owned(),
        asset: sample.asset.as_ref().map(|asset| asset.as_str().to_owned()),
        start: clip.start,
        duration: clip.duration,
        end,
        source_in: clip.source_in,
        source_out: clip.source_out,
        speed: clip.speed,
        clip_gain: sample.clip_gain,
        track_gain: sample.track_gain,
        fade_in: clip.fade_in,
        fade_out: clip.fade_out,
        fade_gain: sample.fade_gain,
        effective_gain: sample.effective_gain,
        source_time: sample.source_time,
        sampled_opacity: visual.then_some(sample.opacity),
        transition: sample.transition.map(|kind| transition_kind_name(kind).to_owned()),
        transition_progress: sample.transition_progress,
        transition_in,
        transition_out,
        active: true,
    })
}

fn transition_metadata(
    transition: Transition,
    incoming: bool,
    clip: &TimelineClip,
    end: Time,
    time: Time,
) -> HtmlTransitionMetadata {
    let duration_seconds = transition.duration.as_seconds();
    let (progress, active) = if duration_seconds > 0.0 {
        if incoming {
            let elapsed = time.as_seconds() - clip.start.as_seconds();
            (
                Some((elapsed / duration_seconds).clamp(0.0, 1.0) as f32),
                elapsed >= 0.0 && elapsed <= duration_seconds,
            )
        } else {
            let remaining = end.as_seconds() - time.as_seconds();
            (
                Some((remaining / duration_seconds).clamp(0.0, 1.0) as f32),
                remaining >= 0.0 && remaining <= duration_seconds,
            )
        }
    } else {
        (None, false)
    };
    HtmlTransitionMetadata {
        kind: transition_kind_name(transition.kind).to_owned(),
        duration: transition.duration,
        active,
        progress,
    }
}

pub(crate) fn transition_kind_name(kind: TransitionKind) -> &'static str {
    match kind {
        TransitionKind::CrossDissolve => "cross_dissolve",
        TransitionKind::Fade => "fade",
        TransitionKind::Wipe => "wipe",
        TransitionKind::Slide => "slide",
        TransitionKind::DipToColor => "dip_to_color",
    }
}

fn clip_kind_name(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Video => "video",
        ClipKind::Audio => "audio",
        ClipKind::Text => "text",
        ClipKind::Group => "group",
        ClipKind::Image => "image",
    }
}

fn track_kind_name(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
        TrackKind::Text => "text",
        TrackKind::Group => "group",
    }
}
