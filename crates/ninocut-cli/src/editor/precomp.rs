//! Precomposition definition authoring and inspection commands.

use std::collections::BTreeMap;

use ninocut_anim::AnimationClip;
use ninocut_core::{Color, ErrorCode, ErrorInfo, NodeId, PrecompId, Time};
use ninocut_scene::{
    Node, NodeKind, PrecompDefinition, Scene, TimeRemap, TimeRemapKeyframe,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::editor::common::{
    finish, load_project, parse_color_arg, parse_precomp_id, parse_rational_time,
    project_payload, read_session_text_file, save_project, scene_error,
};
use crate::editor_cli::{PrecompCommand, PrecompEditArgs};
use crate::output::Output;

const MAX_DEFINITION_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
struct PrecompContent {
    #[serde(default)]
    nodes: BTreeMap<NodeId, Node>,
    #[serde(default)]
    roots: Vec<NodeId>,
    #[serde(default)]
    animations: BTreeMap<NodeId, Vec<AnimationClip>>,
}

fn invalid(message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(ErrorCode::InvalidArgument, message)
}

fn parse_definition_content(raw: &str) -> Result<PrecompContent, ErrorInfo> {
    serde_json::from_str(raw).map_err(|error| {
        invalid(format!(
            "invalid precomp definition JSON: {error}; expected an object with optional nodes, roots, and animations"
        ))
    })
}

fn edit_definition_raw(
    edit: &PrecompEditArgs,
    session_id: Option<&str>,
) -> Result<Option<PrecompContent>, ErrorInfo> {
    if let Some(raw) = &edit.definition {
        return Ok(Some(parse_definition_content(raw)?));
    }
    if let Some(file_path) = &edit.definition_file {
        let raw = read_session_text_file(
            file_path,
            session_id,
            "precomp definition",
            MAX_DEFINITION_BYTES,
        )?;
        return Ok(Some(parse_definition_content(&raw)?));
    }
    Ok(None)
}

fn precomp_value(id: &PrecompId, definition: &PrecompDefinition) -> Result<Value, ErrorInfo> {
    let mut value = serde_json::to_value(definition).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize precomp definition: {error}"),
        )
    })?;
    if let Some(object) = value.as_object_mut() {
        object.insert("id".to_owned(), json!(id.to_string()));
    }
    Ok(value)
}

fn precomp_references(scene: &Scene, id: &PrecompId) -> (Vec<String>, Vec<String>) {
    let mut nodes = Vec::new();
    for node_id in scene.preorder() {
        if let Some(node) = scene.node(&node_id) {
            if matches!(&node.kind, NodeKind::Precomp { precomp, .. } if precomp == id) {
                nodes.push(node_id.to_string());
            }
        }
    }
    let mut definitions = Vec::new();
    for (other, definition) in scene.precomps() {
        if other != id
            && definition.nodes.values().any(|node| {
                matches!(&node.kind, NodeKind::Precomp { precomp, .. } if precomp == id)
            })
        {
            definitions.push(other.to_string());
        }
    }
    (nodes, definitions)
}

fn precomp_summary(
    scene: &Scene,
    id: &PrecompId,
    definition: &PrecompDefinition,
) -> Value {
    let (node_refs, definition_refs) = precomp_references(scene, id);
    json!({
        "id": id.to_string(),
        "name": &definition.name,
        "width": definition.width,
        "height": definition.height,
        "background": definition.background,
        "nodes": definition.node_count(),
        "roots": definition.roots().len(),
        "animations": definition.animations.len(),
        "instances": node_refs.len(),
        "referenced_by_precomps": definition_refs,
    })
}

