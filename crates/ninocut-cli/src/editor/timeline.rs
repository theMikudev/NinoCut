//! Timeline, track, clip, transition, and marker handlers.

use std::cmp::Ordering;

use ninocut_anim::{
    ClipKind, Marker, Timeline, TimelineClip, Track, TrackKind, Transition, TransitionKind,
};
use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, Time};
use ninocut_engine::Project;
use serde_json::json;

use crate::editor::common::{
    anim_error, finish, load_project, optional_time, parse_asset_id, parse_clip_id,
    parse_frame_rate_arg, parse_track_id, project_payload, required_time, save_project,
};
use crate::editor_cli::{
    TimelineClipCommand, TimelineCommand, TimelineMarkerCommand, TimelineTrackCommand,
    TimelineTransitionCommand,
};
use crate::output::Output;

fn time_cmp(left: Time, right: Time) -> Ordering {
    (i128::from(left.numerator) * i128::from(right.denominator))
        .cmp(&(i128::from(right.numerator) * i128::from(left.denominator)))
}

fn parse_track_kind(value: &str) -> Result<TrackKind, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "video" => Ok(TrackKind::Video),
        "audio" => Ok(TrackKind::Audio),
        "text" => Ok(TrackKind::Text),
        "group" => Ok(TrackKind::Group),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown track kind `{other}`; use video, audio, text, or group"),
        )),
    }
}

fn parse_clip_kind(value: &str) -> Result<ClipKind, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "video" => Ok(ClipKind::Video),
        "audio" => Ok(ClipKind::Audio),
        "text" => Ok(ClipKind::Text),
        "group" => Ok(ClipKind::Group),
        "image" => Ok(ClipKind::Image),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown clip kind `{other}`; use video, audio, text, group, or image"),
        )),
    }
}

fn parse_transition_kind(value: &str) -> Result<TransitionKind, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "cross_dissolve" | "cross-dissolve" => Ok(TransitionKind::CrossDissolve),
        "fade" => Ok(TransitionKind::Fade),
        "wipe" => Ok(TransitionKind::Wipe),
        "slide" => Ok(TransitionKind::Slide),
        "dip_to_color" | "dip-to-color" => Ok(TransitionKind::DipToColor),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unknown transition kind `{other}`; use cross_dissolve, fade, wipe, slide, or dip_to_color"
            ),
        )),
    }
}

fn parse_edge(value: &str) -> Result<(&'static str, (bool, bool)), ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "in" => Ok(("in", (true, false))),
        "out" => Ok(("out", (false, true))),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown transition edge `{other}`; use in or out"),
        )),
    }
}

fn timeline_summary(timeline: &Timeline) -> serde_json::Value {
    let clips: usize = timeline
        .tracks
        .iter()
        .map(|track| track.clips.len())
        .sum();
    json!({
        "frame_rate": timeline.frame_rate,
        "duration": timeline.duration,
        "duration_frames": timeline.duration_frames(),
        "in_point": timeline.in_point,
        "out_point": timeline.out_point,
        "tracks": timeline.tracks.len(),
        "clips": clips,
        "markers": timeline.markers.len(),
    })
}

fn timeline_json(timeline: &Timeline) -> Result<serde_json::Value, ErrorInfo> {
    serde_json::to_value(timeline).map_err(|error| {
        ErrorInfo::new(ErrorCode::Internal, format!("serialize timeline: {error}"))
    })
}

fn clip_json(clip: &TimelineClip) -> Result<serde_json::Value, ErrorInfo> {
    serde_json::to_value(clip)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize clip: {error}")))
}

fn track_json(track: &Track) -> Result<serde_json::Value, ErrorInfo> {
    serde_json::to_value(track)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize track: {error}")))
}

fn marker_json(marker: &Marker) -> Result<serde_json::Value, ErrorInfo> {
    serde_json::to_value(marker)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize marker: {error}")))
}

fn no_timeline_error() -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidState,
        "project has no timeline; run `ninocut timeline create --duration <TIME>` or import OTIO first",
    )
}

fn require_timeline(project: &Project) -> Result<&Timeline, ErrorInfo> {
    project.timeline.as_ref().ok_or_else(no_timeline_error)
}

