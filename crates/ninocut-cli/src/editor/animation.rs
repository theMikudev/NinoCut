//! Animation clip, channel, and keyframe authoring commands.

use std::cmp::Ordering;

use ninocut_anim::{
    AnimationChannel, AnimationClip, ChannelModifier, ClipId, Keyframe, PropertyPath,
};
use ninocut_core::{ErrorCode, ErrorInfo, FrameRate, NodeId, Time};
use ninocut_engine::Project;
use serde::Deserialize;
use serde_json::json;

use crate::editor::common::{
    anim_error, finish, load_project, optional_time, parse_anim_value, parse_clip_id,
    parse_easing_arg, parse_frame_rate_arg, parse_node_id, parse_property_path,
    parse_rational_time, project_payload, read_session_text_file, required_time, save_project,
    scene_error, ProjectArg,
};

const MAX_IMPORT_JSON_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct KeyframesDocument {
    keyframes: Vec<Keyframe>,
}

fn parse_keyframes_document(raw: &str) -> Result<Vec<Keyframe>, ErrorInfo> {
    let trimmed = raw.trim_start();
    let parsed = if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<Keyframe>>(raw)
    } else if trimmed.starts_with('{') {
        serde_json::from_str::<KeyframesDocument>(raw).map(|document| document.keyframes)
    } else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "keyframe JSON must be an array or an object with a keyframes array",
        ));
    };
    parsed.map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid keyframe JSON: {error}"),
        )
    })
}
use crate::editor_cli::{
    AnimationChannelCommand, AnimationClipCommand, AnimationCommand, AnimationKeyframeCommand,
    AnimationModifierCommand, ChannelModifierArg,
};
use crate::output::Output;

fn time_cmp(left: Time, right: Time) -> Ordering {
    (i128::from(left.numerator) * i128::from(right.denominator))
        .cmp(&(i128::from(right.numerator) * i128::from(left.denominator)))
}

fn signed_frames_time(frames: i64, rate: FrameRate) -> Result<Time, ErrorInfo> {
    let numerator = i128::from(frames) * i128::from(rate.denominator);
    let numerator = i64::try_from(numerator).map_err(|_| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("frame offset {frames} is out of range for frame rate"),
        )
    })?;
    Time::new(numerator, i64::from(rate.numerator)).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid frame offset {frames}: {error}"),
        )
    })
}

fn channel_json(channel: &AnimationChannel) -> Result<serde_json::Value, ErrorInfo> {
    let mut value = serde_json::to_value(channel).map_err(|error| {
        ErrorInfo::new(ErrorCode::Internal, format!("serialize channel: {error}"))
    })?;
    if let Some(object) = value.as_object_mut() {
        object.insert("path_text".to_owned(), json!(channel.path.to_string()));
    }
    Ok(value)
}

fn clip_json(clip: &AnimationClip) -> Result<serde_json::Value, ErrorInfo> {
    serde_json::to_value(clip)
        .map_err(|error| ErrorInfo::new(ErrorCode::Internal, format!("serialize clip: {error}")))
}

fn find_clip(scene: &ninocut_scene::Scene, node: &NodeId, clip: &ClipId) -> Result<AnimationClip, ErrorInfo> {
    scene
        .animations_for(node)
        .iter()
        .find(|candidate| &candidate.id == clip)
        .cloned()
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::NotFound,
                format!("node `{node}` has no animation clip `{clip}`"),
            )
        })
}

fn store_clip(
    scene: &mut ninocut_scene::Scene,
    node: &NodeId,
    original: AnimationClip,
    updated: AnimationClip,
) -> Result<(), ErrorInfo> {
    updated.validate().map_err(anim_error)?;
    scene.detach_animation(node, &updated.id).map_err(scene_error)?;
    if let Err(error) = scene.attach_animation(node, updated) {
        let _ = scene.attach_animation(node, original);
        return Err(scene_error(error));
    }
    Ok(())
}

