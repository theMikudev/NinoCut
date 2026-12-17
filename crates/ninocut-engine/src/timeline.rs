//! Timeline placement sampling and clip overlay compositing.
//!
//! The timeline is data, not an animation: a frame selects at most one clip per
//! track and maps the playhead onto the source asset. Sampling is exact for
//! `speed == 1.0`; other speeds use microsecond rationals so repeated renders
//! of the same frame always produce the same source time.

use std::sync::Arc;

use ninocut_anim::{ClipKind, Timeline, TimelineClip, Track, TrackKind, TransitionKind};
use ninocut_core::{AssetId, NodeId, Time};
use ninocut_render::Frame;
use serde::Serialize;

use crate::render::RenderWarning;
use crate::{EngineError, EngineResult};

/// Sample rate of the deterministic timeline audio mixer.
pub const TIMELINE_AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Channel count of the deterministic timeline audio mixer (interleaved LR).
pub const TIMELINE_AUDIO_CHANNELS: u16 = 2;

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
    /// Visible fraction of a wipe/slide/dip transition in 0.0..=1.0.
    pub transition_progress: Option<f32>,
    /// Clip gain from the timeline clip (linear, 1.0 is unity).
    pub clip_gain: f32,
    /// Track gain from the owning track (linear, 1.0 is unity).
    pub track_gain: f32,
    /// Linear fade envelope at the sampled time (0.0..=1.0).
    pub fade_gain: f32,
    /// Effective gain = clip_gain * track_gain * fade_gain.
    pub effective_gain: f32,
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
    let any_solo = timeline
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Video && track.solo && !track.muted);
    let mut samples = Vec::new();
    for track in &timeline.tracks {
        if track.muted
            || !matches!(track.kind, TrackKind::Video)
            || (any_solo && !track.solo)
        {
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
        samples.push(sample_clip(track, clip, time)?);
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
    let any_solo = timeline
        .tracks
        .iter()
        .any(|track| track.kind == TrackKind::Audio && track.solo && !track.muted);
    let mut samples = Vec::new();
    for track in &timeline.tracks {
        if track.muted
            || !matches!(track.kind, TrackKind::Audio)
            || (any_solo && !track.solo)
        {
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
        samples.push(sample_clip(track, clip, time)?);
    }
    Ok(samples)
}
fn sample_clip(
    track: &Track,
    clip: &TimelineClip,
    time: Time,
) -> EngineResult<TimelineClipSample> {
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
    let (transition_opacity, transition, transition_progress) = clip_opacity(clip, time)?;
    let fade_gain = clip.fade_gain_at(time);
    let opacity = (fade_gain * transition_opacity).clamp(0.0, 1.0);
    let clip_gain = clip.gain;
    let track_gain = track.gain;
    let effective_gain = (clip_gain * track_gain * fade_gain).max(0.0);
    Ok(TimelineClipSample {
        track: track.id.as_str().to_string(),
        clip: clip.id.as_str().to_string(),
        name: clip.name.clone(),
        kind: clip.kind,
        asset: clip.asset.clone(),
        source_time,
        opacity,
        transition,
        transition_progress,
        clip_gain,
        track_gain,
        fade_gain,
        effective_gain,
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
            if !matches!(item.kind, TransitionKind::Slide | TransitionKind::DipToColor) {
                opacity *= visible;
            }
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
            if !matches!(item.kind, TransitionKind::Slide | TransitionKind::DipToColor) {
                opacity *= visible;
            }
            transition = Some(item.kind);
            progress = Some(visible);
        }
    }
    Ok((opacity.clamp(0.0, 1.0), transition, progress))
}

/// Owned PCM16 audio buffer supplied to the deterministic timeline mixer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineAudioBuffer {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl TimelineAudioBuffer {
    #[must_use]
    pub fn new(sample_rate: u32, channels: u16, samples: Vec<i16>) -> Self {
        Self {
            sample_rate,
            channels,
            samples,
        }
    }
}

/// Deterministic 48 kHz stereo timeline mix in floating point (-1..=1).
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineAudioMix {
    pub sample_rate: u32,
    pub channels: u16,
    /// Interleaved stereo f32 samples after final clamping to -1..=1.
    pub samples: Vec<f32>,
    /// Maximum absolute accumulated output sample observed before the final
    /// per-addition clamp to -1..=1. Values above 1.0 indicate that at least
    /// one clip addition was clamped.
    pub pre_clamp_peak: f32,
    /// Number of stereo output samples whose accumulated sum fell outside
    /// -1..=1 at a clip-addition step. Each clipping addition to a sample is
    /// counted, so a sample can be counted more than once when several clips
    /// keep pushing it outside the range.
    pub clipped_samples: usize,
    pub mixed_clips: usize,
    pub warnings: Vec<RenderWarning>,
}

impl TimelineAudioMix {
    /// Convert the mix to interleaved PCM16 using the same rounding as the CLI
    /// WAV pipeline.
    #[must_use]
    pub fn to_pcm16(&self) -> Vec<i16> {
        self.samples
            .iter()
            .map(|sample| {
                if !sample.is_finite() {
                    return 0;
                }
                (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
            })
            .collect()
    }
}

fn timeline_warning(code: &str, message: impl Into<String>) -> RenderWarning {
    RenderWarning {
        node: None,
        code: code.to_string(),
        message: message.into(),
    }
}

/// Mix audible audio clips of a timeline into deterministic 48 kHz stereo.
///
/// `source_for` resolves an asset id to a PCM16 buffer. Mono sources are
/// duplicated to both channels; stereo sources keep their channels. The mixer
/// applies clip gain, track gain, track pan (linear balance), and the clip
/// fade envelope at each output sample, mirrors the existing linear resampling
/// rule (floor start frame plus linear interpolation), sums clips in track and
/// clip order, and clamps each output sample to -1..=1. Clips with `speed`
/// other than 1.0 are skipped with a `timeline_audio_speed` warning. Muted
/// tracks and, when any non-muted audio track is soloed, non-solo tracks are
/// skipped. Returns `None` when no audio track is audible in the timeline.
pub fn mix_timeline_audio<F>(
    timeline: &Timeline,
    start: Time,
    end: Time,
    mut source_for: F,
) -> EngineResult<Option<TimelineAudioMix>>
where
    F: FnMut(&AssetId) -> Option<TimelineAudioBuffer>,
{
    timeline
        .validate()
        .map_err(|error| EngineError::invalid(format!("invalid timeline: {error}")))?;
    if start.denominator <= 0 || end.denominator <= 0 {
        return Err(EngineError::invalid(
            "timeline audio range time must have a positive denominator",
        ));
    }
    let range_start = start.as_seconds();
    let range_end = end.as_seconds();
    if !range_start.is_finite() || !range_end.is_finite() || range_end <= range_start {
        return Err(EngineError::invalid(
            "timeline audio range must be finite and have positive duration",
        ));
    }
    let output_rate = f64::from(TIMELINE_AUDIO_SAMPLE_RATE);
    let duration = range_end - range_start;
    let frame_count_value = (duration * output_rate).round();
    if !frame_count_value.is_finite()
        || frame_count_value < 0.0
        || frame_count_value > usize::MAX as f64
    {
        return Err(EngineError::invalid(
            "timeline audio duration is out of range",
        ));
    }
    let frame_count = frame_count_value as usize;
    let any_solo = timeline.tracks.iter().any(|track| {
        track.kind == TrackKind::Audio && track.solo && !track.muted
    });
    let has_audio_track = timeline.tracks.iter().any(|track| {
        track.kind == TrackKind::Audio && !track.muted && (!any_solo || track.solo)
    });
    if !has_audio_track {
        return Ok(None);
    }
    let sample_count = frame_count
        .checked_mul(usize::from(TIMELINE_AUDIO_CHANNELS))
        .ok_or_else(|| EngineError::invalid("timeline audio mix is too large"))?;
    let mut mix = vec![0.0f32; sample_count];
    let mut pre_clamp_peak = 0.0f32;
    let mut clipped_samples = 0usize;
    let mut mixed_clips = 0usize;
    let mut warnings = Vec::new();

    for track in &timeline.tracks {
        if track.kind != TrackKind::Audio || track.muted || (any_solo && !track.solo) {
            continue;
        }
        let track_gain = if track.gain.is_finite() && track.gain >= 0.0 {
            track.gain
        } else {
            0.0
        };
        let pan = if track.pan.is_finite() {
            track.pan.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let left_pan = if pan > 0.0 { 1.0 - pan } else { 1.0 };
        let right_pan = if pan < 0.0 { 1.0 + pan } else { 1.0 };
        for clip in &track.clips {
            if clip.kind != ClipKind::Audio {
                continue;
            }
            let clip_end = clip.end().map_err(|error| {
                EngineError::invalid(format!("timeline clip end: {error}"))
            })?;
            let play_start = clip.start.as_seconds().max(range_start);
            let play_end = clip_end.as_seconds().min(range_end);
            if play_end <= play_start {
                continue;
            }
            if (clip.speed - 1.0).abs() > f32::EPSILON {
                warnings.push(timeline_warning(
                    "timeline_audio_speed",
                    format!(
                        "audio clip `{}` uses speed {}; only speed 1.0 is mixed",
                        clip.id, clip.speed
                    ),
                ));
                continue;
            }
            let Some(asset) = clip.asset.as_ref() else {
                warnings.push(timeline_warning(
                    "timeline_audio_missing_asset",
                    format!("audio clip `{}` has no asset reference", clip.id),
                ));
                continue;
            };
            let Some(source) = source_for(asset) else {
                warnings.push(timeline_warning(
                    "timeline_audio_missing_asset",
                    format!("audio clip `{}` asset `{asset}` is not available", clip.id),
                ));
                continue;
            };
            let channels = usize::from(source.channels);
            if source.sample_rate == 0
                || channels == 0
                || channels > 2
                || source.samples.len() % channels != 0
            {
                warnings.push(timeline_warning(
                    "timeline_audio_format",
                    format!(
                        "audio clip `{}` asset `{asset}` must be mono or stereo PCM16 with whole frames",
                        clip.id
                    ),
                ));
                continue;
            }
            let source_frames = source.samples.len() / channels;
            if source_frames == 0 {
                warnings.push(timeline_warning(
                    "timeline_audio_format",
                    format!("audio clip `{}` asset `{asset}` has no samples", clip.id),
                ));
                continue;
            }
            let source_rate = f64::from(source.sample_rate);
            let source_start = clip.source_in.as_seconds()
                + (play_start - clip.start.as_seconds()).max(0.0);
            let mut source_duration = play_end - play_start;
            if let Some(source_out) = clip.source_out {
                let available = source_out.as_seconds() - source_start;
                if available <= 0.0 {
                    continue;
                }
                source_duration = source_duration.min(available);
            }
            if !source_start.is_finite() || source_start < 0.0 {
                warnings.push(timeline_warning(
                    "timeline_audio_range",
                    format!("audio clip `{}` has an invalid source start", clip.id),
                ));
                continue;
            }
            let start_position = source_start * source_rate;
            if !start_position.is_finite() || start_position >= source_frames as f64 {
                warnings.push(timeline_warning(
                    "timeline_audio_range",
                    format!("audio clip `{}` starts outside the source audio", clip.id),
                ));
                continue;
            }
            let desired_frames = (source_duration * output_rate).round();
            if !desired_frames.is_finite()
                || desired_frames < 1.0
                || desired_frames > usize::MAX as f64
            {
                continue;
            }
            let start_frame = start_position.floor() as usize;
            let available_source = source_frames.saturating_sub(start_frame);
            let max_frames = ((available_source as f64) * output_rate / source_rate).floor();
            if !max_frames.is_finite() || max_frames < 1.0 || max_frames > usize::MAX as f64 {
                continue;
            }
            let output_frames = (desired_frames as usize).min(max_frames as usize);
            if output_frames == 0 {
                continue;
            }
            let offset_value = ((play_start - range_start) * output_rate).round();
            if !offset_value.is_finite()
                || offset_value < 0.0
                || offset_value > usize::MAX as f64
            {
                continue;
            }
            let offset = offset_value as usize;
            let clip_gain = if clip.gain.is_finite() && clip.gain >= 0.0 {
                clip.gain
            } else {
                0.0
            };
            let clip_start_seconds = clip.start.as_seconds();
            let play_offset = (play_start - clip_start_seconds).max(0.0);
            for frame in 0..output_frames {
                let target_frame = offset.saturating_add(frame);
                let Some(base) = target_frame.checked_mul(2) else {
                    break;
                };
                let Some(last) = base.checked_add(1) else {
                    break;
                };
                if last >= mix.len() {
                    break;
                }
                let position = start_position + frame as f64 * source_rate / output_rate;
                let index_floor = position.floor();
                if !index_floor.is_finite() || index_floor < 0.0 {
                    break;
                }
                let index = if index_floor >= source_frames as f64 {
                    source_frames - 1
                } else {
                    index_floor as usize
                };
                let next = (index + 1).min(source_frames - 1);
                let fraction = if index == next {
                    0.0
                } else {
                    (position - index as f64) as f32
                };
                let base_index = index * channels;
                let next_index = next * channels;
                let left_current = f32::from(source.samples[base_index]) / 32768.0;
                let left_next = f32::from(source.samples[next_index]) / 32768.0;
                let left = left_current + (left_next - left_current) * fraction;
                let right = if channels == 1 {
                    left
                } else {
                    let right_current = f32::from(source.samples[base_index + 1]) / 32768.0;
                    let right_next = f32::from(source.samples[next_index + 1]) / 32768.0;
                    right_current + (right_next - right_current) * fraction
                };
                let local_seconds = play_offset + frame as f64 / output_rate;
                let fade = clip.fade_gain_at_local_seconds(local_seconds);
                let gain = clip_gain * track_gain * fade;
                let left = (left * gain * left_pan).clamp(-1.0, 1.0);
                let right = (right * gain * right_pan).clamp(-1.0, 1.0);
                let left_sum = mix[base] + left;
                let right_sum = mix[last] + right;
                pre_clamp_peak = pre_clamp_peak
                    .max(left_sum.abs())
                    .max(right_sum.abs());
                if left_sum < -1.0 || left_sum > 1.0 {
                    clipped_samples += 1;
                }
                if right_sum < -1.0 || right_sum > 1.0 {
                    clipped_samples += 1;
                }
                mix[base] = left_sum.clamp(-1.0, 1.0);
                mix[last] = right_sum.clamp(-1.0, 1.0);
            }
            mixed_clips += 1;
        }
    }

    Ok(Some(TimelineAudioMix {
        sample_rate: TIMELINE_AUDIO_SAMPLE_RATE,
        channels: TIMELINE_AUDIO_CHANNELS,
        samples: mix,
        pre_clamp_peak,
        clipped_samples,
        mixed_clips,
        warnings,
    }))
}

#[cfg(test)]
mod tests {
    use ninocut_anim::{ClipId, ClipKind, Timeline, TimelineClip, Track, TrackId, TrackKind};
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

    #[test]
    fn clip_fades_track_gain_and_solo_shape_video_samples() {
        let mut timeline = timeline();
        timeline.tracks[0].clips[0].fade_in = Time::new(1, 1).unwrap();
        timeline.tracks[0].clips[0].gain = 0.25;
        timeline.tracks[0].gain = 0.5;
        let samples = sample_timeline(&timeline, Time::new(3, 2).unwrap()).unwrap();
        assert!((samples[0].fade_gain - 0.5).abs() < 0.001);
        assert!((samples[0].opacity - 0.5).abs() < 0.001);
        assert!((samples[0].clip_gain - 0.25).abs() < f32::EPSILON);
        assert!((samples[0].track_gain - 0.5).abs() < f32::EPSILON);
        assert!((samples[0].effective_gain - 0.0625).abs() < 0.001);

        let mut second_track =
            Track::new(TrackId::new("overlay").unwrap(), "Overlay", TrackKind::Video);
        second_track.clips.push(
            TimelineClip::new(
                ClipId::new("second").unwrap(),
                "Second",
                ClipKind::Image,
                Time::new(1, 1).unwrap(),
                Time::new(2, 1).unwrap(),
            )
            .with_asset(AssetId::new("second").unwrap()),
        );
        timeline.add_track(second_track).unwrap();
        assert_eq!(
            sample_timeline(&timeline, Time::new(3, 2).unwrap())
                .unwrap()
                .len(),
            2
        );
        timeline.tracks[0].solo = true;
        let samples = sample_timeline(&timeline, Time::new(3, 2).unwrap()).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].track, "video");
    }

    #[test]
    fn slide_transition_keeps_opacity_and_reports_progress() {
        let mut timeline = timeline();
        timeline.tracks[0].clips[0].transition_in = Some(
            ninocut_anim::Transition::new(
                ninocut_anim::TransitionKind::Slide,
                Time::new(1, 1).unwrap(),
            )
            .unwrap(),
        );
        let samples = sample_timeline(&timeline, Time::new(5, 4).unwrap()).unwrap();
        assert!((samples[0].opacity - 1.0).abs() < 0.001);
        assert_eq!(
            samples[0].transition,
            Some(ninocut_anim::TransitionKind::Slide)
        );
        assert!((samples[0].transition_progress.unwrap() - 0.25).abs() < 0.001);
    }

    fn tone_timeline() -> Timeline {
        let mut timeline =
            Timeline::new(FrameRate::new(30, 1).unwrap(), Time::new(1, 1).unwrap()).unwrap();
        let mut track = Track::new(TrackId::new("audio").unwrap(), "Audio", TrackKind::Audio);
        let mut clip = TimelineClip::new(
            ClipId::new("tone").unwrap(),
            "Tone",
            ClipKind::Audio,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
        )
        .with_asset(AssetId::new("tone.wav").unwrap());
        clip.gain = 0.5;
        clip.fade_in = Time::new(1, 2).unwrap();
        clip.fade_out = Time::new(1, 2).unwrap();
        track.clips.push(clip);
        track.gain = 0.5;
        timeline.add_track(track).unwrap();
        timeline
    }

    #[test]
    fn deterministic_mixer_applies_gain_pan_and_fades() {
        use super::{mix_timeline_audio, TimelineAudioBuffer};

        let timeline = tone_timeline();
        let source = || {
            TimelineAudioBuffer::new(48_000, 1, vec![10_000i16; 48_000])
        };
        let mix = mix_timeline_audio(
            &timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| Some(source()),
        )
        .unwrap()
        .expect("audio mix");
        assert_eq!(mix.sample_rate, 48_000);
        assert_eq!(mix.channels, 2);
        assert_eq!(mix.samples.len(), 48_000 * 2);
        assert_eq!(mix.mixed_clips, 1);
        let expected_base = 10_000.0 / 32768.0;
        let frame0 = [mix.samples[0], mix.samples[1]];
        assert!(frame0[0].abs() < 1.0e-6 && frame0[1].abs() < 1.0e-6);
        let quarter = (12_000 * 2) as usize;
        let expected_quarter = expected_base * 0.5 * 0.5 * 0.5;
        assert!((mix.samples[quarter] - expected_quarter).abs() < 1.0e-5);
        assert!((mix.samples[quarter + 1] - expected_quarter).abs() < 1.0e-5);
        let half = (24_000 * 2) as usize;
        let expected_half = expected_base * 0.5 * 0.5;
        assert!((mix.samples[half] - expected_half).abs() < 1.0e-5);
        let three_quarters = (36_000 * 2) as usize;
        let expected_three_quarters = expected_base * 0.5 * 0.5 * 0.5;
        assert!(
            (mix.samples[three_quarters] - expected_three_quarters).abs() < 1.0e-4,
            "got {} expected {}",
            mix.samples[three_quarters],
            expected_three_quarters
        );
        let repeat = mix_timeline_audio(
            &timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| Some(source()),
        )
        .unwrap()
        .expect("repeat mix");
        assert_eq!(repeat.samples, mix.samples);

        let pcm = mix.to_pcm16();
        assert_eq!(pcm.len(), mix.samples.len());
        assert_eq!(pcm[0], 0);

        let mut panned = tone_timeline();
        panned.tracks[0].pan = 1.0;
        panned.tracks[0].clips[0].fade_in = Time::ZERO;
        panned.tracks[0].clips[0].fade_out = Time::ZERO;
        let mix = mix_timeline_audio(
            &panned,
            Time::ZERO,
            Time::new(1, 2).unwrap(),
            |_| Some(TimelineAudioBuffer::new(48_000, 1, vec![10_000i16; 48_000])),
        )
        .unwrap()
        .expect("panned mix");
        assert!(mix.samples[0].abs() < 1.0e-6);
        assert!((mix.samples[1] - expected_base * 0.25).abs() < 1.0e-5);
    }

    #[test]
    fn mixer_reports_clean_and_clipped_metrics() {
        use super::{mix_timeline_audio, TimelineAudioBuffer};

        let timeline = tone_timeline();
        let clean = mix_timeline_audio(
            &timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| Some(TimelineAudioBuffer::new(48_000, 1, vec![10_000i16; 48_000])),
        )
        .unwrap()
        .expect("clean mix");
        let observed_peak = clean
            .samples
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert_eq!(clean.clipped_samples, 0);
        assert!((clean.pre_clamp_peak - observed_peak).abs() < 1.0e-6);
        assert!(clean.pre_clamp_peak <= 1.0);

        let mut clipped_timeline =
            Timeline::new(FrameRate::new(30, 1).unwrap(), Time::new(1, 1).unwrap()).unwrap();
        for index in 0..2 {
            let mut track = Track::new(
                TrackId::new(format!("audio-{index}")).unwrap(),
                "Audio",
                TrackKind::Audio,
            );
            let mut clip = TimelineClip::new(
                ClipId::new(format!("clip-{index}")).unwrap(),
                "Clip",
                ClipKind::Audio,
                Time::ZERO,
                Time::new(1, 1).unwrap(),
            )
            .with_asset(AssetId::new(format!("tone-{index}.wav")).unwrap());
            clip.fade_in = Time::ZERO;
            clip.fade_out = Time::ZERO;
            track.clips.push(clip);
            clipped_timeline.add_track(track).unwrap();
        }
        let clipped = mix_timeline_audio(
            &clipped_timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| {
                Some(TimelineAudioBuffer::new(
                    48_000,
                    2,
                    vec![i16::MAX; 48_000 * 2],
                ))
            },
        )
        .unwrap()
        .expect("clipped mix");
        assert_eq!(clipped.mixed_clips, 2);
        // The first clip sums to 0.99997 (inside range); the second clip pushes
        // every stereo output sample beyond 1.0, so each addition counts once.
        assert_eq!(clipped.clipped_samples, 48_000 * 2);
        assert!(clipped.pre_clamp_peak > 1.9);
        assert!(clipped.samples.iter().all(|sample| (*sample - 1.0).abs() < 1.0e-6));
        assert!(clipped.to_pcm16().iter().all(|sample| *sample == i16::MAX));
    }

    #[test]
    fn mixer_reports_missing_assets_and_skips_unsupported_speed() {
        use super::{mix_timeline_audio, TimelineAudioBuffer};

        let mut timeline = tone_timeline();
        timeline.tracks[0].clips[0].fade_in = Time::ZERO;
        timeline.tracks[0].clips[0].fade_out = Time::ZERO;
        let mix = mix_timeline_audio(
            &timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| None,
        )
        .unwrap()
        .expect("audio mix with missing asset");
        assert_eq!(mix.mixed_clips, 0);
        assert!(mix
            .warnings
            .iter()
            .any(|warning| warning.code == "timeline_audio_missing_asset"));
        assert!(mix.samples.iter().all(|sample| *sample == 0.0));

        let mut faster = timeline.clone();
        faster.tracks[0].clips[0].speed = 2.0;
        let mix = mix_timeline_audio(
            &faster,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| Some(TimelineAudioBuffer::new(48_000, 2, vec![0i16; 96_000])),
        )
        .unwrap()
        .expect("audio mix with speed warning");
        assert_eq!(mix.mixed_clips, 0);
        assert!(mix
            .warnings
            .iter()
            .any(|warning| warning.code == "timeline_audio_speed"));
    }

    #[test]
    fn mixer_returns_none_without_audible_audio_tracks() {
        use super::mix_timeline_audio;

        let timeline = timeline();
        assert!(mix_timeline_audio(
            &timeline,
            Time::ZERO,
            Time::new(1, 1).unwrap(),
            |_| None
        )
        .unwrap()
        .is_none());
    }
}