fn stored_timeline(project: &Project) -> Result<&Timeline, ErrorInfo> {
    project.timeline.as_ref().ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, "timeline missing after mutation")
    })
}

fn mutate_timeline<T, F>(project: &mut Project, mutate: F) -> Result<T, ErrorInfo>
where
    F: FnOnce(&mut Timeline) -> Result<T, ErrorInfo>,
{
    let mut candidate = project.timeline.clone().ok_or_else(no_timeline_error)?;
    let outcome = mutate(&mut candidate)?;
    candidate.validate().map_err(anim_error)?;
    project.timeline = Some(candidate);
    Ok(outcome)
}

fn add_transition_payload(
    payload: &mut serde_json::Value,
    timeline: &Timeline,
) -> Result<(), ErrorInfo> {
    payload["summary"] = timeline_summary(timeline);
    Ok(())
}

fn parse_add_transition(
    kind: Option<String>,
    duration: Option<String>,
    duration_frames: Option<u64>,
    fps: FrameRate,
    label: &str,
) -> Result<Option<Transition>, ErrorInfo> {
    match (kind, duration, duration_frames) {
        (None, None, None) => Ok(None),
        (Some(_), None, None) | (None, Some(_), _) | (None, None, Some(_)) => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} requires both kind and duration"),
        )),
        (Some(kind), duration, duration_frames) => {
            let kind = parse_transition_kind(&kind)?;
            let duration = required_time(duration, duration_frames, fps, "transition duration")?;
            Transition::new(kind, duration)
                .map(Some)
                .map_err(anim_error)
        }
    }
}

fn update_transition(
    existing: Option<Transition>,
    kind: Option<TransitionKind>,
    duration: Option<Time>,
    clear: bool,
    label: &str,
) -> Result<Option<Option<Transition>>, ErrorInfo> {
    if clear {
        if kind.is_some() || duration.is_some() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("clearing {label} conflicts with {label} fields"),
            ));
        }
        return Ok(Some(None));
    }
    if kind.is_none() && duration.is_none() {
        return Ok(None);
    }
    let kind = match kind {
        Some(kind) => kind,
        None => existing.map(|transition| transition.kind).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} does not exist yet; pass --kind and --duration"),
            )
        })?,
    };
    let duration = match duration {
        Some(duration) => duration,
        None => existing.map(|transition| transition.duration).ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} does not exist yet; pass --kind and --duration"),
            )
        })?,
    };
    let transition = Transition::new(kind, duration).map_err(anim_error)?;
    Ok(Some(Some(transition)))
}