fn mutate_clip<T, F>(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    node: &str,
    clip: &str,
    mutate: F,
) -> Result<(std::path::PathBuf, Project, NodeId, ClipId, T), ErrorInfo>
where
    F: FnOnce(&mut AnimationClip) -> Result<T, ErrorInfo>,
{
    let (project_file, mut project) = load_project(project_arg.project, session_id)?;
    let node_id = parse_node_id(node)?;
    if project.scene.node(&node_id).is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{node_id}` does not exist"),
        ));
    }
    let clip_id = parse_clip_id(clip)?;
    let original = find_clip(&project.scene, &node_id, &clip_id)?;
    let mut updated = original.clone();
    let outcome = mutate(&mut updated)?;
    store_clip(&mut project.scene, &node_id, original, updated)?;
    save_project(&project_file, &project, session_id)?;
    Ok((project_file, project, node_id, clip_id, outcome))
}

fn require_channel<'a>(
    clip: &'a AnimationClip,
    path: &PropertyPath,
) -> Result<&'a AnimationChannel, ErrorInfo> {
    clip.channel(path).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::NotFound,
            format!(
                "clip `{}` has no channel `{path}`",
                clip.id
            ),
        )
    })
}

pub fn dispatch(
    command: AnimationCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AnimationCommand::Clip { command } => dispatch_clip(command, session_id, output),
        AnimationCommand::Channel { command } => dispatch_channel(command, session_id, output),
        AnimationCommand::Keyframe { command } => {
            dispatch_keyframe(command, session_id, output)
        }
        AnimationCommand::Modifier { command } => {
            dispatch_modifier(command, session_id, output)
        }
        AnimationCommand::Evaluate {
            node,
            clip,
            path,
            frame,
            time,
            fps,
            project: project_arg,
        } => dispatch_evaluate(
            project_arg,
            session_id,
            &node,
            clip,
            path,
            frame,
            time,
            fps,
            output,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_evaluate(
    project_arg: ProjectArg,
    session_id: Option<&str>,
    node: &str,
    clip: Option<String>,
    path: Option<String>,
    frame: Option<u64>,
    time: Option<String>,
    fps: Option<String>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let (project_file, project) = load_project(project_arg.project, session_id)?;
    let node_id = parse_node_id(node)?;
    if project.scene.node(&node_id).is_none() {
        return Err(ErrorInfo::new(
            ErrorCode::NotFound,
            format!("scene node `{node_id}` does not exist"),
        ));
    }
    if frame.is_some() && time.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "--frame conflicts with --time; specify only one timeline position",
        ));
    }
    let frame_rate = match fps.as_deref() {
        Some(value) => parse_frame_rate_arg(value, "--fps")?,
        None => project.fps,
    };
    let timeline_time = match time {
        Some(value) => parse_rational_time(&value, "--time")?,
        None => Time::from_frames(frame.unwrap_or(0), frame_rate),
    };
    let filter = path
        .as_deref()
        .map(parse_property_path)
        .transpose()?;
    let path_text = filter.as_ref().map(ToString::to_string);
    let animated = !project.scene.animations_for(&node_id).is_empty();
    let mut payload = project_payload(&project_file, session_id);
    payload["node"] = json!(node_id.to_string());
    payload["animated"] = json!(animated);
    payload["path"] = json!(path_text.as_deref());
    if project
        .scene
        .node(&node_id)
        .is_some_and(|node| node.adjustment)
    {
        payload["adjustment"] = json!(true);
    }

    let human;
    if let Some(clip_ref) = clip.as_deref() {
        let clip_id = parse_clip_id(clip_ref)?;
        let clip = find_clip(&project.scene, &node_id, &clip_id)?;
        let local = clip.local_time(timeline_time).map_err(anim_error)?;
        let active = local.is_some();
        let mut values = serde_json::Map::new();
        let local_time_json = match local {
            Some(local_time) => {
                let sample = clip.evaluate_local_time(local_time).map_err(anim_error)?;
                for (path, value) in sample.iter() {
                    if filter.as_ref().is_some_and(|wanted| wanted != path) {
                        continue;
                    }
                    let serialized = serde_json::to_value(value).map_err(|error| {
                        ErrorInfo::new(
                            ErrorCode::Internal,
                            format!("serialize evaluated animation value: {error}"),
                        )
                    })?;
                    values.insert(path.to_string(), serialized);
                }
                serde_json::to_value(local_time).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialize clip local time: {error}"),
                    )
                })?
            }
            None => serde_json::Value::Null,
        };
        payload["clip_id"] = json!(clip_id.to_string());
        payload["active"] = json!(active);
        payload["clip"] = json!({
            "id": clip_id.to_string(),
            "name": clip.name,
            "start": clip.start,
            "duration": clip.duration,
        });
        payload["local_time"] = local_time_json;
        payload["values"] = serde_json::Value::Object(values);
        human = if active {
            format!(
                "node `{node_id}` clip `{clip_id}` active at local time {}/{} with {} value(s){}",
                payload["local_time"]["numerator"].as_i64().unwrap_or(0),
                payload["local_time"]["denominator"].as_i64().unwrap_or(1),
                payload["values"].as_object().map_or(0, serde_json::Map::len),
                path_text
                    .as_deref()
                    .map(|value| format!(" (path {value})"))
                    .unwrap_or_default()
            )
        } else {
            format!("node `{node_id}` clip `{clip_id}` is inactive at the requested timeline time")
        };
    } else {
        let sample = project
            .scene
            .evaluate_node_animations(&node_id, timeline_time)
            .map_err(scene_error)?;
        let mut values = serde_json::Map::new();
        for (path, value) in sample.iter() {
            if filter.as_ref().is_some_and(|wanted| wanted != path) {
                continue;
            }
            let serialized = serde_json::to_value(value).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize evaluated animation value: {error}"),
                )
            })?;
            values.insert(path.to_string(), serialized);
        }
        let time_json = serde_json::to_value(timeline_time).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("serialize evaluated animation time: {error}"),
            )
        })?;
        let frame_index = timeline_time.frame_at(frame_rate);
        payload["time"] = time_json;
        payload["frame"] = json!(frame_index);
        payload["fps"] = json!(format!(
            "{}/{}",
            frame_rate.numerator, frame_rate.denominator
        ));
        payload["values"] = serde_json::Value::Object(values);
        human = format!(
            "node `{node_id}` at frame {frame_index} ({} fps) has {} value(s){}",
            format!("{}/{}", frame_rate.numerator, frame_rate.denominator),
            payload["values"].as_object().map_or(0, serde_json::Map::len),
            path_text
                .as_deref()
                .map(|value| format!(" (path {value})"))
                .unwrap_or_default()
        );
    }
    finish(output, "animation.evaluate", payload, human)
}

fn dispatch_clip(
    command: AnimationClipCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AnimationClipCommand::Add {
            node,
            id,
            name,
            start,
            start_frame,
            duration,
            duration_frames,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&id)?;
            let start = optional_time(start, start_frame, project.fps, "animation clip start")?
                .unwrap_or(Time::ZERO);
            let duration =
                required_time(duration, duration_frames, project.fps, "animation clip duration")?;
            let mut clip = AnimationClip::new(
                clip_id.clone(),
                name.unwrap_or_else(|| clip_id.to_string()),
                duration,
            )
            .map_err(anim_error)?;
            clip.start = start;
            clip.validate().map_err(anim_error)?;
            project
                .scene
                .attach_animation(&node_id, clip)
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let clips = project.scene.animations_for(&node_id);
            let saved = clips
                .iter()
                .find(|candidate| candidate.id == clip_id)
                .map(clip_json)
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["clip"] = saved;
            payload["clips"] = json!(clips.len());
            finish(
                output,
                "animation.clip.add",
                payload,
                format!("attached animation clip `{clip_id}` to node `{node_id}`"),
            )
        }
        AnimationClipCommand::Remove { node, clip, project: project_arg } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let removed = project
                .scene
                .detach_animation(&node_id, &clip_id)
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let remaining = project.scene.animations_for(&node_id).len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["removed"] = clip_json(&removed)?;
            payload["clips"] = json!(remaining);
            finish(
                output,
                "animation.clip.remove",
                payload,
                format!("removed animation clip `{clip_id}` from node `{node_id}`"),
            )
        }
        AnimationClipCommand::Import {
            node,
            file,
            replace,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let raw = read_session_text_file(
                &file,
                session_id,
                "animation clip import",
                MAX_IMPORT_JSON_BYTES,
            )?;
            let clip: AnimationClip = serde_json::from_str(&raw).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid animation clip JSON: {error}"),
                )
            })?;
            clip.validate().map_err(anim_error)?;
            let clip_id = clip.id.clone();
            let existing = project
                .scene
                .animations_for(&node_id)
                .iter()
                .any(|candidate| candidate.id == clip_id);
            if existing && !replace {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "node `{node_id}` already has animation clip `{clip_id}`; pass --replace to replace it"
                    ),
                ));
            }
            if existing {
                let previous = project
                    .scene
                    .detach_animation(&node_id, &clip_id)
                    .map_err(scene_error)?;
                if let Err(error) = project.scene.attach_animation(&node_id, clip.clone()) {
                    let _ = project.scene.attach_animation(&node_id, previous);
                    return Err(scene_error(error));
                }
            } else {
                project
                    .scene
                    .attach_animation(&node_id, clip.clone())
                    .map_err(scene_error)?;
            }
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let keyframes: usize = saved
                .channels
                .iter()
                .map(|channel| channel.keyframes.len())
                .sum();
            let modifiers: usize = saved
                .channels
                .iter()
                .map(|channel| channel.modifiers.len())
                .sum();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["replaced"] = json!(existing);
            payload["channels"] = json!(saved.channels.len());
            payload["keyframes"] = json!(keyframes);
            payload["modifiers"] = json!(modifiers);
            payload["clip"] = clip_json(&saved)?;
            finish(
                output,
                "animation.clip.import",
                payload,
                format!(
                    "{} animation clip `{clip_id}` on node `{node_id}` ({} channel(s), {} keyframe(s), {} modifier(s))",
                    if existing { "replaced" } else { "imported" },
                    saved.channels.len(),
                    keyframes,
                    modifiers
                ),
            )
        }
        AnimationClipCommand::List {
            node_positional,
            node,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_filter = match node.or(node_positional) {
                Some(node) => {
                    let id = parse_node_id(&node)?;
                    if project.scene.node(&id).is_none() {
                        return Err(ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("scene node `{id}` does not exist"),
                        ));
                    }
                    Some(id)
                }
                None => None,
            };
            let mut clips = Vec::new();
            for node_id in project.scene.preorder() {
                if let Some(filter) = &node_filter {
                    if &node_id != filter {
                        continue;
                    }
                }
                for clip in project.scene.animations_for(&node_id) {
                    clips.push(json!({
                        "node": node_id.to_string(),
                        "clip": clip_json(clip)?,
                    }));
                }
            }
            let count = clips.len();
            let mut payload = project_payload(&project_file, session_id);
            if let Some(id) = &node_filter {
                payload["node"] = json!(id.to_string());
            }
            payload["clips"] = json!(clips);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("animation.clip.list", &payload)
            } else if clips.is_empty() {
                println!("no animation clips");
                Ok(())
            } else {
                for entry in &clips {
                    println!(
                        "{}: {} ({} channel(s))",
                        entry["node"],
                        entry["clip"]["id"].as_str().unwrap_or("?"),
                        entry["clip"]["channels"].as_array().map_or(0, Vec::len)
                    );
                }
                Ok(())
            }
        }
        AnimationClipCommand::Show {
            node,
            clip,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let found = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["clip"] = clip_json(&found)?;
            if output.is_json() {
                output.success("animation.clip.show", &payload)
            } else {
                println!(
                    "clip `{}` on `{}`: start={} duration={} channels={}",
                    found.id,
                    node_id,
                    found.start,
                    found.duration,
                    found.channels.len()
                );
                Ok(())
            }
        }
        AnimationClipCommand::Update {
            node,
            clip,
            name,
            start,
            start_frame,
            duration,
            duration_frames,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let start_time = optional_time(start, start_frame, project.fps, "animation clip start")?;
            let duration_time =
                optional_time(duration, duration_frames, project.fps, "animation clip duration")?;
            if name.is_none() && start_time.is_none() && duration_time.is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "animation clip update requires --name, --start/--start-frame, or --duration/--duration-frames",
                ));
            }
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            if let Some(name) = name {
                updated.name = name;
            }
            if let Some(start) = start_time {
                updated.start = start;
            }
            if let Some(duration) = duration_time {
                updated.duration = duration;
            }
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(clip_id.to_string());
            payload["clip"] = clip_json(&saved)?;
            finish(
                output,
                "animation.clip.update",
                payload,
                format!(
                    "updated clip `{}` on `{}`: start={} duration={}",
                    saved.id, node_id, saved.start, saved.duration
                ),
            )
        }
        AnimationClipCommand::Duplicate {
            node,
            clip,
            new_id,
            name,
            start,
            start_frame,
            offset_frames,
            offset_time,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let source_id = parse_clip_id(&clip)?;
            let source = find_clip(&project.scene, &node_id, &source_id)?;
            let new_id = parse_clip_id(&new_id)?;
            if project
                .scene
                .animations_for(&node_id)
                .iter()
                .any(|existing| existing.id == new_id)
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("node `{node_id}` already has animation clip `{new_id}`"),
                ));
            }
            let absolute_start = optional_time(start, start_frame, project.fps, "animation clip start")?;
            let has_relative_offset = offset_frames.is_some() || offset_time.is_some();
            let relative_offset = match (offset_frames, offset_time) {
                (Some(_), Some(_)) => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "--offset-frames conflicts with --offset-time",
                    ));
                }
                (Some(frames), None) => signed_frames_time(frames, project.fps)?,
                (None, Some(time)) => parse_rational_time(&time, "offset time")?,
                (None, None) => Time::ZERO,
            };
            if absolute_start.is_some() && has_relative_offset {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--start/--start-frame conflicts with --offset-frames/--offset-time",
                ));
            }
            let new_start = match absolute_start {
                Some(start) => start,
                None => source.start.checked_add(relative_offset).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "duplicated clip start overflows rational time",
                    )
                })?,
            };
            if new_start.numerator < 0 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "duplicated clip start must not be negative",
                ));
            }
            let mut candidate = project.clone();
            let mut duplicated = source.clone();
            duplicated.id = new_id.clone();
            if let Some(name) = name {
                duplicated.name = name;
            }
            duplicated.start = new_start;
            duplicated.validate().map_err(anim_error)?;
            candidate
                .scene
                .attach_animation(&node_id, duplicated)
                .map_err(scene_error)?;
            save_project(&project_file, &candidate, session_id)?;
            let saved = find_clip(&candidate.scene, &node_id, &new_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(new_id.to_string());
            payload["source_id"] = json!(source_id.to_string());
            payload["clip"] = clip_json(&saved)?;
            payload["clips"] = json!(candidate.scene.animations_for(&node_id).len());
            finish(
                output,
                "animation.clip.duplicate",
                payload,
                format!(
                    "duplicated clip `{source_id}` as `{new_id}` on `{node_id}` (start={})",
                    saved.start
                ),
            )
        }
        AnimationClipCommand::Stagger {
            source_node,
            clip,
            nodes,
            offset_frames,
            id_prefix,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let source_node_id = parse_node_id(&source_node)?;
            if project.scene.node(&source_node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{source_node_id}` does not exist"),
                ));
            }
            let source_clip_id = parse_clip_id(&clip)?;
            let source = find_clip(&project.scene, &source_node_id, &source_clip_id)?;
            let target_parts: Vec<&str> = nodes
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect();
            if target_parts.is_empty() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--nodes must list at least one target node id",
                ));
            }
            let prefix = id_prefix.unwrap_or_else(|| source_clip_id.to_string());
            let mut candidate = project.clone();
            let mut entries = Vec::with_capacity(target_parts.len());
            let mut generated_ids = std::collections::BTreeSet::new();
            for (index, part) in target_parts.iter().enumerate() {
                let target_id = parse_node_id(part)?;
                if candidate.scene.node(&target_id).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("scene node `{target_id}` does not exist"),
                    ));
                }
                let index_i64 = i64::try_from(index).map_err(|_| {
                    ErrorInfo::new(ErrorCode::InvalidArgument, "too many stagger targets")
                })?;
                let frames = offset_frames.checked_mul(index_i64).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "stagger offset frames overflow",
                    )
                })?;
                let delta = signed_frames_time(frames, project.fps)?;
                let new_start = source.start.checked_add(delta).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "staggered clip start overflows rational time",
                    )
                })?;
                if new_start.numerator < 0 {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "staggered clip start for node `{target_id}` is negative"
                        ),
                    ));
                }
                let generated = format!("{prefix}-{index}");
                let new_id = parse_clip_id(&generated)?;
                if !generated_ids.insert(new_id.clone())
                    || candidate
                        .scene
                        .animations_for(&target_id)
                        .iter()
                        .any(|existing| existing.id == new_id)
                {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "node `{target_id}` already has animation clip `{new_id}`"
                        ),
                    ));
                }
                let mut staggered = source.clone();
                staggered.id = new_id.clone();
                staggered.start = new_start;
                staggered.validate().map_err(anim_error)?;
                candidate
                    .scene
                    .attach_animation(&target_id, staggered)
                    .map_err(scene_error)?;
                let saved = find_clip(&candidate.scene, &target_id, &new_id)?;
                entries.push(json!({
                    "node": target_id.to_string(),
                    "id": new_id.to_string(),
                    "clip": clip_json(&saved)?,
                }));
            }
            save_project(&project_file, &candidate, session_id)?;
            let count = entries.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["source_node"] = json!(source_node_id.to_string());
            payload["source_clip"] = json!(source_clip_id.to_string());
            payload["clips"] = json!(entries);
            payload["count"] = json!(count);
            finish(
                output,
                "animation.clip.stagger",
                payload,
                format!(
                    "staggered clip `{source_clip_id}` to {count} node(s) with offset {offset_frames} frame(s)"
                ),
            )
        }
    }
}