/// Report definition metadata and the mapped local time for a precomp
/// instance node. Returns None for non-precomp nodes or missing definitions.
pub(crate) fn precomp_instance_info(
    scene: &Scene,
    node: &Node,
    at_time: Option<Time>,
) -> Option<Value> {
    let NodeKind::Precomp {
        precomp,
        time_offset,
        time_scale,
        time_remap,
    } = &node.kind
    else {
        return None;
    };
    let definition = scene.precomp(precomp)?;
    let local_time = at_time.and_then(|time| {
        ninocut_scene::precomp_local_time(time, *time_offset, *time_scale, time_remap.as_ref())
    });
    let mut info = json!({
        "id": precomp.to_string(),
        "name": &definition.name,
        "width": definition.width,
        "height": definition.height,
        "background": definition.background,
        "node_count": definition.node_count(),
        "root_count": definition.roots().len(),
        "time_offset": time_offset,
        "time_scale": time_scale,
        "local_time": local_time,
    });
    if let Some(remap) = time_remap {
        info["time_remap"] = json!(remap);
    }
    Some(info)
}

/// Reject a precomp instance whose definition id is not present in the scene.
pub(crate) fn validate_precomp_source(scene: &Scene, node: &Node) -> Result<(), ErrorInfo> {
    if let NodeKind::Precomp { precomp, .. } = &node.kind {
        if scene.precomp(precomp).is_none() {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!(
                    "precomp definition `{precomp}` does not exist; create it with `precomp create --id {precomp}`"
                ),
            ));
        }
    }
    Ok(())
}

fn parse_time_value(value: &Value, label: &str) -> Result<Time, ErrorInfo> {
    match value {
        Value::String(text) => parse_rational_time(text, label),
        Value::Object(object) => {
            let numerator = object
                .get("numerator")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid(format!("{label} numerator must be an integer")))?;
            let denominator = object
                .get("denominator")
                .and_then(Value::as_i64)
                .ok_or_else(|| invalid(format!("{label} denominator must be an integer")))?;
            if denominator == 0 {
                return Err(invalid(format!("{label} denominator must not be zero")));
            }
            Time::new(numerator, denominator)
                .map_err(|error| invalid(format!("invalid {label}: {error}")))
        }
        _ => Err(invalid(format!(
            "{label} must be a rational string or {{numerator, denominator}}"
        ))),
    }
}

/// Parse `--time-remap` JSON. Accepts either a keyframe array or an object
/// with a `keyframes` array; each keyframe has `at` and `value` times as
/// rational strings ("1/2") or {numerator, denominator} objects.
pub(crate) fn parse_time_remap_json(raw: &str) -> Result<TimeRemap, ErrorInfo> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| invalid(format!("invalid time remap JSON: {error}")))?;
    let array = match &value {
        Value::Array(array) => array,
        Value::Object(object) => object
            .get("keyframes")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                invalid("time remap JSON object must contain a keyframes array")
            })?,
        _ => {
            return Err(invalid(
                "time remap JSON must be an array or an object with keyframes",
            ));
        }
    };
    let mut keyframes = Vec::with_capacity(array.len());
    for (index, entry) in array.iter().enumerate() {
        let Some(object) = entry.as_object() else {
            return Err(invalid(format!(
                "time remap keyframe {index} must be an object with at and value"
            )));
        };
        let at = object
            .get("at")
            .ok_or_else(|| invalid(format!("time remap keyframe {index} is missing at")))
            .and_then(|value| parse_time_value(value, "time remap at"))?;
        let value = object
            .get("value")
            .ok_or_else(|| invalid(format!("time remap keyframe {index} is missing value")))
            .and_then(|value| parse_time_value(value, "time remap value"))?;
        keyframes.push(TimeRemapKeyframe { at, value });
    }
    let remap = TimeRemap { keyframes };
    remap
        .validate()
        .map_err(|reason| invalid(format!("invalid time remap: {reason}")))?;
    Ok(remap)
}