pub fn dispatch(
    command: TimelineCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        TimelineCommand::Info {
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            match &project.timeline {
                Some(timeline) => {
                    payload["exists"] = json!(true);
                    payload["timeline"] = timeline_json(timeline)?;
                    payload["summary"] = timeline_summary(timeline);
                    if output.is_json() {
                        output.success("timeline.info", &payload)
                    } else {
                        println!(
                            "timeline {} frames, {} track(s), {} marker(s)",
                            timeline.duration_frames(),
                            timeline.tracks.len(),
                            timeline.markers.len()
                        );
                        Ok(())
                    }
                }
                None => {
                    payload["exists"] = json!(false);
                    payload["timeline"] = serde_json::Value::Null;
                    payload["summary"] = serde_json::Value::Null;
                    if output.is_json() {
                        output.success("timeline.info", &payload)
                    } else {
                        println!("no timeline in {}", project_file.display());
                        Ok(())
                    }
                }
            }
        }
        TimelineCommand::Create {
            duration,
            duration_frames,
            fps,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            if project.timeline.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    "project already has a timeline; use timeline set-duration to change it",
                ));
            }
            let frame_rate = match fps {
                Some(value) => parse_frame_rate_arg(&value, "timeline frame rate")?,
                None => project.fps,
            };
            let duration =
                required_time(duration, duration_frames, frame_rate, "timeline duration")?;
            let timeline = Timeline::new(frame_rate, duration).map_err(anim_error)?;
            project.timeline = Some(timeline);
            save_project(&project_file, &project, session_id)?;
            let saved = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["created"] = json!(true);
            payload["timeline"] = timeline_json(saved)?;
            payload["summary"] = timeline_summary(saved);
            finish(
                output,
                "timeline.create",
                payload,
                format!(
                    "created timeline with duration {} ({} frames)",
                    saved.duration,
                    saved.duration_frames()
                ),
            )
        }
        TimelineCommand::SetDuration {
            duration,
            duration_frames,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let created = project.timeline.is_none();
            if created {
                let duration =
                    required_time(duration, duration_frames, project.fps, "timeline duration")?;
                let timeline = Timeline::new(project.fps, duration).map_err(anim_error)?;
                project.timeline = Some(timeline);
            } else {
                let frame_rate = project
                    .timeline
                    .as_ref()
                    .map(|timeline| timeline.frame_rate)
                    .unwrap_or(project.fps);
                let duration =
                    required_time(duration, duration_frames, frame_rate, "timeline duration")?;
                mutate_timeline(&mut project, |timeline| {
                    timeline.set_duration(duration).map_err(anim_error)
                })?;
            }
            save_project(&project_file, &project, session_id)?;
            let saved = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["created"] = json!(created);
            payload["timeline"] = timeline_json(saved)?;
            payload["summary"] = timeline_summary(saved);
            finish(
                output,
                "timeline.set-duration",
                payload,
                format!(
                    "set timeline duration to {} ({} frames)",
                    saved.duration,
                    saved.duration_frames()
                ),
            )
        }
        TimelineCommand::SetInOut {
            in_time,
            in_frame,
            out_time,
            out_frame,
            clear_in,
            clear_out,
            project: project_arg,
        } => {
            if clear_in && (in_time.is_some() || in_frame.is_some()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-in conflicts with --in/--in-frame",
                ));
            }
            if clear_out && (out_time.is_some() || out_frame.is_some()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-out conflicts with --out/--out-frame",
                ));
            }
            let in_change = in_time.is_some() || in_frame.is_some() || clear_in;
            let out_change = out_time.is_some() || out_frame.is_some() || clear_out;
            if !in_change && !out_change {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "set-in-out requires --in/--in-frame, --out/--out-frame, --clear-in, or --clear-out",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let new_in_value = if clear_in {
                Some(None)
            } else {
                optional_time(in_time, in_frame, frame_rate, "timeline in point")?
                    .map(Some)
            };
            let new_out_value = if clear_out {
                Some(None)
            } else {
                optional_time(out_time, out_frame, frame_rate, "timeline out point")?
                    .map(Some)
            };
            mutate_timeline(&mut project, |timeline| {
                let new_in = match new_in_value {
                    Some(value) => value,
                    None => timeline.in_point,
                };
                let new_out = match new_out_value {
                    Some(value) => value,
                    None => timeline.out_point,
                };
                timeline.set_in_out(new_in, new_out).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let saved = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["timeline"] = timeline_json(saved)?;
            payload["summary"] = timeline_summary(saved);
            finish(
                output,
                "timeline.set-in-out",
                payload,
                format!(
                    "set timeline in/out to {:?}/{:?}",
                    saved.in_point, saved.out_point
                ),
            )
        }
        TimelineCommand::Track { command } => dispatch_track(command, session_id, output),
        TimelineCommand::Clip { command } => dispatch_clip(command, session_id, output),
        TimelineCommand::Transition { command } => {
            dispatch_transition(command, session_id, output)
        }
        TimelineCommand::Marker { command } => dispatch_marker(command, session_id, output),
        TimelineCommand::Audio { project: project_arg } => {
            crate::editor::audio::timeline_audio(project_arg, session_id, output)
        }
    }
}