fn dispatch_channel(
    command: AnimationChannelCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AnimationChannelCommand::Add {
            node,
            clip,
            path,
            time,
            frame,
            value,
            easing,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let path = parse_property_path(&path)?;
            let time = required_time(time, frame, project.fps, "keyframe time")?;
            let value = parse_anim_value(&path, &value)?;
            let easing = parse_easing_arg(easing.as_deref())?;
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            let channel = AnimationChannel::new(
                path.clone(),
                vec![Keyframe::with_easing(time, value, easing)],
            )
            .map_err(anim_error)?;
            updated.add_channel(channel).map_err(anim_error)?;
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let saved = project
                .scene
                .animations_for(&node_id)
                .iter()
                .find(|candidate| candidate.id == clip_id)
                .and_then(|saved| saved.channel(&path))
                .map(channel_json)
                .transpose()?
                .unwrap_or(serde_json::Value::Null);
            let channels = find_clip(&project.scene, &node_id, &clip_id)?.channels.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["channel"] = saved;
            payload["channels"] = json!(channels);
            finish(
                output,
                "animation.channel.add",
                payload,
                format!(
                    "added channel `{path}` to clip `{clip_id}` on node `{node_id}`"
                ),
            )
        }
        AnimationChannelCommand::Remove {
            node,
            clip,
            path,
            project: project_arg,
        } => {
            let path = parse_property_path(&path)?;
            let (project_file, project, node_id, clip_id, removed) =
                mutate_clip(project_arg, session_id, &node, &clip, |clip| {
                    let position = clip
                        .channels
                        .iter()
                        .position(|channel| channel.path == path)
                        .ok_or_else(|| {
                            ErrorInfo::new(
                                ErrorCode::NotFound,
                                format!("clip `{}` has no channel `{path}`", clip.id),
                            )
                        })?;
                    Ok(clip.channels.remove(position))
                })?;
            let channels = find_clip(&project.scene, &node_id, &clip_id)?.channels.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["removed"] = channel_json(&removed)?;
            payload["channels"] = json!(channels);
            finish(
                output,
                "animation.channel.remove",
                payload,
                format!(
                    "removed channel `{path}` from clip `{clip_id}` on node `{node_id}`"
                ),
            )
        }
        AnimationChannelCommand::SetKeyframes {
            node,
            clip,
            path,
            file,
            create,
            project: project_arg,
        } => {
            let path = parse_property_path(&path)?;
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let raw = read_session_text_file(
                &file,
                session_id,
                "keyframe JSON",
                MAX_IMPORT_JSON_BYTES,
            )?;
            let keyframes = parse_keyframes_document(&raw)?;
            let mut updated = original.clone();
            let created = if let Some(position) = updated
                .channels
                .iter()
                .position(|channel| channel.path == path)
            {
                let modifiers = updated.channels[position].modifiers.clone();
                let mut channel = AnimationChannel::new(path.clone(), keyframes).map_err(anim_error)?;
                channel.modifiers = modifiers;
                channel.validate().map_err(anim_error)?;
                updated.channels[position] = channel;
                false
            } else {
                if !create {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!(
                            "clip `{clip_id}` has no channel `{path}`; pass --create to create it"
                        ),
                    ));
                }
                let channel = AnimationChannel::new(path.clone(), keyframes).map_err(anim_error)?;
                updated.channels.push(channel);
                true
            };
            store_clip(&mut project.scene, &node_id, original, updated)?;
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let saved_channel = require_channel(&saved, &path)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["created"] = json!(created);
            payload["keyframes"] = json!(saved_channel.keyframes.len());
            payload["modifiers"] = json!(saved_channel.modifiers.len());
            payload["channel"] = channel_json(saved_channel)?;
            finish(
                output,
                "animation.channel.set-keyframes",
                payload,
                format!(
                    "{} channel `{path}` on clip `{clip_id}` for node `{node_id}` with {} keyframe(s) and {} modifier(s)",
                    if created { "created" } else { "updated" },
                    saved_channel.keyframes.len(),
                    saved_channel.modifiers.len()
                ),
            )
        }
        AnimationChannelCommand::List {
            node,
            clip,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let found = find_clip(&project.scene, &node_id, &clip_id)?;
            let channels = found
                .channels
                .iter()
                .map(channel_json)
                .collect::<Result<Vec<_>, _>>()?;
            let count = channels.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["channels"] = json!(channels);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("animation.channel.list", &payload)
            } else if channels.is_empty() {
                println!("clip `{clip_id}` has no channels");
                Ok(())
            } else {
                for channel in &channels {
                    println!(
                        "{}: {} keyframe(s)",
                        channel["path_text"].as_str().unwrap_or("?"),
                        channel["keyframes"].as_array().map_or(0, Vec::len)
                    );
                }
                Ok(())
            }
        }
        AnimationChannelCommand::Shift {
            node,
            clip,
            path,
            frames,
            time,
            project: project_arg,
        } => {
            if frames.is_some() == time.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "channel shift requires exactly one of --frames or --time",
                ));
            }
            let path = parse_property_path(&path)?;
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let delta = match (frames, time) {
                (Some(frames), None) => signed_frames_time(frames, project.fps)?,
                (None, Some(value)) => parse_rational_time(&value, "shift time")?,
                _ => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        "channel shift requires exactly one of --frames or --time",
                    ));
                }
            };
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            let clip_duration = updated.duration;
            let channel = updated
                .channels
                .iter_mut()
                .find(|channel| channel.path == path)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("clip `{clip_id}` has no channel `{path}`"),
                    )
                })?;
            let mut shifted_times = Vec::with_capacity(channel.keyframes.len());
            for keyframe in &channel.keyframes {
                let new_time = keyframe.time.checked_add(delta).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "shifting channel `{path}` overflows keyframe time {}",
                            keyframe.time
                        ),
                    )
                })?;
                if new_time.numerator < 0 {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "shifting channel `{path}` would move keyframe {} before 0",
                            keyframe.time
                        ),
                    ));
                }
                if time_cmp(new_time, clip_duration) == Ordering::Greater {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "shifting channel `{path}` would move keyframe {} to {} outside the clip duration {}; hint: extend the clip with `ninocut animation clip update`",
                            keyframe.time, new_time, clip_duration
                        ),
                    ));
                }
                shifted_times.push(new_time);
            }
            for (keyframe, new_time) in channel.keyframes.iter_mut().zip(shifted_times) {
                keyframe.time = new_time;
            }
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let saved_channel = require_channel(&saved, &path)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["channel"] = channel_json(saved_channel)?;
            payload["keyframes"] = json!(saved_channel.keyframes.len());
            finish(
                output,
                "animation.channel.shift",
                payload,
                format!(
                    "shifted {} keyframe(s) of `{path}` in clip `{clip_id}` by {delta}",
                    saved_channel.keyframes.len()
                ),
            )
        }
    }
}