pub fn dispatch(
    command: PrecompCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        PrecompCommand::Create {
            id,
            edit,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_precomp_id(&id)?;
            if project.scene.precomp(&id).is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("precomp `{id}` already exists"),
                ));
            }
            let content = edit_definition_raw(&edit, session_id)?;
            let background = match &edit.background {
                Some(hex) => parse_color_arg(hex, "precomp background")?,
                None => Color::TRANSPARENT,
            };
            let width = edit.width.unwrap_or_else(|| project.scene.width());
            let height = edit.height.unwrap_or_else(|| project.scene.height());
            let mut definition =
                PrecompDefinition::new(width, height, background).map_err(scene_error)?;
            definition.name = edit.name.unwrap_or_else(|| id.to_string());
            if let Some(content) = content {
                definition.nodes = content.nodes;
                definition.roots = content.roots;
                definition.animations = content.animations;
            }
            project
                .scene
                .add_precomp(id.clone(), definition)
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let definition = project
                .scene
                .precomp(&id)
                .ok_or_else(|| ErrorInfo::new(ErrorCode::Internal, "precomp disappeared".to_owned()))?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["precomp"] = precomp_value(&id, definition)?;
            payload["precomps"] = json!(project.scene.precomp_count());
            finish(
                output,
                "precomp.create",
                payload,
                format!(
                    "created precomp `{}` ({}x{}, {} node(s), {} definition(s) total)",
                    id,
                    definition.width,
                    definition.height,
                    definition.node_count(),
                    project.scene.precomp_count()
                ),
            )
        }
        PrecompCommand::Update {
            id,
            edit,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_precomp_id(&id)?;
            if project.scene.precomp(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("precomp `{id}` does not exist"),
                ));
            }
            let content = edit_definition_raw(&edit, session_id)?;
            let background = match &edit.background {
                Some(hex) => Some(parse_color_arg(hex, "precomp background")?),
                None => None,
            };
            if edit.name.is_none()
                && edit.width.is_none()
                && edit.height.is_none()
                && background.is_none()
                && content.is_none()
            {
                return Err(invalid("precomp update requires at least one change flag"));
            }
            let name = edit.name;
            let width = edit.width;
            let height = edit.height;
            project
                .scene
                .update_precomp(&id, move |definition| {
                    if let Some(name) = name {
                        definition.name = name;
                    }
                    if let Some(width) = width {
                        definition.width = width;
                    }
                    if let Some(height) = height {
                        definition.height = height;
                    }
                    if let Some(background) = background {
                        definition.background = background;
                    }
                    if let Some(content) = content {
                        definition.nodes = content.nodes;
                        definition.roots = content.roots;
                        definition.animations = content.animations;
                    }
                    definition.validate()
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let definition = project
                .scene
                .precomp(&id)
                .ok_or_else(|| ErrorInfo::new(ErrorCode::Internal, "precomp disappeared".to_owned()))?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["precomp"] = precomp_value(&id, definition)?;
            payload["precomps"] = json!(project.scene.precomp_count());
            finish(
                output,
                "precomp.update",
                payload,
                format!("updated precomp `{}`", id),
            )
        }
        PrecompCommand::Remove {
            id,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_precomp_id(&id)?;
            project.scene.remove_precomp(&id).map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["removed"] = json!(true);
            payload["precomps"] = json!(project.scene.precomp_count());
            finish(
                output,
                "precomp.remove",
                payload,
                format!("removed precomp `{}`", id),
            )
        }
        PrecompCommand::List {
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let entries: Vec<Value> = project
                .scene
                .precomps()
                .map(|(id, definition)| precomp_summary(&project.scene, id, definition))
                .collect();
            let count = entries.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["precomps"] = json!(entries);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("precomp.list", &payload)
            } else {
                for entry in &entries {
                    println!(
                        "{} {} ({}x{}, {} node(s), {} instance(s))",
                        entry["id"].as_str().unwrap_or("?"),
                        entry["name"].as_str().unwrap_or(""),
                        entry["width"],
                        entry["height"],
                        entry["nodes"],
                        entry["instances"]
                    );
                }
                Ok(())
            }
        }
        PrecompCommand::Show {
            id,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let id = parse_precomp_id(&id)?;
            let definition = project.scene.precomp(&id).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("precomp `{id}` does not exist"),
                )
            })?;
            let (node_refs, definition_refs) = precomp_references(&project.scene, &id);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["precomp"] = precomp_value(&id, definition)?;
            payload["references"] = json!({
                "nodes": node_refs,
                "precomps": definition_refs,
            });
            if output.is_json() {
                output.success("precomp.show", &payload)
            } else {
                println!(
                    "precomp `{}` name=`{}` {}x{} nodes={} instances={}",
                    id,
                    definition.name,
                    definition.width,
                    definition.height,
                    definition.node_count(),
                    node_refs.len()
                );
                Ok(())
            }
        }
    }
}