fn dispatch_track(
    command: TimelineTrackCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        TimelineTrackCommand::Add {
            id,
            name,
            kind,
            muted,
            locked,
            gain,
            pan,
            solo,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            require_timeline(&project)?;
            let track_id = parse_track_id(&id)?;
            let kind = parse_track_kind(&kind)?;
            let mut track = Track::new(
                track_id.clone(),
                name.unwrap_or_else(|| track_id.to_string()),
                kind,
            );
            track.muted = muted.unwrap_or(false);
            track.locked = locked.unwrap_or(false);
            if let Some(value) = gain {
                track.gain = value;
            }
            if let Some(value) = pan {
                track.pan = value;
            }
            track.solo = solo.unwrap_or(false);
            mutate_timeline(&mut project, |timeline| {
                timeline.add_track(track).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let track = timeline
                .track(&track_id)
                .map(track_json)
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(track_id.to_string());
            payload["track"] = track;
            payload["tracks"] = json!(timeline.tracks.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.track.add",
                payload,
                format!("added timeline track `{track_id}`"),
            )
        }
        TimelineTrackCommand::Update {
            track,
            name,
            muted,
            locked,
            gain,
            pan,
            solo,
            project: project_arg,
        } => {
            if name.is_none()
                && muted.is_none()
                && locked.is_none()
                && gain.is_none()
                && pan.is_none()
                && solo.is_none()
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "track update requires --name, --muted, --locked, --gain, --pan, or --solo",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            require_timeline(&project)?;
            let track_id = parse_track_id(&track)?;
            mutate_timeline(&mut project, |timeline| {
                let target = timeline
                    .tracks
                    .iter_mut()
                    .find(|candidate| candidate.id == track_id)
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline track `{track_id}` does not exist"),
                        )
                    })?;
                if let Some(name) = &name {
                    target.name = name.clone();
                }
                if let Some(muted) = muted {
                    target.muted = muted;
                }
                if let Some(locked) = locked {
                    target.locked = locked;
                }
                if let Some(gain) = gain {
                    target.gain = gain;
                }
                if let Some(pan) = pan {
                    target.pan = pan;
                }
                if let Some(solo) = solo {
                    target.solo = solo;
                }
                Ok(())
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let track_value = timeline
                .track(&track_id)
                .map(track_json)
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(track_id.to_string());
            payload["track"] = track_value;
            payload["tracks"] = json!(timeline.tracks.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.track.update",
                payload,
                format!("updated timeline track `{track_id}`"),
            )
        }
        TimelineTrackCommand::Remove {
            track,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            require_timeline(&project)?;
            let track_id = parse_track_id(&track)?;
            let removed = mutate_timeline(&mut project, |timeline| {
                timeline.remove_track(&track_id).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(track_id.to_string());
            payload["removed"] = track_json(&removed)?;
            payload["tracks"] = json!(timeline.tracks.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.track.remove",
                payload,
                format!("removed timeline track `{track_id}`"),
            )
        }
        TimelineTrackCommand::List {
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let timeline = require_timeline(&project)?;
            let tracks = timeline
                .tracks
                .iter()
                .map(track_json)
                .collect::<Result<Vec<_>, _>>()?;
            let count = tracks.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["tracks"] = json!(tracks);
            payload["count"] = json!(count);
            payload["summary"] = timeline_summary(timeline);
            if output.is_json() {
                output.success("timeline.track.list", &payload)
            } else if tracks.is_empty() {
                println!("timeline has no tracks");
                Ok(())
            } else {
                for track in &tracks {
                    println!(
                        "{} ({}) muted={} locked={} clips={}",
                        track["id"].as_str().unwrap_or("?"),
                        track["kind"].as_str().unwrap_or("?"),
                        track["muted"],
                        track["locked"],
                        track["clips"].as_array().map_or(0, Vec::len)
                    );
                }
                Ok(())
            }
        }
    }
}

fn dispatch_clip(
    command: TimelineClipCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        TimelineClipCommand::Add {
            track,
            id,
            name,
            kind,
            asset,
            start,
            start_frame,
            duration,
            duration_frames,
            source_in,
            source_in_frame,
            source_out,
            source_out_frame,
            speed,
            gain,
            fade_in,
            fade_in_frames,
            fade_out,
            fade_out_frames,
            transition_in_kind,
            transition_in_duration,
            transition_in_duration_frames,
            transition_out_kind,
            transition_out_duration,
            transition_out_duration_frames,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let track_id = parse_track_id(&track)?;
            if require_timeline(&project)?.track(&track_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("timeline track `{track_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&id)?;
            let kind = parse_clip_kind(&kind)?;
            let asset = match asset {
                Some(value) => Some(parse_asset_id(&value)?),
                None => None,
            };
            let start = optional_time(start, start_frame, frame_rate, "clip start")?
                .unwrap_or(Time::ZERO);
            let duration = required_time(duration, duration_frames, frame_rate, "clip duration")?;
            let source_in = optional_time(source_in, source_in_frame, frame_rate, "clip source_in")?
                .unwrap_or(Time::ZERO);
            let source_out =
                optional_time(source_out, source_out_frame, frame_rate, "clip source_out")?;
            let fade_in = optional_time(fade_in, fade_in_frames, frame_rate, "clip fade_in")?
                .unwrap_or(Time::ZERO);
            let fade_out = optional_time(fade_out, fade_out_frames, frame_rate, "clip fade_out")?
                .unwrap_or(Time::ZERO);
            let transition_in = parse_add_transition(
                transition_in_kind,
                transition_in_duration,
                transition_in_duration_frames,
                frame_rate,
                "transition-in",
            )?;
            let transition_out = parse_add_transition(
                transition_out_kind,
                transition_out_duration,
                transition_out_duration_frames,
                frame_rate,
                "transition-out",
            )?;
            let mut clip = TimelineClip::new(
                clip_id.clone(),
                name.unwrap_or_else(|| clip_id.to_string()),
                kind,
                start,
                duration,
            );
            clip.asset = asset;
            clip.source_in = source_in;
            clip.source_out = source_out;
            clip.fade_in = fade_in;
            clip.fade_out = fade_out;
            if let Some(speed) = speed {
                clip.speed = speed;
            }
            if let Some(gain) = gain {
                clip.gain = gain;
            }
            clip.transition_in = transition_in;
            clip.transition_out = transition_out;
            mutate_timeline(&mut project, |timeline| {
                timeline.add_clip(&track_id, clip).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let saved = timeline
                .clip(&clip_id)
                .map(|(_, clip)| clip_json(clip))
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["track"] = json!(track_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["clip"] = saved;
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.clip.add",
                payload,
                format!("added timeline clip `{clip_id}` to track `{track_id}`"),
            )
        }
        TimelineClipCommand::Update {
            clip,
            track,
            name,
            kind,
            asset,
            clear_asset,
            start,
            start_frame,
            duration,
            duration_frames,
            source_in,
            source_in_frame,
            source_out,
            source_out_frame,
            clear_source_out,
            speed,
            gain,
            fade_in,
            fade_in_frames,
            clear_fade_in,
            fade_out,
            fade_out_frames,
            clear_fade_out,
            transition_in_kind,
            transition_in_duration,
            transition_in_duration_frames,
            clear_transition_in,
            transition_out_kind,
            transition_out_duration,
            transition_out_duration_frames,
            clear_transition_out,
            project: project_arg,
        } => {
            if clear_asset && asset.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-asset conflicts with --asset",
                ));
            }
            if clear_source_out && (source_out.is_some() || source_out_frame.is_some()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-source-out conflicts with --source-out/--source-out-frame",
                ));
            }
            if clear_fade_in && (fade_in.is_some() || fade_in_frames.is_some()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-fade-in conflicts with --fade-in/--fade-in-frames",
                ));
            }
            if clear_fade_out && (fade_out.is_some() || fade_out_frames.is_some()) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--clear-fade-out conflicts with --fade-out/--fade-out-frames",
                ));
            }
            let has_any = track.is_some()
                || name.is_some()
                || kind.is_some()
                || asset.is_some()
                || clear_asset
                || start.is_some()
                || start_frame.is_some()
                || duration.is_some()
                || duration_frames.is_some()
                || source_in.is_some()
                || source_in_frame.is_some()
                || source_out.is_some()
                || source_out_frame.is_some()
                || clear_source_out
                || speed.is_some()
                || gain.is_some()
                || fade_in.is_some()
                || fade_in_frames.is_some()
                || clear_fade_in
                || fade_out.is_some()
                || fade_out_frames.is_some()
                || clear_fade_out
                || transition_in_kind.is_some()
                || transition_in_duration.is_some()
                || transition_in_duration_frames.is_some()
                || clear_transition_in
                || transition_out_kind.is_some()
                || transition_out_duration.is_some()
                || transition_out_duration_frames.is_some()
                || clear_transition_out;
            if !has_any {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "clip update requires at least one field flag",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let clip_id = parse_clip_id(&clip)?;
            if require_timeline(&project)?.clip(&clip_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("timeline clip `{clip_id}` does not exist"),
                ));
            }
            let new_track = match track {
                Some(track) => {
                    let id = parse_track_id(&track)?;
                    if require_timeline(&project)?.track(&id).is_none() {
                        return Err(ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline track `{id}` does not exist"),
                        ));
                    }
                    Some(id)
                }
                None => None,
            };
            let parsed_kind = match kind {
                Some(kind) => Some(parse_clip_kind(&kind)?),
                None => None,
            };
            let parsed_asset = match asset {
                Some(asset) => Some(parse_asset_id(&asset)?),
                None => None,
            };
            let parsed_start = optional_time(start, start_frame, frame_rate, "clip start")?;
            let parsed_duration =
                optional_time(duration, duration_frames, frame_rate, "clip duration")?;
            let parsed_source_in =
                optional_time(source_in, source_in_frame, frame_rate, "clip source_in")?;
            let parsed_source_out =
                optional_time(source_out, source_out_frame, frame_rate, "clip source_out")?;
            let parsed_fade_in =
                optional_time(fade_in, fade_in_frames, frame_rate, "clip fade_in")?;
            let parsed_fade_out =
                optional_time(fade_out, fade_out_frames, frame_rate, "clip fade_out")?;
            let parsed_transition_in_kind = match transition_in_kind {
                Some(kind) => Some(parse_transition_kind(&kind)?),
                None => None,
            };
            let parsed_transition_in_duration = optional_time(
                transition_in_duration,
                transition_in_duration_frames,
                frame_rate,
                "transition-in duration",
            )?;
            let parsed_transition_out_kind = match transition_out_kind {
                Some(kind) => Some(parse_transition_kind(&kind)?),
                None => None,
            };
            let parsed_transition_out_duration = optional_time(
                transition_out_duration,
                transition_out_duration_frames,
                frame_rate,
                "transition-out duration",
            )?;
            let (target_track_id, _) = {
                let timeline = require_timeline(&project)?;
                let (current_track, _) = timeline.clip(&clip_id).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("timeline clip `{clip_id}` does not exist"),
                    )
                })?;
                let target = new_track
                    .clone()
                    .unwrap_or_else(|| current_track.id.clone());
                (target, current_track.id.clone())
            };
            mutate_timeline(&mut project, |timeline| {
                let mut found = timeline.remove_clip(&clip_id).map_err(anim_error)?;
                if let Some(name) = &name {
                    found.name = name.clone();
                }
                if let Some(kind) = parsed_kind {
                    found.kind = kind;
                }
                if clear_asset {
                    found.asset = None;
                } else if let Some(asset) = &parsed_asset {
                    found.asset = Some(asset.clone());
                }
                if let Some(start) = parsed_start {
                    found.start = start;
                }
                if let Some(duration) = parsed_duration {
                    found.duration = duration;
                }
                if let Some(source_in) = parsed_source_in {
                    found.source_in = source_in;
                }
                if clear_source_out {
                    found.source_out = None;
                } else if let Some(source_out) = parsed_source_out {
                    found.source_out = Some(source_out);
                }
                if let Some(speed) = speed {
                    found.speed = speed;
                }
                if let Some(gain) = gain {
                    found.gain = gain;
                }
                if clear_fade_in {
                    found.fade_in = Time::ZERO;
                } else if let Some(fade_in) = parsed_fade_in {
                    found.fade_in = fade_in;
                }
                if clear_fade_out {
                    found.fade_out = Time::ZERO;
                } else if let Some(fade_out) = parsed_fade_out {
                    found.fade_out = fade_out;
                }
                if let Some(new_transition) = update_transition(
                    found.transition_in,
                    parsed_transition_in_kind,
                    parsed_transition_in_duration,
                    clear_transition_in,
                    "transition-in",
                )? {
                    found.transition_in = new_transition;
                }
                if let Some(new_transition) = update_transition(
                    found.transition_out,
                    parsed_transition_out_kind,
                    parsed_transition_out_duration,
                    clear_transition_out,
                    "transition-out",
                )? {
                    found.transition_out = new_transition;
                }
                timeline
                    .add_clip(&target_track_id, found)
                    .map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let saved = timeline
                .clip(&clip_id)
                .map(|(track, clip)| {
                    Ok::<_, ErrorInfo>(json!({
                        "track": track.id.to_string(),
                        "clip": clip_json(clip)?,
                    }))
                })
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(clip_id.to_string());
            payload["track"] = json!(target_track_id.to_string());
            payload["clip"] = saved["clip"].clone();
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.clip.update",
                payload,
                format!("updated timeline clip `{clip_id}`"),
            )
        }
        TimelineClipCommand::Remove {
            clip,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            require_timeline(&project)?;
            let clip_id = parse_clip_id(&clip)?;
            let removed = mutate_timeline(&mut project, |timeline| {
                timeline.remove_clip(&clip_id).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(clip_id.to_string());
            payload["removed"] = clip_json(&removed)?;
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.clip.remove",
                payload,
                format!("removed timeline clip `{clip_id}`"),
            )
        }
        TimelineClipCommand::List {
            track,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let timeline = require_timeline(&project)?;
            let filter = match track {
                Some(track) => {
                    let id = parse_track_id(&track)?;
                    if timeline.track(&id).is_none() {
                        return Err(ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline track `{id}` does not exist"),
                        ));
                    }
                    Some(id)
                }
                None => None,
            };
            let mut clips = Vec::new();
            for track in &timeline.tracks {
                if let Some(filter) = &filter {
                    if &track.id != filter {
                        continue;
                    }
                }
                for clip in &track.clips {
                    clips.push(json!({
                        "track": track.id.to_string(),
                        "clip": clip_json(clip)?,
                    }));
                }
            }
            let count = clips.len();
            let mut payload = project_payload(&project_file, session_id);
            if let Some(id) = &filter {
                payload["track"] = json!(id.to_string());
            }
            payload["clips"] = json!(clips);
            payload["count"] = json!(count);
            payload["summary"] = timeline_summary(timeline);
            if output.is_json() {
                output.success("timeline.clip.list", &payload)
            } else if clips.is_empty() {
                println!("timeline has no clips");
                Ok(())
            } else {
                for entry in &clips {
                    println!(
                        "{}: {} ({}) start={} duration={}",
                        entry["track"],
                        entry["clip"]["id"].as_str().unwrap_or("?"),
                        entry["clip"]["kind"].as_str().unwrap_or("?"),
                        entry["clip"]["start"],
                        entry["clip"]["duration"]
                    );
                }
                Ok(())
            }
        }
    }
}