fn dispatch_modifier(
    command: AnimationModifierCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AnimationModifierCommand::List {
            node,
            clip,
            path,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let found = find_clip(&project.scene, &node_id, &clip_id)?;
            let filter = match path {
                Some(path) => Some(parse_property_path(&path)?),
                None => None,
            };
            if let Some(filter) = &filter {
                if found.channel(filter).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("clip `{clip_id}` has no channel `{filter}`"),
                    ));
                }
            }
            let mut modifiers = Vec::new();
            for channel in &found.channels {
                if let Some(filter) = &filter {
                    if &channel.path != filter {
                        continue;
                    }
                }
                for modifier in &channel.modifiers {
                    modifiers.push(json!({
                        "path": channel.path.to_string(),
                        "path_text": channel.path.to_string(),
                        "type": modifier.kind,
                        "count": modifier.count,
                    }));
                }
            }
            let count = modifiers.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            if let Some(filter) = &filter {
                payload["path"] = json!(filter.to_string());
            }
            payload["modifiers"] = json!(modifiers);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("animation.modifier.list", &payload)
            } else if modifiers.is_empty() {
                println!("clip `{clip_id}` has no channel modifiers");
                Ok(())
            } else {
                for entry in &modifiers {
                    println!(
                        "{}: {} count={}",
                        entry["path"].as_str().unwrap_or("?"),
                        entry["type"].as_str().unwrap_or("?"),
                        entry["count"]
                    );
                }
                Ok(())
            }
        }
        AnimationModifierCommand::Add {
            node,
            clip,
            path,
            modifier_type,
            count,
            project: project_arg,
        } => {
            if count == Some(0) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "modifier count must be at least 1",
                ));
            }
            let path = parse_property_path(&path)?;
            let (project_file, project, node_id, clip_id, modifier) =
                mutate_clip(project_arg, session_id, &node, &clip, |clip| {
                    let clip_label = clip.id.to_string();
                    let channel = clip.channels.iter_mut().find(|channel| channel.path == path).ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("clip `{clip_label}` has no channel `{path}`"),
                        )
                    })?;
                    if !channel.modifiers.is_empty() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidState,
                            format!(
                                "channel `{path}` already has a modifier; remove it first with `ninocut animation modifier remove`"
                            ),
                        ));
                    }
                    let kind = match modifier_type {
                        ChannelModifierArg::Loop => ninocut_anim::ChannelModifierKind::Loop,
                        ChannelModifierArg::PingPong => ninocut_anim::ChannelModifierKind::PingPong,
                    };
                    let modifier = ChannelModifier::new(kind, count);
                    channel.modifiers = vec![modifier];
                    Ok(modifier)
                })?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let channel = require_channel(&saved, &path)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["modifier"] = serde_json::to_value(&modifier).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize modifier: {error}"))
            })?;
            payload["modifiers"] = serde_json::to_value(&channel.modifiers).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize modifiers: {error}"))
            })?;
            payload["channel"] = channel_json(channel)?;
            finish(
                output,
                "animation.modifier.add",
                payload,
                format!("added modifier to `{path}` in clip `{clip_id}` on node `{node_id}`"),
            )
        }
        AnimationModifierCommand::Remove {
            node,
            clip,
            path,
            project: project_arg,
        } => {
            let path = parse_property_path(&path)?;
            let (project_file, project, node_id, clip_id, removed) =
                mutate_clip(project_arg, session_id, &node, &clip, |clip| {
                    let clip_label = clip.id.to_string();
                    let channel = clip.channels.iter_mut().find(|channel| channel.path == path).ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("clip `{clip_label}` has no channel `{path}`"),
                        )
                    })?;
                    if channel.modifiers.is_empty() {
                        return Err(ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("channel `{path}` has no modifier"),
                        ));
                    }
                    Ok(channel.modifiers.remove(0))
                })?;
            let saved = find_clip(&project.scene, &node_id, &clip_id)?;
            let channel = require_channel(&saved, &path)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["removed"] = serde_json::to_value(&removed).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize modifier: {error}"))
            })?;
            payload["modifiers"] = serde_json::to_value(&channel.modifiers).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize modifiers: {error}"))
            })?;
            finish(
                output,
                "animation.modifier.remove",
                payload,
                format!("removed modifier from `{path}` in clip `{clip_id}` on node `{node_id}`"),
            )
        }
    }
}