fn dispatch_transition(
    command: TimelineTransitionCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        TimelineTransitionCommand::Set {
            clip,
            edge,
            kind,
            duration,
            duration_frames,
            project: project_arg,
        } => {
            let (edge_name, (is_in, is_out)) = parse_edge(&edge)?;
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let clip_id = parse_clip_id(&clip)?;
            let kind = parse_transition_kind(&kind)?;
            let duration = required_time(duration, duration_frames, frame_rate, "transition duration")?;
            let transition = Transition::new(kind, duration).map_err(anim_error)?;
            mutate_timeline(&mut project, |timeline| {
                let track_id = timeline
                    .clip(&clip_id)
                    .map(|(track, _)| track.id.clone())
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline clip `{clip_id}` does not exist"),
                        )
                    })?;
                let mut found = timeline.remove_clip(&clip_id).map_err(anim_error)?;
                if is_in {
                    found.transition_in = Some(transition);
                }
                if is_out {
                    found.transition_out = Some(transition);
                }
                timeline.add_clip(&track_id, found).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let saved = timeline
                .clip(&clip_id)
                .map(|(_, clip)| clip_json(clip))
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(clip_id.to_string());
            payload["edge"] = json!(edge_name);
            payload["clip"] = saved;
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.transition.set",
                payload,
                format!("set {edge_name} transition on clip `{clip_id}`"),
            )
        }
        TimelineTransitionCommand::Clear {
            clip,
            edge,
            project: project_arg,
        } => {
            let (edge_name, (is_in, is_out)) = parse_edge(&edge)?;
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            require_timeline(&project)?;
            let clip_id = parse_clip_id(&clip)?;
            mutate_timeline(&mut project, |timeline| {
                let track_id = timeline
                    .clip(&clip_id)
                    .map(|(track, _)| track.id.clone())
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline clip `{clip_id}` does not exist"),
                        )
                    })?;
                let mut found = timeline.remove_clip(&clip_id).map_err(anim_error)?;
                if is_in {
                    found.transition_in = None;
                }
                if is_out {
                    found.transition_out = None;
                }
                timeline.add_clip(&track_id, found).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let saved = timeline
                .clip(&clip_id)
                .map(|(_, clip)| clip_json(clip))
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(clip_id.to_string());
            payload["edge"] = json!(edge_name);
            payload["cleared"] = json!(true);
            payload["clip"] = saved;
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.transition.clear",
                payload,
                format!("cleared {edge_name} transition on clip `{clip_id}`"),
            )
        }
    }
}

fn dispatch_marker(
    command: TimelineMarkerCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        TimelineMarkerCommand::Add {
            time,
            frame,
            name,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let time = required_time(time, frame, frame_rate, "marker time")?;
            let marker = Marker::new(time, name.unwrap_or_default());
            let marker_copy = marker.clone();
            mutate_timeline(&mut project, |timeline| {
                timeline.add_marker(marker).map_err(anim_error)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["marker"] = marker_json(&marker_copy)?;
            payload["markers"] = json!(timeline.markers.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.marker.add",
                payload,
                format!("added marker `{}` at {}", marker_copy.name, marker_copy.time),
            )
        }
        TimelineMarkerCommand::Update {
            time,
            frame,
            new_time,
            new_frame,
            name,
            project: project_arg,
        } => {
            if new_time.is_none() && new_frame.is_none() && name.is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "marker update requires --new-time/--new-frame or --name",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let existing_time = required_time(time, frame, frame_rate, "marker time")?;
            let parsed_new_time =
                optional_time(new_time, new_frame, frame_rate, "new marker time")?;
            let updated_marker = mutate_timeline(&mut project, |timeline| {
                let position = timeline
                    .markers
                    .iter()
                    .position(|marker| time_cmp(marker.time, existing_time) == Ordering::Equal)
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline has no marker at {existing_time}"),
                        )
                    })?;
                let marker = &mut timeline.markers[position];
                if let Some(new_time) = parsed_new_time {
                    marker.time = new_time;
                }
                if let Some(name) = &name {
                    marker.name = name.clone();
                }
                let updated = marker.clone();
                timeline
                    .markers
                    .sort_by(|left, right| time_cmp(left.time, right.time));
                Ok(updated)
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["previous_time"] = json!(existing_time);
            payload["marker"] = marker_json(&updated_marker)?;
            payload["markers"] = json!(timeline.markers.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.marker.update",
                payload,
                format!("updated marker at {existing_time}"),
            )
        }
        TimelineMarkerCommand::Remove {
            time,
            frame,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let frame_rate = require_timeline(&project)?.frame_rate;
            let existing_time = required_time(time, frame, frame_rate, "marker time")?;
            let removed = mutate_timeline(&mut project, |timeline| {
                let position = timeline
                    .markers
                    .iter()
                    .position(|marker| time_cmp(marker.time, existing_time) == Ordering::Equal)
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("timeline has no marker at {existing_time}"),
                        )
                    })?;
                Ok(timeline.markers.remove(position))
            })?;
            save_project(&project_file, &project, session_id)?;
            let timeline = stored_timeline(&project)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["removed"] = marker_json(&removed)?;
            payload["markers"] = json!(timeline.markers.len());
            add_transition_payload(&mut payload, timeline)?;
            finish(
                output,
                "timeline.marker.remove",
                payload,
                format!("removed marker at {existing_time}"),
            )
        }
        TimelineMarkerCommand::List {
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let timeline = require_timeline(&project)?;
            let markers = timeline
                .markers
                .iter()
                .map(marker_json)
                .collect::<Result<Vec<_>, _>>()?;
            let count = markers.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["markers"] = json!(markers);
            payload["count"] = json!(count);
            payload["summary"] = timeline_summary(timeline);
            if output.is_json() {
                output.success("timeline.marker.list", &payload)
            } else if markers.is_empty() {
                println!("timeline has no markers");
                Ok(())
            } else {
                for marker in &markers {
                    println!(
                        "{:>8} {}",
                        marker["time"].to_string(),
                        marker["name"].as_str().unwrap_or("")
                    );
                }
                Ok(())
            }
        }
    }
}