fn dispatch_keyframe(
    command: AnimationKeyframeCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        AnimationKeyframeCommand::Add {
            node,
            clip,
            path,
            time,
            frame,
            value,
            easing,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let path = parse_property_path(&path)?;
            let time = required_time(time, frame, project.fps, "keyframe time")?;
            let value = parse_anim_value(&path, &value)?;
            let easing = parse_easing_arg(easing.as_deref())?;
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            let channel = updated
                .channels
                .iter_mut()
                .find(|channel| channel.path == path)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("clip `{clip_id}` has no channel `{path}`"),
                    )
                })?;
            if channel
                .keyframes
                .iter()
                .any(|existing| time_cmp(existing.time, time) == Ordering::Equal)
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("channel `{path}` already has a keyframe at {time}"),
                ));
            }
            channel
                .keyframes
                .push(Keyframe::with_easing(time, value, easing));
            channel
                .keyframes
                .sort_by(|left, right| time_cmp(left.time, right.time));
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let stored = find_clip(&project.scene, &node_id, &clip_id)?;
            let channel = require_channel(&stored, &path)?;
            let keyframe = channel
                .keyframes
                .iter()
                .find(|keyframe| time_cmp(keyframe.time, time) == Ordering::Equal)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize keyframe: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let count = channel.keyframes.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["keyframe"] = keyframe;
            payload["keyframes"] = json!(count);
            finish(
                output,
                "animation.keyframe.add",
                payload,
                format!(
                    "added keyframe at {time} to `{path}` in clip `{clip_id}`"
                ),
            )
        }
        AnimationKeyframeCommand::Update {
            node,
            clip,
            path,
            time,
            frame,
            new_time,
            new_frame,
            value,
            easing,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let path = parse_property_path(&path)?;
            let existing_time = required_time(time, frame, project.fps, "keyframe time")?;
            let parsed_value = match &value {
                Some(value) => Some(parse_anim_value(&path, value)?),
                None => None,
            };
            let parsed_easing = match &easing {
                Some(value) => Some(parse_easing_arg(Some(value))?),
                None => None,
            };
            let parsed_new_time =
                optional_time(new_time, new_frame, project.fps, "new keyframe time")?;
            if parsed_value.is_none() && parsed_easing.is_none() && parsed_new_time.is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "keyframe update requires --new-time/--new-frame, --value, or --easing",
                ));
            }
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            let channel = updated
                .channels
                .iter_mut()
                .find(|channel| channel.path == path)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("clip `{clip_id}` has no channel `{path}`"),
                    )
                })?;
            let keyframe = channel
                .keyframes
                .iter_mut()
                .find(|keyframe| time_cmp(keyframe.time, existing_time) == Ordering::Equal)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("channel `{path}` has no keyframe at {existing_time}"),
                    )
                })?;
            if let Some(new_time) = parsed_new_time {
                keyframe.time = new_time;
            }
            if let Some(value) = parsed_value {
                keyframe.value = value;
            }
            if let Some(easing) = parsed_easing {
                keyframe.easing = easing;
            }
            channel
                .keyframes
                .sort_by(|left, right| time_cmp(left.time, right.time));
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let stored = find_clip(&project.scene, &node_id, &clip_id)?;
            let channel = require_channel(&stored, &path)?;
            let target_time = parsed_new_time.unwrap_or(existing_time);
            let keyframe = channel
                .keyframes
                .iter()
                .find(|keyframe| time_cmp(keyframe.time, target_time) == Ordering::Equal)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize keyframe: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let count = channel.keyframes.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["previous_time"] = json!(existing_time);
            payload["keyframe"] = keyframe;
            payload["keyframes"] = json!(count);
            finish(
                output,
                "animation.keyframe.update",
                payload,
                format!(
                    "updated keyframe on `{path}` in clip `{clip_id}`"
                ),
            )
        }
        AnimationKeyframeCommand::Remove {
            node,
            clip,
            path,
            time,
            frame,
            project: project_arg,
        } => {
            let path = parse_property_path(&path)?;
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let existing_time = required_time(time, frame, project.fps, "keyframe time")?;
            let original = find_clip(&project.scene, &node_id, &clip_id)?;
            let mut updated = original.clone();
            let channel = updated
                .channels
                .iter_mut()
                .find(|channel| channel.path == path)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("clip `{clip_id}` has no channel `{path}`"),
                    )
                })?;
            let position = channel
                .keyframes
                .iter()
                .position(|keyframe| time_cmp(keyframe.time, existing_time) == Ordering::Equal)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("channel `{path}` has no keyframe at {existing_time}"),
                    )
                })?;
            if channel.keyframes.len() == 1 {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    "removing the last keyframe would leave an empty channel; remove the channel instead",
                ));
            }
            let removed = channel.keyframes.remove(position);
            store_clip(&mut project.scene, &node_id, original, updated)?;
            save_project(&project_file, &project, session_id)?;
            let count = find_clip(&project.scene, &node_id, &clip_id)?
                .channel(&path)
                .map_or(0, |channel| channel.keyframes.len());
            let removed_value = serde_json::to_value(&removed).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize keyframe: {error}"))
            })?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            payload["path"] = json!(path.to_string());
            payload["removed"] = removed_value;
            payload["keyframes"] = json!(count);
            finish(
                output,
                "animation.keyframe.remove",
                payload,
                format!(
                    "removed keyframe at {existing_time} from `{path}` in clip `{clip_id}`"
                ),
            )
        }
        AnimationKeyframeCommand::List {
            node,
            clip,
            path,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            if project.scene.node(&node_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                ));
            }
            let clip_id = parse_clip_id(&clip)?;
            let found = find_clip(&project.scene, &node_id, &clip_id)?;
            let filter = match path {
                Some(path) => Some(parse_property_path(&path)?),
                None => None,
            };
            let mut channels = Vec::new();
            for channel in &found.channels {
                if let Some(filter) = &filter {
                    if &channel.path != filter {
                        continue;
                    }
                }
                channels.push(channel_json(channel)?);
            }
            if filter.is_some() && channels.is_empty() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!(
                        "clip `{clip_id}` has no channel `{}`",
                        filter.as_ref().map(ToString::to_string).unwrap_or_default()
                    ),
                ));
            }
            let count: usize = channels
                .iter()
                .map(|channel| {
                    channel["keyframes"].as_array().map_or(0, Vec::len)
                })
                .sum();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["clip"] = json!(clip_id.to_string());
            if let Some(filter) = &filter {
                payload["path"] = json!(filter.to_string());
            }
            payload["channels"] = json!(channels);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("animation.keyframe.list", &payload)
            } else if channels.is_empty() {
                println!("clip `{clip_id}` has no keyframes");
                Ok(())
            } else {
                for channel in &channels {
                    println!("channel {}:", channel["path_text"].as_str().unwrap_or("?"));
                    if let Some(keyframes) = channel["keyframes"].as_array() {
                        for keyframe in keyframes {
                            println!(
                                "  {} = {} easing={}",
                                keyframe["time"],
                                keyframe["value"],
                                keyframe["easing"]
                            );
                        }
                    }
                }
                Ok(())
            }
        }
    }
}
