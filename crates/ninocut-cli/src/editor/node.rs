//! Node authoring, inspection, hierarchy, material, text, and effect handlers.

use std::collections::{BTreeMap, BTreeSet};

use ninocut_core::{AssetId, Color, ErrorCode, ErrorInfo, NodeId, PrecompId, Time, Transform, Vec2};
use ninocut_scene::{
    normalize_tag, AnchorMode, CornerRadii, Effect, FontStyle, Gradient, GradientStop, ImageFit,
    Mask, MaskId, MaskMode, MaskShape, Node, NodeKind, PathCommand, PathFillRule, PluginEffect,
    RadialShape, Stroke, StrokeGradient, TextAlign, TextBoxSize, TrackMatte, TrackMatteMode,
    MAX_TAGS_PER_NODE,
};
use serde_json::{json, Value};

use crate::editor::common::{
    engine_error, finish, load_project, optional_time, parse_asset_id, parse_color_arg,
    parse_node_id, project_payload, read_session_text_file, save_project, scene_error,
};
use crate::editor::precomp::{
    parse_time_remap_json, precomp_instance_info, validate_precomp_source,
};
use crate::editor::template;
use crate::editor_cli::{
    NodeCommand, NodeEditArgs, NodeEffectCommand, NodeMaskCommand, NodePluginEffectCommand,
};
use crate::output::Output;

const MAX_MARKUP_BYTES: u64 = 4 * 1024 * 1024;
const MAX_IMPORT_JSON_BYTES: u64 = 16 * 1024 * 1024;

/// Serializes a native node effect and marks it with its `html_parse` source.
fn effect_json(effect: &Effect) -> Result<Value, ErrorInfo> {
    let mut value = serde_json::to_value(effect).map_err(|error| {
        ErrorInfo::new(ErrorCode::Internal, format!("serialize effect: {error}"))
    })?;
    if let Some(object) = value.as_object_mut() {
        object.insert("source".to_owned(), json!(effect.source()));
    }
    Ok(value)
}

fn effect_kind_label(effect: &Effect) -> &'static str {
    match effect {
        Effect::Blur { .. } => "blur",
        Effect::Shadow { .. } => "shadow",
        Effect::ColorAdjust { .. } => "color_adjust",
        Effect::Glow { .. } => "glow",
    }
}

fn effect_accepted_flags(effect: &Effect) -> &'static str {
    match effect {
        Effect::Blur { .. } => "--radius",
        Effect::Shadow { .. } => "--color, --offset, and --blur",
        Effect::ColorAdjust { .. } => "--brightness, --contrast, and --saturation",
        Effect::Glow { .. } => "--color, --radius, and --intensity",
    }
}

fn effect_update_flag_error(node: &NodeId, index: usize, effect: &Effect) -> ErrorInfo {
    let kind = effect_kind_label(effect);
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!(
            "effect {index} on node `{node}` is {kind}; {kind} effects only accept {} (`node effect update` cannot change an effect's type; inspect indices with `node effect list {node}`)",
            effect_accepted_flags(effect),
        ),
    )
}

fn effect_update_field_required_error(node: &NodeId, index: usize, effect: &Effect) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!(
            "effect {index} on node `{node}` is {}; update requires at least one of {}",
            effect_kind_label(effect),
            effect_accepted_flags(effect),
        ),
    )
}

fn parse_blend_mode(value: &str) -> Result<ninocut_core::BlendMode, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => Ok(ninocut_core::BlendMode::Normal),
        "multiply" => Ok(ninocut_core::BlendMode::Multiply),
        "screen" => Ok(ninocut_core::BlendMode::Screen),
        "add" => Ok(ninocut_core::BlendMode::Add),
        "overlay" => Ok(ninocut_core::BlendMode::Overlay),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown blend mode `{other}`; use normal, multiply, screen, add, or overlay"),
        )),
    }
}

pub(super) fn parse_image_fit(value: &str) -> Result<ImageFit, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "contain" => Ok(ImageFit::Contain),
        "cover" => Ok(ImageFit::Cover),
        "fill" => Ok(ImageFit::Fill),
        "none" => Ok(ImageFit::None),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown image fit `{other}`; use contain, cover, fill, or none"),
        )),
    }
}

fn parse_anchor_mode(value: &str) -> Result<AnchorMode, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "legacy" => Ok(AnchorMode::Legacy),
        "pivot" => Ok(AnchorMode::Pivot),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown anchor mode `{other}`; use legacy or pivot"),
        )),
    }
}

fn parse_track_matte_mode(value: &str) -> Result<TrackMatteMode, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "alpha" => Ok(TrackMatteMode::Alpha),
        "luma" => Ok(TrackMatteMode::Luma),
        "alpha-inverted" | "alpha_inverted" => Ok(TrackMatteMode::AlphaInverted),
        "luma-inverted" | "luma_inverted" => Ok(TrackMatteMode::LumaInverted),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unknown track matte mode `{other}`; use alpha, luma, alpha-inverted, or luma-inverted"
            ),
        )),
    }
}

fn parse_track_matte(value: &str) -> Result<TrackMatte, ErrorInfo> {
    let raw = value.trim();
    if raw.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "track matte must be LAYER_ID[:alpha|luma|alpha-inverted|luma-inverted]",
        ));
    }
    if let Some((layer_part, mode_part)) = raw.rsplit_once(':') {
        let normalized = mode_part.trim().to_ascii_lowercase();
        if matches!(
            normalized.as_str(),
            "alpha"
                | "luma"
                | "alpha-inverted"
                | "alpha_inverted"
                | "luma-inverted"
                | "luma_inverted"
        ) {
            let layer = parse_node_id(layer_part)?;
            return Ok(TrackMatte::with_mode(
                layer,
                parse_track_matte_mode(&normalized)?,
            ));
        }
        if normalized.starts_with("alpha") || normalized.starts_with("luma") {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "unknown track matte mode `{mode_part}`; use alpha, luma, alpha-inverted, or luma-inverted"
                ),
            ));
        }
    }
    let layer = parse_node_id(raw)?;
    Ok(TrackMatte::new(layer))
}

fn parse_node_tags(node: &NodeId, raw: &[String]) -> Result<Vec<String>, ErrorInfo> {
    if raw.len() > MAX_TAGS_PER_NODE {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid node `{node}` field `tags`: {} tags supplied; the maximum is {MAX_TAGS_PER_NODE}",
                raw.len()
            ),
        ));
    }
    let mut tags = Vec::with_capacity(raw.len());
    let mut seen = BTreeSet::new();
    for (index, value) in raw.iter().enumerate() {
        let tag = normalize_tag(value).map_err(|reason| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid node `{node}` field `tags[{index}]`: {reason}"),
            )
        })?;
        if !seen.insert(tag.clone()) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid node `{node}` field `tags[{index}]`: duplicate tag `{tag}`"),
            ));
        }
        tags.push(tag);
    }
    Ok(tags)
}

fn parse_query_tag_filter(field: &str, index: usize, value: &str) -> Result<String, ErrorInfo> {
    normalize_tag(value).map_err(|reason| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid query field `{field}[{index}]`: {reason}"),
        )
    })
}

fn parse_font_style(value: &str) -> Result<FontStyle, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "normal" => Ok(FontStyle::Normal),
        "italic" => Ok(FontStyle::Italic),
        "oblique" => Ok(FontStyle::Oblique),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown font style `{other}`; use normal, italic, or oblique"),
        )),
    }
}

fn parse_text_align(value: &str) -> Result<TextAlign, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(TextAlign::Left),
        "center" => Ok(TextAlign::Center),
        "right" => Ok(TextAlign::Right),
        "justify" => Ok(TextAlign::Justify),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown text align `{other}`; use left, center, right, or justify"),
        )),
    }
}

fn read_markup_file(
    path: &std::path::Path,
    session_id: Option<&str>,
) -> Result<String, ErrorInfo> {
    read_session_text_file(path, session_id, "markup", MAX_MARKUP_BYTES)
}

fn reject_flag(condition: bool, message: &str) -> Result<(), ErrorInfo> {
    if condition {
        Err(ErrorInfo::new(ErrorCode::InvalidArgument, message))
    } else {
        Ok(())
    }
}

pub(crate) fn parse_kind(kind: &str) -> Result<&'static str, ErrorInfo> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "group" => Ok("group"),
        "rect" => Ok("rect"),
        "ellipse" => Ok("ellipse"),
        "image" => Ok("image"),
        "text" => Ok("text"),
        "video" => Ok("video"),
        "html" => Ok("html"),
        "mesh3d" => Ok("mesh3d"),
        "path" => Ok("path"),
        "precomp" => Ok("precomp"),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "unknown node kind `{other}`; use group, rect, ellipse, image, text, video, html, mesh3d, path, or precomp"
            ),
        )),
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn import_node_label(value: &Value, index: usize) -> String {
    value
        .get("id")
        .and_then(Value::as_str)
        .map_or_else(|| format!("nodes[{index}]"), |id| format!("node `{id}`"))
}

fn validate_import_node_fields(value: &Value, index: usize) -> Result<(), ErrorInfo> {
    let Some(object) = value.as_object() else {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid node import JSON: nodes[{index}] must be a node object, got {}",
                json_type_name(value)
            ),
        ));
    };
    let label = import_node_label(value, index);
    if let Some(children) = object.get("children") {
        let Some(children) = children.as_array() else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "invalid node import JSON: {label} field `children` must be an array of node id strings, got {}",
                    json_type_name(children)
                ),
            ));
        };
        for (child_index, child) in children.iter().enumerate() {
            if !child.is_string() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "invalid node import JSON: {label} field `children[{child_index}]` must be a node id string, got {}",
                        json_type_name(child)
                    ),
                ));
            }
        }
    }
    if let Some(parent) = object.get("parent") {
        if !parent.is_null() && !parent.is_string() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "invalid node import JSON: {label} field `parent` must be a node id string or null, got {}",
                    json_type_name(parent)
                ),
            ));
        }
    }
    if let Some(tags) = object.get("tags") {
        let Some(tags) = tags.as_array() else {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!(
                    "invalid node import JSON: {label} field `tags` must be an array of strings, got {}",
                    json_type_name(tags)
                ),
            ));
        };
        for (tag_index, tag) in tags.iter().enumerate() {
            if !tag.is_string() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "invalid node import JSON: {label} field `tags[{tag_index}]` must be a string, got {}",
                        json_type_name(tag)
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn parse_node_import_document(raw: &str) -> Result<Vec<Node>, ErrorInfo> {
    let trimmed = raw.trim_start();
    if !(trimmed.starts_with('[') || trimmed.starts_with('{')) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "node import JSON must be an array of nodes or an object with a nodes array",
        ));
    }
    let document: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid node import JSON: {error}"),
        )
    })?;
    let entries = match &document {
        Value::Array(entries) => entries,
        Value::Object(object) => object
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "invalid node import JSON: object form requires a `nodes` array",
                )
            })?,
        _ => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "node import JSON must be an array of nodes or an object with a nodes array",
            ));
        }
    };
    if entries.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "node import JSON must contain at least one node",
        ));
    }
    let mut nodes = Vec::with_capacity(entries.len());
    let mut seen = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        validate_import_node_fields(entry, index)?;
        let label = import_node_label(entry, index);
        let node: Node = serde_json::from_value(entry.clone()).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("invalid node import JSON: {label}: {error}"),
            )
        })?;
        node.validate().map_err(scene_error)?;
        if !seen.insert(node.id.clone()) {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("duplicate node id `{}` in import", node.id),
            ));
        }
        nodes.push(node);
    }
    Ok(nodes)
}

fn import_nodes_into_scene(
    scene: &mut ninocut_scene::Scene,
    nodes: Vec<Node>,
    parent_override: Option<NodeId>,
    replace: bool,
) -> Result<(Vec<String>, Vec<String>), ErrorInfo> {
    if let Some(parent) = &parent_override {
        if scene.node(parent).is_none() {
            return Err(ErrorInfo::new(
                ErrorCode::NotFound,
                format!("parent node `{parent}` does not exist"),
            ));
        }
    }
    let existing_ids: BTreeSet<NodeId> = scene.nodes().map(|node| node.id.clone()).collect();
    let import_ids: BTreeSet<NodeId> = nodes.iter().map(|node| node.id.clone()).collect();
    let mut ids = Vec::with_capacity(nodes.len());
    let mut replaced = Vec::new();
    for node in &nodes {
        ids.push(node.id.to_string());
        if existing_ids.contains(&node.id) {
            if !replace {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!(
                        "scene node `{}` already exists; pass --replace to replace it",
                        node.id
                    ),
                ));
            }
            replaced.push(node.id.to_string());
        }
    }
    let mut child_owner: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for node in &nodes {
        for child in &node.children {
            if !import_ids.contains(child) && !existing_ids.contains(child) {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!(
                        "node `{}` declares missing child `{child}`",
                        node.id
                    ),
                ));
            }
            if let Some(previous) = child_owner.insert(child.clone(), node.id.clone()) {
                if previous != node.id {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "child `{child}` is declared by multiple imported parents (`{previous}` and `{}`)",
                            node.id
                        ),
                    ));
                }
            }
        }
    }
    let mut final_parents: BTreeMap<NodeId, Option<NodeId>> = BTreeMap::new();
    for node in &nodes {
        let implied_parent = child_owner.get(&node.id).cloned();
        let desired_parent = match (&node.parent, implied_parent) {
            (Some(explicit), Some(owner)) if explicit != &owner => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "node `{}` declares parent `{explicit}` but is listed as a child of `{owner}`",
                        node.id
                    ),
                ));
            }
            (Some(explicit), _) => Some(explicit.clone()),
            (None, Some(owner)) => Some(owner),
            (None, None) => parent_override.clone(),
        };
        if let Some(parent) = &desired_parent {
            if parent == &node.id {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("node `{}` cannot be its own parent", node.id),
                ));
            }
            if !import_ids.contains(parent) && !existing_ids.contains(parent) {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!(
                        "parent node `{parent}` for node `{}` does not exist",
                        node.id
                    ),
                ));
            }
        }
        final_parents.insert(node.id.clone(), desired_parent);
    }
    let mut final_children: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for node in &nodes {
        final_children.insert(node.id.clone(), node.children.clone());
    }
    for node in &nodes {
        if let Some(Some(parent)) = final_parents.get(&node.id) {
            if import_ids.contains(parent) {
                if let Some(children) = final_children.get_mut(parent) {
                    if !children.contains(&node.id) {
                        children.push(node.id.clone());
                    }
                }
            }
        }
    }
    let mut moved_existing_parent: BTreeMap<NodeId, NodeId> = BTreeMap::new();
    for node in &nodes {
        if let Some(children) = final_children.get(&node.id) {
            for child in children {
                if !import_ids.contains(child) {
                    moved_existing_parent.insert(child.clone(), node.id.clone());
                }
            }
        }
    }
    for existing in scene.nodes() {
        if import_ids.contains(&existing.id) {
            continue;
        }
        if let Some(current_parent) = &existing.parent {
            if import_ids.contains(current_parent) {
                let included = final_children
                    .get(current_parent)
                    .is_some_and(|children| children.contains(&existing.id));
                if !included && !moved_existing_parent.contains_key(&existing.id) {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!(
                            "imported node `{current_parent}` omits existing child `{}`; include `children` in the imported JSON or reparent `{}` first",
                            existing.id, existing.id
                        ),
                    ));
                }
            }
        }
    }

    let mut scene_value = serde_json::to_value(&*scene).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize scene for node import: {error}"),
        )
    })?;
    {
        let scene_object = scene_value.as_object_mut().ok_or_else(|| {
            ErrorInfo::new(ErrorCode::Internal, "serialized scene is not a JSON object")
        })?;
        {
            let nodes_object = scene_object
                .get_mut("nodes")
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    ErrorInfo::new(ErrorCode::Internal, "serialized scene has no nodes object")
                })?;
            for node in &nodes {
                let mut updated = node.clone();
                updated.parent = final_parents.get(&node.id).cloned().flatten();
                updated.children = final_children
                    .get(&node.id)
                    .cloned()
                    .unwrap_or_default();
                let value = serde_json::to_value(&updated).map_err(|error| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialize imported node `{}`: {error}", node.id),
                    )
                })?;
                nodes_object.insert(node.id.to_string(), value);
            }
            for (child, new_parent) in &moved_existing_parent {
                let child_value = nodes_object.get_mut(child.as_str()).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialized scene is missing node `{child}`"),
                    )
                })?;
                let child_object = child_value.as_object_mut().ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialized node `{child}` is not an object"),
                    )
                })?;
                child_object.insert("parent".to_string(), Value::String(new_parent.to_string()));
            }
            for existing in scene.nodes() {
                if import_ids.contains(&existing.id) {
                    continue;
                }
                let mut children: Vec<NodeId> = Vec::new();
                for child in &existing.children {
                    let keep = if import_ids.contains(child) {
                        final_parents
                            .get(child)
                            .and_then(|parent| parent.as_ref())
                            == Some(&existing.id)
                    } else {
                        !moved_existing_parent.contains_key(child)
                    };
                    if keep {
                        children.push(child.clone());
                    }
                }
                for node in &nodes {
                    let parent = final_parents.get(&node.id).and_then(|parent| parent.as_ref());
                    if parent == Some(&existing.id) && !children.contains(&node.id) {
                        children.push(node.id.clone());
                    }
                }
                let value = nodes_object.get_mut(existing.id.as_str()).ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialized scene is missing node `{}`", existing.id),
                    )
                })?;
                let object = value.as_object_mut().ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::Internal,
                        format!("serialized node `{}` is not an object", existing.id),
                    )
                })?;
                let child_values = children
                    .iter()
                    .map(|child| Value::String(child.to_string()))
                    .collect();
                object.insert("children".to_string(), Value::Array(child_values));
            }
        }
        let roots_value = scene_object.get_mut("roots").ok_or_else(|| {
            ErrorInfo::new(ErrorCode::Internal, "serialized scene has no roots array")
        })?;
        let roots_array = roots_value.as_array_mut().ok_or_else(|| {
            ErrorInfo::new(ErrorCode::Internal, "serialized scene roots is not an array")
        })?;
        roots_array.retain(|value| {
            let Some(id_text) = value.as_str() else {
                return false;
            };
            let Ok(id) = NodeId::new(id_text.to_owned()) else {
                return false;
            };
            if moved_existing_parent.contains_key(&id) {
                return false;
            }
            if import_ids.contains(&id) {
                return final_parents
                    .get(&id)
                    .and_then(|parent| parent.as_ref())
                    .is_none();
            }
            true
        });
        for node in &nodes {
            let is_root = final_parents
                .get(&node.id)
                .and_then(|parent| parent.as_ref())
                .is_none();
            if is_root {
                let name = node.id.to_string();
                let present = roots_array
                    .iter()
                    .any(|value| value.as_str() == Some(name.as_str()));
                if !present {
                    roots_array.push(Value::String(name));
                }
            }
        }
    }
    let raw = serde_json::to_string(&scene_value).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize scene after node import: {error}"),
        )
    })?;
    let candidate = ninocut_scene::Scene::from_json(&raw).map_err(scene_error)?;
    *scene = candidate;
    Ok((ids, replaced))
}

pub(crate) fn placeholder_kind(kind: &str) -> Result<NodeKind, ErrorInfo> {
    let pending = || {
        AssetId::new("pending").map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, format!("static placeholder asset id: {error}"))
        })
    };
    match kind {
        "group" => Ok(NodeKind::Group),
        "rect" => Ok(NodeKind::rect(Vec2::ZERO)),
        "ellipse" => Ok(NodeKind::ellipse(Vec2::ZERO)),
        "image" => Ok(NodeKind::image(pending()?, Vec2::ZERO)),
        "text" => Ok(NodeKind::text("")),
        "video" => Ok(NodeKind::video(pending()?, Vec2::ZERO)),
        "html" => Ok(NodeKind::html("", Vec2::ZERO)),
        "mesh3d" => Ok(NodeKind::mesh(pending()?)),
        "path" => Ok(NodeKind::path(Vec::new())),
        "precomp" => {
            let precomp = PrecompId::new("pending").map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("static placeholder precomp id: {error}"),
                )
            })?;
            Ok(NodeKind::precomp(precomp))
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::Internal,
            "kind validated by parse_kind".to_string(),
        )),
    }
}

fn parse_size(value: &str, label: &str) -> Result<Vec2, ErrorInfo> {
    let size = crate::parse_vec2(value, label)?;
    if size.x < 0.0 || size.y < 0.0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be non-negative"),
        ));
    }
    Ok(size)
}

fn parse_vec2_value(value: &Value, label: &str) -> Result<Vec2, ErrorInfo> {
    if let Some(object) = value.as_object() {
        let x = object
            .get("x")
            .and_then(Value::as_f64)
            .ok_or_else(|| ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} requires x")))?;
        let y = object
            .get("y")
            .and_then(Value::as_f64)
            .ok_or_else(|| ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} requires y")))?;
        let point = Vec2::new(x as f32, y as f32);
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be finite"),
            ));
        }
        Ok(point)
    } else if let Some(array) = value.as_array() {
        if array.len() != 2 {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} array must contain [x, y]"),
            ));
        }
        let x = array[0].as_f64().ok_or_else(|| {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} x must be a number"))
        })?;
        let y = array[1].as_f64().ok_or_else(|| {
            ErrorInfo::new(ErrorCode::InvalidArgument, format!("{label} y must be a number"))
        })?;
        let point = Vec2::new(x as f32, y as f32);
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be finite"),
            ));
        }
        Ok(point)
    } else if let Some(text) = value.as_str() {
        crate::parse_vec2(text, label)
    } else {
        Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be an {{x,y}} object, [x,y] array, or x,y string"),
        ))
    }
}

fn parse_gradient_color(value: &Value, label: &str) -> Result<Color, ErrorInfo> {
    if let Some(text) = value.as_str() {
        parse_color_arg(text, label)
    } else {
        serde_json::from_value::<Color>(value.clone()).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be a hex color or linear {{r,g,b,a}} object: {error}"),
            )
        })
    }
}

fn parse_gradient_value(value: &Value, label: &str) -> Result<Gradient, ErrorInfo> {
    let object = value.as_object().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be a JSON object"),
        )
    })?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} requires kind linear or radial"),
            )
        })?
        .to_ascii_lowercase();
    let stops_value = object.get("stops").and_then(Value::as_array).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} requires a stops array"),
        )
    })?;
    let mut stops = Vec::with_capacity(stops_value.len());
    for (index, stop) in stops_value.iter().enumerate() {
        let stop_object = stop.as_object().ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} stop {index} must be an object"),
            )
        })?;
        let color_value = stop_object.get("color").ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} stop {index} requires color"),
            )
        })?;
        let color = parse_gradient_color(color_value, &format!("{label} stop {index} color"))?;
        let position = match stop_object.get("position") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let number = value.as_f64().ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("{label} stop {index} position must be a number"),
                    )
                })? as f32;
                if !number.is_finite() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("{label} stop {index} position must be finite"),
                    ));
                }
                Some(number)
            }
        };
        stops.push(GradientStop { color, position });
    }
    match kind.as_str() {
        "linear" => {
            let angle = object
                .get("angle_deg")
                .or_else(|| object.get("angle"))
                .map(|value| {
                    value.as_f64().map(|number| number as f32).ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!("{label} angle must be a finite number"),
                        )
                    })
                })
                .transpose()?
                .unwrap_or(0.0);
            if !angle.is_finite() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} angle must be finite"),
                ));
            }
            Ok(Gradient::linear(angle, stops))
        }
        "radial" => {
            let shape = match object.get("shape").and_then(Value::as_str).unwrap_or("circle") {
                "circle" => RadialShape::Circle,
                "ellipse" => RadialShape::Ellipse,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("{label} shape must be circle or ellipse, got `{other}`"),
                    ));
                }
            };
            let center = match object.get("center") {
                None | Some(Value::Null) => Vec2::ZERO,
                Some(value) => parse_vec2_value(value, &format!("{label} center"))?,
            };
            Ok(Gradient::radial(shape, center, stops))
        }
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} kind must be linear or radial, got `{other}`"),
        )),
    }
}

fn parse_gradient_json(raw: &str, label: &str) -> Result<Gradient, ErrorInfo> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} must be valid JSON: {error}"),
        )
    })?;
    parse_gradient_value(&value, label)
}

fn parse_gradient_stop(spec: &str, label: &str) -> Result<GradientStop, ErrorInfo> {
    let spec = spec.trim();
    let (color_text, position_text) = match spec.split_once('@') {
        Some((color, position)) => (color.trim(), Some(position.trim())),
        None => (spec, None),
    };
    let color = if color_text.starts_with('{') {
        serde_json::from_str::<Color>(color_text).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} stop color JSON is invalid: {error}"),
            )
        })?
    } else {
        parse_color_arg(color_text, label)?
    };
    let position = match position_text {
        Some(text) => {
            let value = text.parse::<f32>().map_err(|_| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} stop position must be a number"),
                )
            })?;
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} stop position must be finite and within 0..=1"),
                ));
            }
            Some(value)
        }
        None => None,
    };
    Ok(GradientStop { color, position })
}

#[allow(clippy::too_many_arguments)]
fn gradient_from_fields(
    json_value: Option<&str>,
    kind: Option<&str>,
    angle: Option<f32>,
    shape: Option<&str>,
    center: Option<&str>,
    stops: &[String],
    label: &str,
) -> Result<Option<Gradient>, ErrorInfo> {
    let structured = kind.is_some()
        || angle.is_some()
        || shape.is_some()
        || center.is_some()
        || !stops.is_empty();
    if let Some(raw) = json_value {
        if structured {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--{label} conflicts with structured {label} fields"),
            ));
        }
        return parse_gradient_json(raw, label).map(Some);
    }
    if !structured {
        return Ok(None);
    }
    let kind = kind.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} requires --{label}-kind or JSON"),
        )
    })?;
    let parsed_stops = stops
        .iter()
        .map(|stop| parse_gradient_stop(stop, label))
        .collect::<Result<Vec<_>, _>>()?;
    match kind.trim().to_ascii_lowercase().as_str() {
        "linear" => {
            if shape.is_some() || center.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} linear gradients only accept an angle"),
                ));
            }
            let angle = angle.unwrap_or(0.0);
            if !angle.is_finite() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} angle must be finite"),
                ));
            }
            Ok(Some(Gradient::linear(angle, parsed_stops)))
        }
        "radial" => {
            if angle.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "{label} radial gradients do not accept an angle; --{label}-angle applies only to linear gradients"
                    ),
                ));
            }
            let radial_shape = match shape.map(str::trim).unwrap_or("circle").to_ascii_lowercase().as_str() {
                "circle" => RadialShape::Circle,
                "ellipse" => RadialShape::Ellipse,
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!("{label} shape must be circle or ellipse, got `{other}`"),
                    ));
                }
            };
            let center = match center {
                Some(text) => crate::parse_vec2(text, &format!("{label} center"))?,
                None => Vec2::ZERO,
            };
            Ok(Some(Gradient::radial(radial_shape, center, parsed_stops)))
        }
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} kind must be linear or radial, got `{other}`"),
        )),
    }
}

fn stroke_gradient_from_fields(
    json_value: Option<&str>,
    kind: Option<&str>,
    angle: Option<f32>,
    shape: Option<&str>,
    center: Option<&str>,
    width: Option<f32>,
    stops: &[String],
    label: &str,
) -> Result<Option<StrokeGradient>, ErrorInfo> {
    let structured = kind.is_some()
        || angle.is_some()
        || shape.is_some()
        || center.is_some()
        || width.is_some()
        || !stops.is_empty();
    if let Some(raw) = json_value {
        if structured {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("--{label} conflicts with structured {label} fields"),
            ));
        }
        let value: Value = serde_json::from_str(raw).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be valid JSON: {error}"),
            )
        })?;
        let object = value.as_object().ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} must be a JSON object"),
            )
        })?;
        let gradient_value = object.get("gradient").ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} JSON requires width and gradient"),
            )
        })?;
        let width = object
            .get("width")
            .and_then(Value::as_f64)
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("{label} JSON requires a numeric width"),
                )
            })? as f32;
        let gradient = parse_gradient_value(gradient_value, label)?;
        return Ok(Some(StrokeGradient { width, gradient }));
    }
    if !structured {
        return Ok(None);
    }
    let width = width.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} requires --{label}-width"),
        )
    })?;
    let gradient = gradient_from_fields(None, kind, angle, shape, center, stops, label)?
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{label} requires kind and stops"),
            )
        })?;
    Ok(Some(StrokeGradient { width, gradient }))
}

fn parse_path_fill_rule(value: &str) -> Result<PathFillRule, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "nonzero" | "non_zero" | "non-zero" => Ok(PathFillRule::NonZero),
        "evenodd" | "even_odd" | "even-odd" => Ok(PathFillRule::EvenOdd),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown fill rule `{other}`; use nonzero or even_odd"),
        )),
    }
}

fn parse_path_command_point(object: &serde_json::Map<String, Value>, key: &str, label: &str) -> Result<Vec2, ErrorInfo> {
    let value = object.get(key).ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("{label} command requires `{key}`"),
        )
    })?;
    parse_vec2_value(value, &format!("{label} {key}"))
}

fn parse_path_commands_json(raw: &str) -> Result<Vec<PathCommand>, ErrorInfo> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("path commands must be valid JSON: {error}"),
        )
    })?;
    let items = value.as_array().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "path commands JSON must be an array",
        )
    })?;
    let mut commands = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let object = item.as_object().ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("path command {index} must be an object"),
            )
        })?;
        let command = object
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("path command {index} requires cmd"),
                )
            })?;
        let label = format!("path command {index}");
        let parsed = match command.trim().to_ascii_lowercase().as_str() {
            "move_to" | "move" | "m" => PathCommand::MoveTo {
                to: parse_path_command_point(object, "to", &label)?,
            },
            "line_to" | "line" | "l" => PathCommand::LineTo {
                to: parse_path_command_point(object, "to", &label)?,
            },
            "cubic_to" | "cubic" | "c" => PathCommand::CubicTo {
                control1: parse_path_command_point(object, "control1", &label)?,
                control2: parse_path_command_point(object, "control2", &label)?,
                to: parse_path_command_point(object, "to", &label)?,
            },
            "close" | "z" => PathCommand::Close,
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown path command `{other}`; use move_to, line_to, cubic_to, or close"),
                ));
            }
        };
        commands.push(parsed);
    }
    Ok(commands)
}

fn parse_mask_id(value: &str) -> Result<MaskId, ErrorInfo> {
    MaskId::new(value.to_owned()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid mask id `{value}`: {error}"),
        )
    })
}

fn parse_mask_mode(value: &str) -> Result<MaskMode, ErrorInfo> {
    match value.trim().to_ascii_lowercase().as_str() {
        "add" => Ok(MaskMode::Add),
        "subtract" => Ok(MaskMode::Subtract),
        "intersect" => Ok(MaskMode::Intersect),
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown mask mode `{other}`; use add, subtract, or intersect"),
        )),
    }
}

fn parse_mask_points(value: &str) -> Result<Vec<Vec2>, ErrorInfo> {
    let text = value.trim();
    if text.starts_with('[') {
        let value: Value = serde_json::from_str(text).map_err(|error| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("mask polygon points JSON is invalid: {error}"),
            )
        })?;
        let items = value.as_array().ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "mask polygon points JSON must be an array",
            )
        })?;
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_vec2_value(item, &format!("mask point {index}")))
            .collect();
    }
    let items: Vec<&str> = if text.contains(';') {
        text.split(';').map(str::trim).filter(|part| !part.is_empty()).collect()
    } else {
        text.split_whitespace().collect()
    };
    if items.is_empty() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "mask polygon points must not be empty",
        ));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| crate::parse_vec2(item, &format!("mask point {index}")))
        .collect()
}

fn parse_mask_shape_json(raw: &str) -> Result<MaskShape, ErrorInfo> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("mask shape JSON is invalid: {error}"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "mask shape JSON must be an object",
        )
    })?;
    let shape_type = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "mask shape JSON requires type rect, ellipse, or polygon",
            )
        })?
        .to_ascii_lowercase();
    let number = |key: &str, default: Option<f32>| -> Result<f32, ErrorInfo> {
        match object.get(key) {
            None | Some(Value::Null) => default.ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("mask shape requires numeric {key}"),
                )
            }),
            Some(value) => value.as_f64().map(|number| number as f32).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("mask shape {key} must be a number"),
                )
            }),
        }
    };
    match shape_type.as_str() {
        "rect" => Ok(MaskShape::Rect {
            x: number("x", Some(0.0))?,
            y: number("y", Some(0.0))?,
            width: number("width", None)?,
            height: number("height", None)?,
            corner_radius: number("corner_radius", Some(0.0))?,
        }),
        "ellipse" => {
            let center = object
                .get("center")
                .map(|value| parse_vec2_value(value, "mask ellipse center"))
                .transpose()?
                .unwrap_or(Vec2::ZERO);
            let radii_value = object.get("radii").ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "mask ellipse shape requires radii",
                )
            })?;
            let radii = parse_vec2_value(radii_value, "mask ellipse radii")?;
            Ok(MaskShape::Ellipse { center, radii })
        }
        "polygon" => {
            let points_value = object.get("points").and_then(Value::as_array).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "mask polygon shape requires a points array",
                )
            })?;
            let points = points_value
                .iter()
                .enumerate()
                .map(|(index, value)| parse_vec2_value(value, &format!("mask point {index}")))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(MaskShape::Polygon { points })
        }
        other => Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("unknown mask shape type `{other}`; use rect, ellipse, or polygon"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_mask_shape(
    shape_type: Option<&str>,
    existing: Option<&MaskShape>,
    shape_json: Option<&str>,
    x: Option<f32>,
    y: Option<f32>,
    width: Option<f32>,
    height: Option<f32>,
    corner_radius: Option<f32>,
    center: Option<&str>,
    radii: Option<&str>,
    points: Option<&str>,
) -> Result<Option<MaskShape>, ErrorInfo> {
    let has_coords = x.is_some()
        || y.is_some()
        || width.is_some()
        || height.is_some()
        || corner_radius.is_some()
        || center.is_some()
        || radii.is_some()
        || points.is_some();
    if let Some(raw) = shape_json {
        if shape_type.is_some() || has_coords {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "--shape-json conflicts with --shape and shape coordinate flags",
            ));
        }
        return parse_mask_shape_json(raw).map(Some);
    }
    let target = match shape_type {
        Some(value) => match value.trim().to_ascii_lowercase().as_str() {
            "rect" => "rect",
            "ellipse" => "ellipse",
            "polygon" => "polygon",
            other => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    format!("unknown mask shape `{other}`; use rect, ellipse, or polygon"),
                ));
            }
        },
        None => match existing {
            Some(MaskShape::Rect { .. }) => "rect",
            Some(MaskShape::Ellipse { .. }) => "ellipse",
            Some(MaskShape::Polygon { .. }) => "polygon",
            None => {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "mask add requires --shape rect|ellipse|polygon or --shape-json",
                ));
            }
        },
    };
    if !has_coords && shape_type.is_none() {
        return Ok(None);
    }
    match target {
        "rect" => {
            if center.is_some() || radii.is_some() || points.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "rect masks accept --x/--y/--width/--height/--corner-radius",
                ));
            }
            let mut shape = match existing {
                Some(MaskShape::Rect {
                    x,
                    y,
                    width,
                    height,
                    corner_radius,
                }) => MaskShape::Rect {
                    x: *x,
                    y: *y,
                    width: *width,
                    height: *height,
                    corner_radius: *corner_radius,
                },
                _ => MaskShape::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: width.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "rect masks require --width")
                    })?,
                    height: height.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "rect masks require --height")
                    })?,
                    corner_radius: 0.0,
                },
            };
            if let MaskShape::Rect {
                x: sx,
                y: sy,
                width: sw,
                height: sh,
                corner_radius: sr,
            } = &mut shape
            {
                if let Some(value) = x {
                    *sx = value;
                }
                if let Some(value) = y {
                    *sy = value;
                }
                if let Some(value) = width {
                    *sw = value;
                }
                if let Some(value) = height {
                    *sh = value;
                }
                if let Some(value) = corner_radius {
                    *sr = value;
                }
            }
            Ok(Some(shape))
        }
        "ellipse" => {
            if x.is_some()
                || y.is_some()
                || width.is_some()
                || height.is_some()
                || corner_radius.is_some()
                || points.is_some()
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "ellipse masks accept --center and --radii",
                ));
            }
            let parsed_center = center
                .map(|text| crate::parse_vec2(text, "mask center"))
                .transpose()?;
            let parsed_radii = radii
                .map(|text| crate::parse_vec2(text, "mask radii"))
                .transpose()?;
            let mut shape = match existing {
                Some(MaskShape::Ellipse { center, radii }) => MaskShape::Ellipse {
                    center: *center,
                    radii: *radii,
                },
                _ => MaskShape::Ellipse {
                    center: parsed_center.unwrap_or(Vec2::ZERO),
                    radii: parsed_radii.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "ellipse masks require --radii")
                    })?,
                },
            };
            if let MaskShape::Ellipse {
                center: existing_center,
                radii: existing_radii,
            } = &mut shape
            {
                if let Some(value) = parsed_center {
                    *existing_center = value;
                }
                if let Some(value) = parsed_radii {
                    *existing_radii = value;
                }
            }
            Ok(Some(shape))
        }
        "polygon" => {
            if x.is_some()
                || y.is_some()
                || width.is_some()
                || height.is_some()
                || corner_radius.is_some()
                || center.is_some()
                || radii.is_some()
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "polygon masks accept --points",
                ));
            }
            let parsed_points = points.map(parse_mask_points).transpose()?;
            let shape = match existing {
                Some(MaskShape::Polygon { points }) if parsed_points.is_none() => {
                    MaskShape::Polygon {
                        points: points.clone(),
                    }
                }
                _ => MaskShape::Polygon {
                    points: parsed_points.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "polygon masks require --points")
                    })?,
                },
            };
            Ok(Some(shape))
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::Internal,
            "mask shape kind validated above",
        )),
    }
}

fn apply_transform_fields(
    transform: &mut Transform,
    position: Option<&str>,
    rotation: Option<&str>,
    scale: Option<&str>,
    anchor: Option<&str>,
) -> Result<(), ErrorInfo> {
    if let Some(value) = position {
        transform.position = crate::parse_vec3(value)?;
    }
    if let Some(value) = rotation {
        transform.rotation = crate::parse_vec3(value)?;
    }
    if let Some(value) = scale {
        transform.scale = crate::parse_vec3(value)?;
    }
    if let Some(value) = anchor {
        transform.anchor = crate::parse_vec2(value, "anchor")?;
    }
    Ok(())
}

pub(crate) fn apply_node_edits(
    node: &mut Node,
    edit: &NodeEditArgs,
    creating: bool,
    project_fps: ninocut_core::FrameRate,
    session_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    let kind = node.kind.kind_name();

    let geometry_flag = edit.size.is_some() || edit.clear_size;
    if geometry_flag && !matches!(kind, "rect" | "ellipse" | "image" | "video" | "html" | "mesh3d") {
        let message = if kind == "path" {
            "--size/--clear-size does not apply to path nodes; path bounds come from --commands".to_owned()
        } else {
            format!("--size/--clear-size does not apply to {kind} nodes")
        };
        return Err(ErrorInfo::new(ErrorCode::InvalidArgument, message));
    }
    reject_flag(
        edit.clear_size && kind != "mesh3d",
        "--clear-size only applies to mesh3d nodes",
    )?;
    reject_flag(
        edit.size.is_some() && edit.clear_size,
        "--size conflicts with --clear-size",
    )?;

    let corner_flag = edit.corner_radius.is_some()
        || edit.corner_top_left.is_some()
        || edit.corner_top_right.is_some()
        || edit.corner_bottom_right.is_some()
        || edit.corner_bottom_left.is_some();
    reject_flag(
        corner_flag && !matches!(kind, "rect" | "image"),
        "corner radius flags only apply to rect or image nodes",
    )?;

    let asset_flag = edit.asset.is_some() || edit.fit.is_some();
    reject_flag(
        asset_flag && !matches!(kind, "image" | "video" | "mesh3d"),
        "--asset/--fit only apply to image, video, or mesh3d nodes",
    )?;
    reject_flag(
        edit.fit.is_some() && kind != "image",
        "--fit only applies to image nodes",
    )?;

    let video_flag = edit.source_in.is_some()
        || edit.source_in_frame.is_some()
        || edit.source_out.is_some()
        || edit.source_out_frame.is_some()
        || edit.clear_source_out
        || edit.speed.is_some()
        || edit.volume.is_some()
        || edit.looped.is_some();
    reject_flag(
        video_flag && kind != "video",
        "video flags only apply to video nodes",
    )?;
    reject_flag(
        edit.clear_source_out
            && (edit.source_out.is_some() || edit.source_out_frame.is_some()),
        "--clear-source-out conflicts with --source-out/--source-out-frame",
    )?;

    let text_flag = edit.content.is_some()
        || edit.font_family.is_some()
        || edit.font_size.is_some()
        || edit.font_weight.is_some()
        || edit.font_style.is_some()
        || edit.text_color.is_some()
        || edit.line_height.is_some()
        || edit.letter_spacing.is_some()
        || edit.text_align.is_some()
        || edit.max_width.is_some()
        || edit.clear_max_width
        || edit.box_size.is_some()
        || edit.clear_box;
    reject_flag(text_flag && kind != "text", "text flags only apply to text nodes")?;
    reject_flag(
        edit.clear_max_width && edit.max_width.is_some(),
        "--clear-max-width conflicts with --max-width",
    )?;
    reject_flag(
        edit.clear_box && edit.box_size.is_some(),
        "--clear-box conflicts with --box-size",
    )?;

    let html_flag = edit.markup.is_some() || edit.markup_file.is_some();
    reject_flag(html_flag && kind != "html", "--markup/--markup-file only apply to html nodes")?;
    reject_flag(
        edit.markup.is_some() && edit.markup_file.is_some(),
        "--markup conflicts with --markup-file",
    )?;

    let path_flag = edit.commands.is_some()
        || edit.commands_file.is_some()
        || edit.closed.is_some()
        || edit.fill_rule.is_some();
    reject_flag(path_flag && kind != "path", "path flags only apply to path nodes")?;
    reject_flag(
        edit.commands.is_some() && edit.commands_file.is_some(),
        "--commands conflicts with --commands-file",
    )?;
    reject_flag(
        edit.adjustment.is_some() && kind != "group",
        "--adjustment only applies to group nodes",
    )?;
    reject_flag(
        edit.clear_tags && !edit.tags.is_empty(),
        "--clear-tags conflicts with --tag",
    )?;

    let precomp_flag = edit.precomp.is_some()
        || edit.time_offset.is_some()
        || edit.time_scale.is_some()
        || edit.time_remap.is_some()
        || edit.time_remap_file.is_some()
        || edit.clear_time_remap;
    reject_flag(
        precomp_flag && kind != "precomp",
        "--precomp and precomp timing flags only apply to precomp nodes",
    )?;
    reject_flag(
        edit.time_remap.is_some() && edit.time_remap_file.is_some(),
        "--time-remap conflicts with --time-remap-file",
    )?;
    reject_flag(
        edit.clear_time_remap
            && (edit.time_remap.is_some() || edit.time_remap_file.is_some()),
        "--clear-time-remap conflicts with --time-remap/--time-remap-file",
    )?;

    reject_flag(
        edit.fill.is_some() && edit.clear_fill,
        "--fill conflicts with --clear-fill",
    )?;
    reject_flag(
        edit.track_matte.is_some() && edit.clear_track_matte,
        "--track-matte conflicts with --clear-track-matte",
    )?;
    reject_flag(
        edit.clear_stroke && (edit.stroke_color.is_some() || edit.stroke_width.is_some()),
        "--clear-stroke conflicts with stroke fields",
    )?;
    let fill_gradient_flags = edit.fill_gradient.is_some()
        || edit.fill_gradient_kind.is_some()
        || edit.fill_gradient_angle.is_some()
        || edit.fill_gradient_shape.is_some()
        || edit.fill_gradient_center.is_some()
        || !edit.fill_gradient_stops.is_empty();
    reject_flag(
        edit.clear_fill_gradient && fill_gradient_flags,
        "--clear-fill-gradient conflicts with fill gradient fields",
    )?;
    reject_flag(
        edit.fill.is_some() && fill_gradient_flags,
        "material may not set both fill and fill_gradient; pass --clear-fill or --clear-fill-gradient",
    )?;
    let stroke_gradient_flags = edit.stroke_gradient.is_some()
        || edit.stroke_gradient_kind.is_some()
        || edit.stroke_gradient_angle.is_some()
        || edit.stroke_gradient_shape.is_some()
        || edit.stroke_gradient_center.is_some()
        || edit.stroke_gradient_width.is_some()
        || !edit.stroke_gradient_stops.is_empty();
    reject_flag(
        edit.clear_stroke_gradient && stroke_gradient_flags,
        "--clear-stroke-gradient conflicts with stroke gradient fields",
    )?;
    let solid_stroke_flags = edit.stroke_color.is_some() || edit.stroke_width.is_some();
    reject_flag(
        solid_stroke_flags && stroke_gradient_flags,
        "material may not set both stroke and stroke_gradient; pass --clear-stroke or --clear-stroke-gradient",
    )?;

    // Common node fields.
    if let Some(name) = &edit.name {
        node.name = name.clone();
    }
    if let Some(value) = &edit.position {
        node.transform.position = crate::parse_vec3(value)?;
    }
    if let Some(value) = &edit.rotation {
        node.transform.rotation = crate::parse_vec3(value)?;
    }
    if let Some(value) = &edit.scale {
        node.transform.scale = crate::parse_vec3(value)?;
    }
    if let Some(value) = &edit.anchor {
        node.transform.anchor = crate::parse_vec2(value, "anchor")?;
    }
    if let Some(value) = &edit.anchor_mode {
        node.anchor_mode = parse_anchor_mode(value)?;
    }
    if let Some(visible) = edit.visible {
        node.visible = visible;
    }
    if let Some(adjustment) = edit.adjustment {
        reject_flag(
            adjustment && !node.children.is_empty(),
            "group nodes with children cannot become adjustment layers; reparent or delete children first",
        )?;
        node.adjustment = adjustment;
    }
    if edit.clear_tags {
        node.tags.clear();
    } else if !edit.tags.is_empty() {
        node.tags = parse_node_tags(&node.id, &edit.tags)?;
    }
    if let Some(opacity) = edit.opacity {
        node.opacity = opacity;
    }
    if let Some(mode) = &edit.blend_mode {
        node.blend_mode = parse_blend_mode(mode)?;
    }
    if edit.clear_track_matte {
        node.track_matte = None;
    } else if let Some(value) = &edit.track_matte {
        node.track_matte = Some(parse_track_matte(value)?);
    }
    let mut new_fill = node.material.fill;
    if edit.clear_fill {
        new_fill = None;
    } else if let Some(fill) = &edit.fill {
        new_fill = Some(parse_color_arg(fill, "fill")?);
    } else if fill_gradient_flags {
        new_fill = None;
    }
    let fill_gradient_change = if edit.clear_fill_gradient {
        Some(None)
    } else if fill_gradient_flags {
        Some(Some(
            gradient_from_fields(
                edit.fill_gradient.as_deref(),
                edit.fill_gradient_kind.as_deref(),
                edit.fill_gradient_angle,
                edit.fill_gradient_shape.as_deref(),
                edit.fill_gradient_center.as_deref(),
                &edit.fill_gradient_stops,
                "fill-gradient",
            )?
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "fill gradient flags did not produce a gradient",
                )
            })?,
        ))
    } else if edit.fill.is_some() {
        Some(None)
    } else {
        None
    };
    let mut new_fill_gradient = node.material.fill_gradient.clone();
    if let Some(change) = fill_gradient_change {
        new_fill_gradient = change;
    }
    if new_fill.is_some() && new_fill_gradient.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "material may not set both fill and fill_gradient; pass --clear-fill or --clear-fill-gradient",
        ));
    }
    node.material.fill = new_fill;
    node.material.fill_gradient = new_fill_gradient;

    let mut new_stroke = node.material.stroke;
    if edit.clear_stroke {
        new_stroke = None;
    } else if solid_stroke_flags {
        let existing = node.material.stroke;
        let color = match &edit.stroke_color {
            Some(value) => parse_color_arg(value, "stroke color")?,
            None => existing.map(|stroke| stroke.color).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "stroke requires both --stroke-color and --stroke-width when no stroke exists",
                )
            })?,
        };
        let width = match edit.stroke_width {
            Some(value) => value,
            None => existing.map(|stroke| stroke.width).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "stroke requires both --stroke-color and --stroke-width when no stroke exists",
                )
            })?,
        };
        new_stroke = Some(Stroke { color, width });
    } else if stroke_gradient_flags {
        new_stroke = None;
    }
    let stroke_gradient_change = if edit.clear_stroke_gradient {
        Some(None)
    } else if stroke_gradient_flags {
        Some(stroke_gradient_from_fields(
            edit.stroke_gradient.as_deref(),
            edit.stroke_gradient_kind.as_deref(),
            edit.stroke_gradient_angle,
            edit.stroke_gradient_shape.as_deref(),
            edit.stroke_gradient_center.as_deref(),
            edit.stroke_gradient_width,
            &edit.stroke_gradient_stops,
            "stroke-gradient",
        )?)
    } else if solid_stroke_flags {
        Some(None)
    } else {
        None
    };
    let mut new_stroke_gradient = node.material.stroke_gradient.clone();
    if let Some(change) = stroke_gradient_change {
        new_stroke_gradient = change;
    }
    if new_stroke.is_some() && new_stroke_gradient.is_some() {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "material may not set both stroke and stroke_gradient; pass --clear-stroke or --clear-stroke-gradient",
        ));
    }
    node.material.stroke = new_stroke;
    node.material.stroke_gradient = new_stroke_gradient;

    // Kind-specific fields.
    match &mut node.kind {
        NodeKind::Group => {}
        NodeKind::Rect { size, corner_radii } => {
            if let Some(value) = &edit.size {
                *size = parse_size(value, "size")?;
            }
            if let Some(radius) = edit.corner_radius {
                *corner_radii = CornerRadii::uniform(radius);
            }
            if let Some(value) = edit.corner_top_left {
                corner_radii.top_left = value;
            }
            if let Some(value) = edit.corner_top_right {
                corner_radii.top_right = value;
            }
            if let Some(value) = edit.corner_bottom_right {
                corner_radii.bottom_right = value;
            }
            if let Some(value) = edit.corner_bottom_left {
                corner_radii.bottom_left = value;
            }
        }
        NodeKind::Ellipse { radii } => {
            if let Some(value) = &edit.size {
                let size = parse_size(value, "size")?;
                *radii = Vec2::new(size.x * 0.5, size.y * 0.5);
            }
        }
        NodeKind::Image {
            asset,
            size,
            fit,
            corner_radii,
        } => {
            if let Some(value) = &edit.asset {
                *asset = parse_asset_id(value)?;
            }
            if let Some(value) = &edit.size {
                *size = parse_size(value, "size")?;
            }
            if let Some(value) = &edit.fit {
                *fit = parse_image_fit(value)?;
            }
            if let Some(radius) = edit.corner_radius {
                *corner_radii = CornerRadii::uniform(radius);
            }
            if let Some(value) = edit.corner_top_left {
                corner_radii.top_left = value;
            }
            if let Some(value) = edit.corner_top_right {
                corner_radii.top_right = value;
            }
            if let Some(value) = edit.corner_bottom_right {
                corner_radii.bottom_right = value;
            }
            if let Some(value) = edit.corner_bottom_left {
                corner_radii.bottom_left = value;
            }
        }
        NodeKind::Text {
            content,
            style,
            box_size,
        } => {
            if let Some(value) = &edit.content {
                *content = value.clone();
            }
            if let Some(value) = &edit.font_family {
                style.font_family = value.clone();
            }
            if let Some(value) = edit.font_size {
                style.font_size = value;
            }
            if let Some(value) = edit.font_weight {
                style.font_weight = value;
            }
            if let Some(value) = &edit.font_style {
                style.font_style = parse_font_style(value)?;
            }
            if let Some(value) = &edit.text_color {
                style.color = parse_color_arg(value, "text color")?;
            }
            if let Some(value) = edit.line_height {
                style.line_height = value;
            }
            if let Some(value) = edit.letter_spacing {
                style.letter_spacing = value;
            }
            if let Some(value) = &edit.text_align {
                style.align = parse_text_align(value)?;
            }
            if edit.clear_max_width {
                style.max_width = None;
            } else if let Some(value) = edit.max_width {
                style.max_width = Some(value);
            }
            if edit.clear_box {
                *box_size = None;
            } else if let Some(value) = &edit.box_size {
                let value = value.trim();
                if value.eq_ignore_ascii_case("auto") {
                    *box_size = Some(TextBoxSize::Auto);
                } else {
                    *box_size = Some(TextBoxSize::Fixed(parse_size(value, "box size")?));
                }
            }
        }
        NodeKind::Video {
            asset,
            size,
            source_in,
            source_out,
            speed,
            volume,
            looped,
        } => {
            if let Some(value) = &edit.asset {
                *asset = parse_asset_id(value)?;
            }
            if let Some(value) = &edit.size {
                *size = parse_size(value, "size")?;
            }
            if let Some(value) = optional_time(
                edit.source_in.clone(),
                edit.source_in_frame,
                project_fps,
                "video source_in",
            )? {
                *source_in = value;
            }
            if let Some(value) = optional_time(
                edit.source_out.clone(),
                edit.source_out_frame,
                project_fps,
                "video source_out",
            )? {
                *source_out = Some(value);
            }
            if edit.clear_source_out {
                *source_out = None;
            }
            if let Some(value) = edit.speed {
                *speed = value;
            }
            if let Some(value) = edit.volume {
                *volume = value;
            }
            if let Some(value) = edit.looped {
                *looped = value;
            }
        }
        NodeKind::Html { markup, size } => {
            if let Some(value) = &edit.markup {
                *markup = value.clone();
            } else if let Some(path) = &edit.markup_file {
                *markup = read_markup_file(path, session_id)?;
            }
            if let Some(value) = &edit.size {
                *size = parse_size(value, "size")?;
            }
        }
        NodeKind::Mesh3D { asset, size } => {
            if let Some(value) = &edit.asset {
                *asset = parse_asset_id(value)?;
            }
            if edit.clear_size {
                *size = None;
            } else if let Some(value) = &edit.size {
                *size = Some(parse_size(value, "size")?);
            }
        }
        NodeKind::Path {
            commands,
            closed,
            fill_rule,
        } => {
            if let Some(raw) = &edit.commands {
                *commands = parse_path_commands_json(raw)?;
            } else if let Some(path) = &edit.commands_file {
                let raw = read_session_text_file(
                    path,
                    session_id,
                    "path commands",
                    MAX_MARKUP_BYTES,
                )?;
                *commands = parse_path_commands_json(&raw)?;
            }
            if let Some(value) = edit.closed {
                *closed = value;
            }
            if let Some(value) = &edit.fill_rule {
                *fill_rule = parse_path_fill_rule(value)?;
            }
        }
        NodeKind::Precomp {
            precomp,
            time_offset,
            time_scale,
            time_remap,
        } => {
            if let Some(value) = &edit.precomp {
                *precomp = crate::editor::common::parse_precomp_id(value)?;
            }
            if let Some(value) = &edit.time_offset {
                *time_offset = crate::editor::common::parse_rational_time(
                    value,
                    "precomp time offset",
                )?;
            }
            if let Some(value) = &edit.time_scale {
                *time_scale =
                    crate::editor::common::parse_rational_time(value, "precomp time scale")?;
            }
            if edit.clear_time_remap {
                *time_remap = None;
            } else if let Some(raw) = &edit.time_remap {
                *time_remap = Some(parse_time_remap_json(raw)?);
            } else if let Some(path) = &edit.time_remap_file {
                let raw = read_session_text_file(
                    path,
                    session_id,
                    "time remap",
                    MAX_MARKUP_BYTES,
                )?;
                *time_remap = Some(parse_time_remap_json(&raw)?);
            }
        }
    }

    if creating {
        match &node.kind {
            NodeKind::Rect { .. } => reject_flag(
                edit.size.is_none(),
                "rect nodes require --size width,height",
            )?,
            NodeKind::Ellipse { .. } => reject_flag(
                edit.size.is_none(),
                "ellipse nodes require --size width,height",
            )?,
            NodeKind::Image { .. } => {
                reject_flag(edit.asset.is_none(), "image nodes require --asset")?;
                reject_flag(edit.size.is_none(), "image nodes require --size width,height")?;
            }
            NodeKind::Text { .. } => reject_flag(
                edit.content.is_none(),
                "text nodes require --content",
            )?,
            NodeKind::Video { .. } => {
                reject_flag(edit.asset.is_none(), "video nodes require --asset")?;
                reject_flag(edit.size.is_none(), "video nodes require --size width,height")?;
            }
            NodeKind::Html { .. } => {
                reject_flag(
                    edit.markup.is_none() && edit.markup_file.is_none(),
                    "html nodes require --markup or --markup-file",
                )?;
                reject_flag(edit.size.is_none(), "html nodes require --size width,height")?;
            }
            NodeKind::Mesh3D { .. } => {
                reject_flag(edit.asset.is_none(), "mesh3d nodes require --asset")?;
            }
            NodeKind::Path { .. } => {
                reject_flag(
                    edit.commands.is_none() && edit.commands_file.is_none(),
                    "path nodes require --commands JSON or --commands-file",
                )?;
            }
            NodeKind::Precomp { .. } => {
                reject_flag(edit.precomp.is_none(), "precomp nodes require --precomp ID")?;
            }
            NodeKind::Group => {}
        }
    }
    Ok(())
}

fn effective_opacity(scene: &ninocut_scene::Scene, id: &NodeId) -> f32 {
    let mut value = 1.0f32;
    let mut current = Some(id.clone());
    let mut guard = 0usize;
    while let Some(candidate) = current {
        if guard > scene.node_count() {
            break;
        }
        guard += 1;
        let Some(node) = scene.node(&candidate) else {
            break;
        };
        value *= node.opacity;
        current = node.parent.clone();
    }
    value
}

fn ancestors(scene: &ninocut_scene::Scene, id: &NodeId) -> Vec<String> {
    let mut result = Vec::new();
    let mut current = scene.node(id).and_then(|node| node.parent.clone());
    let mut guard = 0usize;
    while let Some(candidate) = current {
        if guard > scene.node_count() {
            break;
        }
        guard += 1;
        result.push(candidate.to_string());
        current = scene
            .node(&candidate)
            .and_then(|node| node.parent.clone());
    }
    result.reverse();
    result
}

fn static_bounds_payload(project: &ninocut_engine::Project, id: &NodeId) -> Result<serde_json::Value, ErrorInfo> {
    let node = project
        .scene
        .node(id)
        .ok_or_else(|| ErrorInfo::new(ErrorCode::NotFound, format!("scene node `{id}` does not exist")))?;
    let local = project.scene.node_local_bounds(node);
    let world = project.scene.world_bounds(id).map_err(scene_error)?;
    let visible_world = project.scene.visible_world_bounds(id).map_err(scene_error)?;
    let effective_visible = project
        .scene
        .is_effectively_visible(id)
        .map_err(scene_error)?;
    let mut payload = json!({
        "id": id.to_string(),
        "kind": node.kind.kind_name(),
        "anchor_mode": node.anchor_mode,
        "local_bounds": local,
        "world_bounds": world,
        "visible_world_bounds": visible_world,
        "effective_visible": effective_visible,
        "effective_opacity": effective_opacity(&project.scene, id),
        "ancestors": ancestors(&project.scene, id),
        "mask_count": node.masks.len(),
    });
    if node.adjustment {
        payload["adjustment"] = json!(true);
    }
    payload["track_matte"] = json!(&node.track_matte);
    if let Some(info) = precomp_instance_info(&project.scene, node, None) {
        payload["precomp"] = info;
    }
    Ok(payload)
}

fn resolve_node_frame(
    project: &ninocut_engine::Project,
    frame: Option<u64>,
    fps: Option<&str>,
) -> Result<Option<(u64, ninocut_core::FrameRate)>, ErrorInfo> {
    match frame {
        Some(frame) => {
            let rate = crate::resolve_frame_rate(fps, Some(project.fps))?;
            Ok(Some((frame, rate)))
        }
        None => {
            if fps.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--fps requires --frame",
                ));
            }
            Ok(None)
        }
    }
}

fn evaluated_bounds_payload(
    project: &ninocut_engine::Project,
    id: &NodeId,
    evaluated: &ninocut_engine::EvaluatedNode,
    frame: Option<(u64, ninocut_core::FrameRate)>,
) -> Result<serde_json::Value, ErrorInfo> {
    let node = project
        .scene
        .node(id)
        .ok_or_else(|| ErrorInfo::new(ErrorCode::NotFound, format!("scene node `{id}` does not exist")))?;
    let mut payload = json!({
        "id": id.to_string(),
        "kind": node.kind.kind_name(),
        "anchor_mode": evaluated.anchor_mode,
        "animated": evaluated.animated,
        "local_bounds": &evaluated.local_bounds,
        "world_bounds": &evaluated.world_bounds,
        "visible_world_bounds": &evaluated.visible_world_bounds,
        "visible": evaluated.node.visible,
        "opacity": evaluated.node.opacity,
        "effective_visible": evaluated.effective_visible,
        "effective_opacity": evaluated.effective_opacity,
        "ancestors": ancestors(&project.scene, id),
        "mask_count": node.masks.len(),
        "track_matte": &node.track_matte,
        "text_metrics": &evaluated.text_metrics,
    });
    if evaluated.node.adjustment {
        payload["adjustment"] = json!(true);
    }
    if let Some((frame_index, rate)) = frame {
        payload["frame"] = json!(frame_index);
        payload["fps"] = json!(format!("{}/{}", rate.numerator, rate.denominator));
    }
    let at_time = frame.map(|(frame_index, rate)| Time::from_frames(frame_index, rate));
    if let Some(info) = precomp_instance_info(&project.scene, &evaluated.node, at_time) {
        payload["precomp"] = info;
    }
    Ok(payload)
}

fn node_summary(project: &ninocut_engine::Project, id: &NodeId) -> serde_json::Value {
    let Some(node) = project.scene.node(id) else {
        return json!({ "id": id.to_string() });
    };
    let mut value = json!({
        "id": node.id.to_string(),
        "name": &node.name,
        "kind": node.kind.kind_name(),
        "parent": node.parent.as_ref().map(ToString::to_string),
        "children": node.children.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "visible": node.visible,
        "opacity": node.opacity,
    });
    if node.adjustment {
        value["adjustment"] = json!(true);
    }
    if !node.tags.is_empty() {
        value["tags"] = json!(&node.tags);
    }
    if let NodeKind::Precomp { precomp, .. } = &node.kind {
        value["precomp"] = json!(precomp.to_string());
    }
    value
}

fn tree_node(project: &ninocut_engine::Project, id: &NodeId, count: &mut usize) -> serde_json::Value {
    *count += 1;
    let mut value = node_summary(project, id);
    let children = project
        .scene
        .children(id)
        .map(|children| {
            children
                .iter()
                .map(|child| tree_node(project, child, count))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    value["children"] = serde_json::Value::Array(children);
    value
}

pub fn dispatch(
    command: NodeCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        NodeCommand::Create {
            kind,
            id,
            parent,
            edit,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&id)?;
            if project.scene.node(&id).is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("scene node `{id}` already exists"),
                ));
            }
            let kind_name = parse_kind(&kind)?;
            let parent_id = parent
                .as_deref()
                .map(parse_node_id)
                .transpose()?;
            if let Some(parent_id) = &parent_id {
                if project.scene.node(parent_id).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("parent node `{parent_id}` does not exist"),
                    ));
                }
            }
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_create("node.create", &id, parent_id.as_ref())?;
            }
            let mut node = Node::new(id.clone(), placeholder_kind(kind_name)?);
            apply_node_edits(&mut node, &edit, true, project.fps, session_id)?;
            validate_precomp_source(&project.scene, &node)?;
            if let Some(parent_id) = parent_id {
                node.parent = Some(parent_id);
            }
            project.scene.add_node(node).map_err(scene_error)?;
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let saved = project
                .scene
                .node(&id)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize node: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["node"] = saved;
            payload["nodes"] = json!(project.scene.node_count());
            finish(
                output,
                "node.create",
                payload,
                format!(
                    "created {} node `{}` ({} node(s) total)",
                    kind_name,
                    id,
                    project.scene.node_count()
                ),
            )
        }
        NodeCommand::List { project: project_arg } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let nodes = project
                .scene
                .preorder()
                .iter()
                .filter_map(|id| project.scene.node(id))
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize nodes: {error}"))
                })?;
            let count = nodes.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["nodes"] = json!(nodes);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("node.list", &payload)
            } else {
                for id in project.scene.preorder() {
                    if let Some(node) = project.scene.node(&id) {
                        println!(
                            "{} {} ({}) parent={}",
                            id,
                            node.name,
                            node.kind.kind_name(),
                            node.parent
                                .as_ref()
                                .map_or("-".to_string(), ToString::to_string)
                        );
                    }
                }
                Ok(())
            }
        }
        NodeCommand::Show {
            node,
            frame,
            fps,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let Some(node_data) = project.scene.node(&id).cloned() else {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            };
            let node_value = serde_json::to_value(&node_data).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize node: {error}"))
            })?;
            let frame_info = resolve_node_frame(&project, frame, fps.as_deref())?;
            let (bounds, evaluated) = match frame_info {
                Some(frame_info) => {
                    let renderer = crate::select_renderer("cpu")?;
                    let evaluated = renderer
                        .evaluate_node_at_frame(&project.scene, &id, Some(frame_info))
                        .map_err(engine_error)?
                        .ok_or_else(|| {
                            ErrorInfo::new(
                                ErrorCode::NotFound,
                                format!("scene node `{id}` does not exist"),
                            )
                        })?;
                    let bounds =
                        evaluated_bounds_payload(&project, &id, &evaluated, Some(frame_info))?;
                    (bounds, Some(evaluated))
                }
                None => (static_bounds_payload(&project, &id)?, None),
            };
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = node_value;
            payload["bounds"] = bounds.clone();
            payload["masks"] = serde_json::to_value(&node_data.masks).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize masks: {error}"))
            })?;
            payload["track_matte"] = serde_json::to_value(&node_data.track_matte).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize track matte: {error}"),
                )
            })?;
            payload["id"] = json!(id.to_string());
            payload["effective_visible"] = bounds["effective_visible"].clone();
            payload["effective_opacity"] = bounds["effective_opacity"].clone();
            payload["ancestors"] = bounds["ancestors"].clone();
            payload["anchor_mode"] = bounds["anchor_mode"].clone();
            if node_data.adjustment {
                payload["adjustment"] = json!(true);
            }
            if let (Some(frame_info), Some(evaluated)) = (frame_info, evaluated.as_ref()) {
                let (frame_index, rate) = frame_info;
                payload["effective"] = serde_json::to_value(evaluated).map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize effective node: {error}"))
                })?;
                let time = ninocut_core::Time::from_frames(frame_index, rate);
                let sample = project
                    .scene
                    .evaluate_node_animations(&id, time)
                    .map_err(scene_error)?;
                let mut animation = std::collections::BTreeMap::new();
                for (path, value) in sample.iter() {
                    animation.insert(
                        path.to_string(),
                        serde_json::to_value(value).map_err(|error| {
                            ErrorInfo::new(
                                ErrorCode::Internal,
                                format!("serialize animation value: {error}"),
                            )
                        })?,
                    );
                }
                payload["animation"] = serde_json::to_value(animation).map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize animation: {error}"))
                })?;
                payload["frame"] = json!(frame_index);
                payload["fps"] = json!(format!("{}/{}", rate.numerator, rate.denominator));
            }
            if let Some(states) = project.html_states_for(&id) {
                payload["html_states"] = serde_json::to_value(states).map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize html states: {error}"))
                })?;
            }
            let show_time = frame_info.map(|(frame_index, rate)| Time::from_frames(frame_index, rate));
            if let Some(info) = precomp_instance_info(&project.scene, &node_data, show_time) {
                payload["precomp"] = info;
            }
            if output.is_json() {
                output.success("node.show", &payload)
            } else {
                println!(
                    "node `{}` {} name=`{}` visible={} opacity={} effective_visible={}",
                    id,
                    node_data.kind.kind_name(),
                    node_data.name,
                    node_data.visible,
                    node_data.opacity,
                    bounds["effective_visible"]
                );
                println!(
                    "  local_bounds: {}",
                    serde_json::to_string(&bounds["local_bounds"]).unwrap_or_default()
                );
                println!(
                    "  world_bounds: {}",
                    serde_json::to_string(&bounds["world_bounds"]).unwrap_or_default()
                );
                Ok(())
            }
        }
        NodeCommand::Bounds {
            node,
            frame,
            fps,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let frame_info = resolve_node_frame(&project, frame, fps.as_deref())?;
            let renderer = crate::select_renderer("cpu")?;
            let evaluated = renderer
                .evaluate_node_at_frame(&project.scene, &id, frame_info)
                .map_err(engine_error)?
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("scene node `{id}` does not exist"),
                    )
                })?;
            let bounds = evaluated_bounds_payload(&project, &id, &evaluated, frame_info)?;
            let mut payload = project_payload(&project_file, session_id);
            if let (Some(target), Some(source)) =
                (payload.as_object_mut(), bounds.as_object())
            {
                for (key, value) in source {
                    target.insert(key.clone(), value.clone());
                }
            }
            if output.is_json() {
                output.success("node.bounds", &payload)
            } else {
                println!(
                    "node `{}` anchor_mode={:?} effective_visible={} effective_opacity={} local={} world={} visible_world={}",
                    id,
                    bounds["anchor_mode"],
                    bounds["effective_visible"],
                    bounds["effective_opacity"],
                    serde_json::to_string(&bounds["local_bounds"]).unwrap_or_default(),
                    serde_json::to_string(&bounds["world_bounds"]).unwrap_or_default(),
                    serde_json::to_string(&bounds["visible_world_bounds"]).unwrap_or_default()
                );
                Ok(())
            }
        }
        NodeCommand::Tree {
            node,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let mut count = 0usize;
            let tree = if let Some(node) = node {
                let id = parse_node_id(&node)?;
                if project.scene.node(&id).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("scene node `{id}` does not exist"),
                    ));
                }
                vec![tree_node(&project, &id, &mut count)]
            } else {
                project
                    .scene
                    .roots()
                    .iter()
                    .map(|id| tree_node(&project, id, &mut count))
                    .collect()
            };
            let mut payload = project_payload(&project_file, session_id);
            payload["tree"] = json!(tree);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("node.tree", &payload)
            } else {
                print_tree_human(&tree, 0);
                Ok(())
            }
        }
        NodeCommand::Update {
            node,
            edit,
            project: project_arg,
        } => {
            if !edit.has_changes() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "node update requires at least one property flag",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let mut updated = project.scene.node(&id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                )
            })?;
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                template::check_node_edit_allowed(locks, "node.update", &id, &edit)?;
            }
            apply_node_edits(&mut updated, &edit, false, project.fps, session_id)?;
            validate_precomp_source(&project.scene, &updated)?;
            project
                .scene
                .update_node(&id, move |node| {
                    *node = updated;
                    Ok(())
                })
                .map_err(scene_error)?;
            project.reconcile_html_states();
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let node_value = project
                .scene
                .node(&id)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize node: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["node"] = node_value;
            payload["updated"] = json!(true);
            finish(
                output,
                "node.update",
                payload,
                format!("updated node `{id}`"),
            )
        }
        NodeCommand::Delete {
            node,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_delete("node.delete", &project.scene, &id)?;
            }
            let removed = project.scene.remove_subtree(&id).map_err(scene_error)?;
            project.reconcile_html_states();
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let ids: Vec<String> = removed.iter().map(|node| node.id.to_string()).collect();
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["removed"] = json!(ids);
            payload["count"] = json!(ids.len());
            finish(
                output,
                "node.delete",
                payload,
                format!("deleted {} node(s) starting at `{}`", ids.len(), id),
            )
        }
        NodeCommand::Duplicate {
            node,
            new_id,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let source_id = parse_node_id(&node)?;
            let new_root = parse_node_id(&new_id)?;
            if project.scene.node(&source_id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{source_id}` does not exist"),
                ));
            }
            if project.scene.node(&new_root).is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("scene node `{new_root}` already exists"),
                ));
            }
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_duplicate("node.duplicate", &project.scene, &source_id, &new_root)?;
            }
            let order = project.scene.subtree_preorder(&source_id);
            let mut mapping = Vec::new();
            let mut new_ids = std::collections::BTreeMap::new();
            for old_id in &order {
                let mapped = if old_id == &source_id {
                    new_root.clone()
                } else {
                    parse_node_id(&format!("{new_root}:{old_id}"))?
                };
                if project.scene.node(&mapped).is_some() {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidState,
                        format!("scene node `{mapped}` already exists"),
                    ));
                }
                new_ids.insert(old_id.clone(), mapped.clone());
                mapping.push(json!({"from": old_id.to_string(), "to": mapped.to_string()}));
            }
            let source_parent = project
                .scene
                .node(&source_id)
                .and_then(|node| node.parent.clone());
            let mut added = Vec::new();
            for old_id in &order {
                let source = project.scene.node(old_id).cloned().ok_or_else(|| {
                    ErrorInfo::new(ErrorCode::Internal, "subtree node disappeared")
                })?;
                let mapped = new_ids[old_id].clone();
                let mut copy = source.clone();
                copy.id = mapped.clone();
                copy.children = Vec::new();
                copy.parent = if old_id == &source_id {
                    source_parent.clone()
                } else {
                    source.parent.as_ref().and_then(|parent| new_ids.get(parent).cloned())
                };
                if let Some(track_matte) = &mut copy.track_matte {
                    if let Some(mapped_matte) = new_ids.get(&track_matte.layer) {
                        track_matte.layer = mapped_matte.clone();
                    }
                }
                project.scene.add_node(copy).map_err(scene_error)?;
                added.push(mapped);
            }
            for old_id in &order {
                let mapped = &new_ids[old_id];
                let clips = project.scene.animations_for(old_id).to_vec();
                for clip in clips {
                    project
                        .scene
                        .attach_animation(mapped, clip)
                        .map_err(scene_error)?;
                }
            }
            project.reconcile_html_states();
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let node_value = project
                .scene
                .node(&new_root)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize node: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let mut payload = project_payload(&project_file, session_id);
            payload["source"] = json!(source_id.to_string());
            payload["id"] = json!(new_root.to_string());
            payload["node"] = node_value;
            payload["ids"] = json!(mapping);
            payload["count"] = json!(added.len());
            finish(
                output,
                "node.duplicate",
                payload,
                format!(
                    "duplicated node `{source_id}` as `{new_root}` ({} node(s))",
                    added.len()
                ),
            )
        }
        NodeCommand::Reparent {
            node,
            parent,
            to_root,
            index,
            project: project_arg,
        } => {
            if to_root && parent.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--parent conflicts with --to-root",
                ));
            }
            if !to_root && parent.is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "reparent requires --parent <ID> or --to-root",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            let parent_id = if to_root {
                None
            } else {
                let parent_id = parse_node_id(parent.as_deref().unwrap_or_default())?;
                if project.scene.node(&parent_id).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("parent node `{parent_id}` does not exist"),
                    ));
                }
                Some(parent_id)
            };
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_reparent(
                    "node.reparent",
                    &project.scene,
                    &id,
                    parent_id.as_ref(),
                )?;
            }
            if let Err(error) = project.scene.reparent(&id, parent_id.as_ref(), index) {
                return Err(match error {
                    ninocut_scene::SceneError::InvalidIndex { index, length } => {
                        ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "scene error: index {index} is out of range for length {length}; reparent index must be in 0..={length} (index == length appends, or omit --index)"
                            ),
                        )
                    }
                    other => scene_error(other),
                });
            }
            project.reconcile_html_states();
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["parent"] = json!(parent_id.as_ref().map(ToString::to_string));
            payload["index"] = json!(index);
            payload["node"] = project
                .scene
                .node(&id)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize node: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            finish(
                output,
                "node.reparent",
                payload,
                format!(
                    "reparented node `{id}` to {}",
                    parent_id
                        .as_ref()
                        .map_or("root".to_string(), ToString::to_string)
                ),
            )
        }
        NodeCommand::Reorder {
            node,
            index,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let current = project.scene.node(&id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                )
            })?;
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_reorder("node.reorder", &project.scene, &id)?;
            }
            project
                .scene
                .reorder_sibling(&id, index)
                .map_err(scene_error)?;
            project.reconcile_html_states();
            save_project(&project_file, &project, session_id)?;
            let siblings: Vec<String> = match &current.parent {
                Some(parent) => project
                    .scene
                    .node(parent)
                    .map(|parent| parent.children.iter().map(ToString::to_string).collect())
                    .unwrap_or_default(),
                None => project
                    .scene
                    .roots()
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            };
            let mut payload = project_payload(&project_file, session_id);
            payload["id"] = json!(id.to_string());
            payload["index"] = json!(index);
            payload["parent"] = json!(current.parent.as_ref().map(ToString::to_string));
            payload["siblings"] = json!(siblings);
            finish(
                output,
                "node.reorder",
                payload,
                format!("reordered node `{id}` to sibling index {index}"),
            )
        }
        NodeCommand::Import {
            file,
            parent,
            replace,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let raw = read_session_text_file(
                &file,
                session_id,
                "node import",
                MAX_IMPORT_JSON_BYTES,
            )?;
            let nodes = parse_node_import_document(&raw)?;
            let parent_id = parent
                .as_deref()
                .map(parse_node_id)
                .transpose()?;
            let template_locks = template::load_guard_for_project(&project_file, &project)?;
            if let Some(locks) = template_locks.as_ref() {
                locks.check_import(
                    "node.import",
                    &project.scene,
                    &nodes,
                    parent_id.as_ref(),
                )?;
            }
            let (ids, replaced_ids) =
                import_nodes_into_scene(&mut project.scene, nodes, parent_id.clone(), replace)?;
            project.reconcile_html_states();
            project.scene.validate().map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let count = ids.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["ids"] = json!(ids);
            payload["count"] = json!(count);
            payload["replaced"] = json!(replaced_ids);
            payload["parent"] = json!(parent_id.as_ref().map(ToString::to_string));
            payload["nodes"] = json!(project.scene.node_count());
            finish(
                output,
                "node.import",
                payload,
                format!(
                    "imported {} node(s) ({} replaced, {} total in scene){}",
                    count,
                    replaced_ids.len(),
                    project.scene.node_count(),
                    parent_id
                        .as_ref()
                        .map_or_else(String::new, |parent| format!(" under `{parent}`"))
                ),
            )
        }
        NodeCommand::Query {
            kind,
            parent,
            root,
            name_contains,
            tags,
            tag_prefixes,
            visible,
            animated,
            has_masks,
            has_track_matte,
            has_effects,
            frame,
            fps,
            project: project_arg,
        } => {
            if root && parent.is_some() {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "--parent conflicts with --root",
                ));
            }
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let kind_filter = kind.as_deref().map(parse_kind).transpose()?;
            let parent_filter = parent
                .as_deref()
                .map(parse_node_id)
                .transpose()?;
            if let Some(parent_id) = &parent_filter {
                if project.scene.node(parent_id).is_none() {
                    return Err(ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("parent node `{parent_id}` does not exist"),
                    ));
                }
            }
            let name_filter = name_contains.as_deref().map(str::to_lowercase);
            let tag_filters = tags
                .iter()
                .enumerate()
                .map(|(index, value)| parse_query_tag_filter("tags", index, value))
                .collect::<Result<Vec<_>, _>>()?;
            let tag_prefix_filters = tag_prefixes
                .iter()
                .enumerate()
                .map(|(index, value)| parse_query_tag_filter("tag_prefixes", index, value))
                .collect::<Result<Vec<_>, _>>()?;
            let frame_info = resolve_node_frame(&project, frame, fps.as_deref())?;
            let renderer = crate::select_renderer("cpu")?;
            let mut results = Vec::new();
            for id in project.scene.preorder() {
                let Some(node) = project.scene.node(&id) else {
                    continue;
                };
                if let Some(kind_filter) = kind_filter {
                    if node.kind.kind_name() != kind_filter {
                        continue;
                    }
                }
                if let Some(parent_id) = &parent_filter {
                    if node.parent.as_ref() != Some(parent_id) {
                        continue;
                    }
                }
                if root && node.parent.is_some() {
                    continue;
                }
                if let Some(needle) = &name_filter {
                    if !node.name.to_lowercase().contains(needle) {
                        continue;
                    }
                }
                if !tag_filters
                    .iter()
                    .all(|filter| node.tags.iter().any(|tag| tag == filter))
                {
                    continue;
                }
                if !tag_prefix_filters.iter().all(|prefix| {
                    node.tags.iter().any(|tag| {
                        tag == prefix
                            || tag
                                .strip_prefix(prefix.as_str())
                                .is_some_and(|rest| rest.starts_with('.'))
                    })
                }) {
                    continue;
                }
                if let Some(expected) = animated {
                    let is_animated = !project.scene.animations_for(&id).is_empty();
                    if is_animated != expected {
                        continue;
                    }
                }
                if let Some(expected) = has_masks {
                    if (!node.masks.is_empty()) != expected {
                        continue;
                    }
                }
                if let Some(expected) = has_track_matte {
                    if node.track_matte.is_some() != expected {
                        continue;
                    }
                }
                if let Some(expected) = has_effects {
                    if (!node.effects.is_empty() || !node.plugin_effects.is_empty()) != expected {
                        continue;
                    }
                }
                let evaluated = renderer
                    .evaluate_node_at_frame(&project.scene, &id, frame_info)
                    .map_err(engine_error)?
                    .ok_or_else(|| {
                        ErrorInfo::new(
                            ErrorCode::NotFound,
                            format!("scene node `{id}` does not exist"),
                        )
                    })?;
                if let Some(expected) = visible {
                    if evaluated.effective_visible != expected {
                        continue;
                    }
                }
                let mut result = json!({
                    "id": id.to_string(),
                    "name": evaluated.node.name,
                    "kind": evaluated.node.kind.kind_name(),
                    "parent": evaluated.node.parent.as_ref().map(ToString::to_string),
                    "child_count": evaluated.node.children.len(),
                    "visible": evaluated.node.visible,
                    "opacity": evaluated.node.opacity,
                    "animated": evaluated.animated,
                    "has_masks": !evaluated.node.masks.is_empty(),
                    "has_track_matte": evaluated.node.track_matte.is_some(),
                    "track_matte": &evaluated.node.track_matte,
                    "has_effects": !evaluated.node.effects.is_empty()
                        || !evaluated.node.plugin_effects.is_empty(),
                    "anchor_mode": evaluated.anchor_mode,
                    "local_bounds": &evaluated.local_bounds,
                    "world_bounds": &evaluated.world_bounds,
                    "effective_visible": evaluated.effective_visible,
                    "effective_opacity": evaluated.effective_opacity,
                    "text_metrics": &evaluated.text_metrics,
                });
                let query_time = frame_info.map(|(frame_index, rate)| Time::from_frames(frame_index, rate));
                if let Some(info) = precomp_instance_info(&project.scene, &evaluated.node, query_time) {
                    result["precomp"] = info;
                }
                if evaluated.node.adjustment {
                    result["adjustment"] = json!(true);
                }
                if !evaluated.node.tags.is_empty() {
                    result["tags"] = json!(&evaluated.node.tags);
                }
                results.push(result);
            }
            let count = results.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["nodes"] = json!(results);
            payload["count"] = json!(count);
            payload["filters"] = json!({
                "kind": kind_filter,
                "parent": parent_filter.as_ref().map(ToString::to_string),
                "root": root,
                "name_contains": name_contains,
                "tags": tag_filters,
                "tag_prefixes": tag_prefix_filters,
                "visible": visible,
                "animated": animated,
                "has_masks": has_masks,
                "has_track_matte": has_track_matte,
                "has_effects": has_effects,
                "frame": frame_info.map(|(index, _)| index),
                "fps": frame_info.map(|(_, rate)| format!("{}/{}", rate.numerator, rate.denominator)),
            });
            if output.is_json() {
                output.success("node.query", &payload)
            } else if results.is_empty() {
                println!("no nodes match the query");
                Ok(())
            } else {
                for entry in &results {
                    println!(
                        "{} {} ({}) parent={} animated={} visible={} masks={} effects={}",
                        entry["id"].as_str().unwrap_or("?"),
                        entry["name"].as_str().unwrap_or(""),
                        entry["kind"].as_str().unwrap_or("?"),
                        entry["parent"].as_str().unwrap_or("-"),
                        entry["animated"],
                        entry["effective_visible"],
                        entry["has_masks"],
                        entry["has_effects"]
                    );
                }
                Ok(())
            }
        }
        NodeCommand::Effect { command } => dispatch_effect(command, session_id, output),
        NodeCommand::PluginEffect { command } => {
            dispatch_plugin_effect(command, session_id, output)
        }
        NodeCommand::Mask { command } => dispatch_mask(command, session_id, output),
    }
}

fn print_tree_human(tree: &[serde_json::Value], depth: usize) {
    for node in tree {
        println!(
            "{}{} {} ({})",
            "  ".repeat(depth),
            node["id"].as_str().unwrap_or("?"),
            node["name"].as_str().unwrap_or(""),
            node["kind"].as_str().unwrap_or("?")
        );
        if let Some(children) = node["children"].as_array() {
            print_tree_human(children, depth + 1);
        }
    }
}

fn reject_unsupported_effect_target(
    scene: &ninocut_scene::Scene,
    id: &NodeId,
    action: &str,
) -> Result<(), ErrorInfo> {
    let Some(node) = scene.node(id) else {
        return Ok(());
    };
    if matches!(node.kind, NodeKind::Group) && !node.adjustment {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "cannot {action} effect on non-adjustment group node `{id}`: effects on group nodes are not rendered; apply effects to child nodes or mark a childless group as an adjustment layer with --adjustment"
            ),
        ));
    }
    if matches!(node.kind, NodeKind::Html { .. })
        && scene.children(id).is_some_and(|children| !children.is_empty())
    {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!(
                "cannot {action} effect on materialized HTML node `{id}`: effects on materialized HTML nodes are not rendered; apply effects to the HTML node before materializing or to its child nodes"
            ),
        ));
    }
    Ok(())
}

fn dispatch_effect(
    command: NodeEffectCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        NodeEffectCommand::Add {
            node,
            effect_type,
            radius,
            color,
            offset,
            blur,
            brightness,
            contrast,
            saturation,
            intensity,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            reject_unsupported_effect_target(&project.scene, &id, "add")?;
            let any_color_adjust = brightness.is_some() || contrast.is_some() || saturation.is_some();
            let effect = match effect_type.trim().to_ascii_lowercase().as_str() {
                "blur" => {
                    if color.is_some()
                        || offset.is_some()
                        || blur.is_some()
                        || any_color_adjust
                        || intensity.is_some()
                    {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "blur effects only accept --radius",
                        ));
                    }
                    let radius = radius.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "blur effects require --radius")
                    })?;
                    Effect::Blur { radius }
                }
                "shadow" => {
                    if radius.is_some() || any_color_adjust || intensity.is_some() {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "shadow effects only accept --color, --offset, and --blur",
                        ));
                    }
                    let color = color
                        .as_deref()
                        .ok_or_else(|| {
                            ErrorInfo::new(
                                ErrorCode::InvalidArgument,
                                "shadow effects require --color",
                            )
                        })
                        .and_then(|value| parse_color_arg(value, "shadow color"))?;
                    let offset = offset
                        .as_deref()
                        .ok_or_else(|| {
                            ErrorInfo::new(
                                ErrorCode::InvalidArgument,
                                "shadow effects require --offset x,y",
                            )
                        })
                        .and_then(|value| crate::parse_vec2(value, "shadow offset"))?;
                    let blur = blur.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "shadow effects require --blur")
                    })?;
                    Effect::Shadow { color, offset, blur }
                }
                "color_adjust" => {
                    if radius.is_some()
                        || color.is_some()
                        || offset.is_some()
                        || blur.is_some()
                        || intensity.is_some()
                    {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "color_adjust effects only accept --brightness, --contrast, and --saturation",
                        ));
                    }
                    if !any_color_adjust {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "color_adjust effects require at least one of --brightness, --contrast, or --saturation",
                        ));
                    }
                    Effect::ColorAdjust {
                        brightness: brightness.unwrap_or(1.0),
                        contrast: contrast.unwrap_or(1.0),
                        saturation: saturation.unwrap_or(1.0),
                    }
                }
                "glow" => {
                    if offset.is_some() || blur.is_some() || any_color_adjust {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            "glow effects only accept --color, --radius, and --intensity",
                        ));
                    }
                    let color = color
                        .as_deref()
                        .ok_or_else(|| {
                            ErrorInfo::new(ErrorCode::InvalidArgument, "glow effects require --color")
                        })
                        .and_then(|value| parse_color_arg(value, "glow color"))?;
                    let radius = radius.ok_or_else(|| {
                        ErrorInfo::new(ErrorCode::InvalidArgument, "glow effects require --radius")
                    })?;
                    Effect::Glow {
                        color,
                        radius,
                        intensity: intensity.unwrap_or(1.0),
                    }
                }
                other => {
                    return Err(ErrorInfo::new(
                        ErrorCode::InvalidArgument,
                        format!(
                            "unknown effect type `{other}`; use blur, shadow, color_adjust, or glow"
                        ),
                    ));
                }
            };
            let index = project
                .scene
                .node(&id)
                .map(|node| node.effects.len())
                .unwrap_or(0);
            project
                .scene
                .update_node(&id, move |node| {
                    node.effects.push(effect);
                    Ok(())
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let effect_value = match project
                .scene
                .node(&id)
                .and_then(|node| node.effects.get(index))
            {
                Some(effect) => effect_json(effect)?,
                None => serde_json::Value::Null,
            };
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(id.to_string());
            payload["index"] = json!(index);
            payload["effect"] = effect_value;
            payload["effects"] = json!(project
                .scene
                .node(&id)
                .map(|node| node.effects.len())
                .unwrap_or(0));
            finish(
                output,
                "node.effect.add",
                payload,
                format!("added effect at index {index} to node `{id}`"),
            )
        }
        NodeEffectCommand::Update {
            node,
            index,
            radius,
            color,
            offset,
            blur,
            brightness,
            contrast,
            saturation,
            intensity,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            reject_unsupported_effect_target(&project.scene, &id, "update")?;
            let effect_count = project
                .scene
                .node(&id)
                .map_or(0, |node| node.effects.len());
            let current = project
                .scene
                .node(&id)
                .and_then(|node| node.effects.get(index).copied())
                .ok_or_else(|| {
                    let available = if effect_count == 0 {
                        "node has no effects".to_owned()
                    } else {
                        format!(
                            "node has {effect_count} effect(s); valid indices are 0..={}",
                            effect_count - 1
                        )
                    };
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!(
                            "effect index {index} does not exist on node `{id}` ({available})"
                        ),
                    )
                })?;
            let any_color_adjust = brightness.is_some() || contrast.is_some() || saturation.is_some();
            let updated = match current {
                Effect::Blur { .. } => {
                    if color.is_some()
                        || offset.is_some()
                        || blur.is_some()
                        || any_color_adjust
                        || intensity.is_some()
                    {
                        return Err(effect_update_flag_error(&id, index, &current));
                    }
                    let radius = radius.ok_or_else(|| {
                        effect_update_field_required_error(&id, index, &current)
                    })?;
                    Effect::Blur { radius }
                }
                Effect::Shadow {
                    color: old_color,
                    offset: old_offset,
                    blur: old_blur,
                } => {
                    if radius.is_some() || any_color_adjust || intensity.is_some() {
                        return Err(effect_update_flag_error(&id, index, &current));
                    }
                    if color.is_none() && offset.is_none() && blur.is_none() {
                        return Err(effect_update_field_required_error(&id, index, &current));
                    }
                    let color = match &color {
                        Some(value) => parse_color_arg(value, "shadow color")?,
                        None => old_color,
                    };
                    let offset = match &offset {
                        Some(value) => crate::parse_vec2(value, "shadow offset")?,
                        None => old_offset,
                    };
                    Effect::Shadow {
                        color,
                        offset,
                        blur: blur.unwrap_or(old_blur),
                    }
                }
                Effect::ColorAdjust {
                    brightness: old_brightness,
                    contrast: old_contrast,
                    saturation: old_saturation,
                } => {
                    if radius.is_some()
                        || color.is_some()
                        || offset.is_some()
                        || blur.is_some()
                        || intensity.is_some()
                    {
                        return Err(effect_update_flag_error(&id, index, &current));
                    }
                    if !any_color_adjust {
                        return Err(effect_update_field_required_error(&id, index, &current));
                    }
                    Effect::ColorAdjust {
                        brightness: brightness.unwrap_or(old_brightness),
                        contrast: contrast.unwrap_or(old_contrast),
                        saturation: saturation.unwrap_or(old_saturation),
                    }
                }
                Effect::Glow {
                    color: old_color,
                    radius: old_radius,
                    intensity: old_intensity,
                } => {
                    if offset.is_some() || blur.is_some() || any_color_adjust {
                        return Err(effect_update_flag_error(&id, index, &current));
                    }
                    if color.is_none() && radius.is_none() && intensity.is_none() {
                        return Err(effect_update_field_required_error(&id, index, &current));
                    }
                    let color = match &color {
                        Some(value) => parse_color_arg(value, "glow color")?,
                        None => old_color,
                    };
                    Effect::Glow {
                        color,
                        radius: radius.unwrap_or(old_radius),
                        intensity: intensity.unwrap_or(old_intensity),
                    }
                }
            };
            project
                .scene
                .update_node(&id, move |node| {
                    let length = node.effects.len();
                    if let Some(slot) = node.effects.get_mut(index) {
                        *slot = updated;
                        Ok(())
                    } else {
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let effect_value = match project
                .scene
                .node(&id)
                .and_then(|node| node.effects.get(index))
            {
                Some(effect) => effect_json(effect)?,
                None => serde_json::Value::Null,
            };
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(id.to_string());
            payload["index"] = json!(index);
            payload["effect"] = effect_value;
            finish(
                output,
                "node.effect.update",
                payload,
                format!("updated effect at index {index} on node `{id}`"),
            )
        }
        NodeEffectCommand::Remove {
            node,
            index,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let removed = project
                .scene
                .node(&id)
                .and_then(|node| node.effects.get(index).copied())
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("effect index {index} does not exist on node `{id}`"),
                    )
                })?;
            project
                .scene
                .update_node(&id, move |node| {
                    if index < node.effects.len() {
                        node.effects.remove(index);
                        Ok(())
                    } else {
                        let length = node.effects.len();
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(id.to_string());
            payload["index"] = json!(index);
            payload["removed"] = effect_json(&removed)?;
            payload["effects"] = json!(project
                .scene
                .node(&id)
                .map(|node| node.effects.len())
                .unwrap_or(0));
            finish(
                output,
                "node.effect.remove",
                payload,
                format!("removed effect at index {index} from node `{id}`"),
            )
        }
        NodeEffectCommand::List {
            node,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let node_data = project.scene.node(&id).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                )
            })?;
            let effects = node_data
                .effects
                .iter()
                .map(effect_json)
                .collect::<Result<Vec<_>, _>>()?;
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(id.to_string());
            payload["effects"] = json!(effects);
            payload["count"] = json!(effects.len());
            if output.is_json() {
                output.success("node.effect.list", &payload)
            } else if effects.is_empty() {
                println!("node `{id}` has no effects");
                Ok(())
            } else {
                for (index, effect) in effects.iter().enumerate() {
                    println!(
                        "{index}: {}",
                        serde_json::to_string(effect).unwrap_or_default()
                    );
                }
                Ok(())
            }
        }
    }
}

fn parse_plugin_effect_params(raw: &str) -> Result<Value, ErrorInfo> {
    let value: Value = serde_json::from_str(raw.trim()).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid plugin effect params JSON: {error}"),
        )
    })?;
    if value.is_null() {
        Ok(json!({}))
    } else if value.is_object() {
        Ok(value)
    } else {
        Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "plugin effect params must be a JSON object",
        ))
    }
}

fn validate_plugin_effect_fields(plugin: &str, padding: f32) -> Result<(), ErrorInfo> {
    NodeId::new(plugin).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("invalid plugin id `{plugin}`: {error}"),
        )
    })?;
    if !padding.is_finite() || !(0.0..=1024.0).contains(&padding) {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            format!("plugin effect padding must be finite and within 0..=1024, got {padding}"),
        ));
    }
    Ok(())
}

fn plugin_effects_payload(
    project_file: &std::path::Path,
    project: &ninocut_engine::Project,
    session_id: Option<&str>,
    node: &NodeId,
) -> Result<(Value, Vec<Value>), ErrorInfo> {
    let effects = project
        .scene
        .node(node)
        .map(|node| node.plugin_effects.as_slice())
        .unwrap_or(&[]);
    let effects = effects
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            ErrorInfo::new(
                ErrorCode::Internal,
                format!("serialize plugin effects: {error}"),
            )
        })?;
    let mut payload = project_payload(project_file, session_id);
    payload["node"] = json!(node.to_string());
    payload["plugin_effects"] = json!(effects);
    payload["count"] = json!(effects.len());
    Ok((payload, effects))
}

fn dispatch_plugin_effect(
    command: NodePluginEffectCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        NodePluginEffectCommand::Add {
            node,
            plugin,
            params,
            enabled,
            padding,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            let params = match params.as_deref() {
                Some(raw) => parse_plugin_effect_params(raw)?,
                None => json!({}),
            };
            let padding = padding.unwrap_or(0.0);
            validate_plugin_effect_fields(&plugin, padding)?;
            let effect = PluginEffect {
                plugin,
                params,
                enabled: enabled.unwrap_or(true),
                padding,
            };
            let index = project
                .scene
                .node(&id)
                .map(|node| node.plugin_effects.len())
                .unwrap_or(0);
            project
                .scene
                .update_node(&id, move |node| {
                    node.plugin_effects.push(effect);
                    Ok(())
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let (mut payload, effects) =
                plugin_effects_payload(&project_file, &project, session_id, &id)?;
            payload["index"] = json!(index);
            payload["plugin_effect"] = effects.get(index).cloned().unwrap_or(Value::Null);
            finish(
                output,
                "node.plugin-effect.add",
                payload,
                format!("added plugin effect at index {index} to node `{id}`"),
            )
        }
        NodePluginEffectCommand::Update {
            node,
            index,
            plugin,
            params,
            enabled,
            padding,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if plugin.is_none()
                && params.is_none()
                && enabled.is_none()
                && padding.is_none()
            {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "plugin effect update requires at least one field",
                ));
            }
            let current = project
                .scene
                .node(&id)
                .and_then(|node| node.plugin_effects.get(index).cloned())
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("plugin effect index {index} does not exist on node `{id}`"),
                    )
                })?;
            let mut updated = current;
            if let Some(plugin) = plugin {
                updated.plugin = plugin;
            }
            if let Some(raw) = params.as_deref() {
                updated.params = parse_plugin_effect_params(raw)?;
            }
            if let Some(enabled) = enabled {
                updated.enabled = enabled;
            }
            if let Some(padding) = padding {
                updated.padding = padding;
            }
            validate_plugin_effect_fields(&updated.plugin, updated.padding)?;
            project
                .scene
                .update_node(&id, move |node| {
                    if let Some(slot) = node.plugin_effects.get_mut(index) {
                        *slot = updated;
                        Ok(())
                    } else {
                        let length = node.plugin_effects.len();
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let (mut payload, effects) =
                plugin_effects_payload(&project_file, &project, session_id, &id)?;
            payload["index"] = json!(index);
            payload["plugin_effect"] = effects.get(index).cloned().unwrap_or(Value::Null);
            finish(
                output,
                "node.plugin-effect.update",
                payload,
                format!("updated plugin effect at index {index} on node `{id}`"),
            )
        }
        NodePluginEffectCommand::Remove {
            node,
            index,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            let removed = project
                .scene
                .node(&id)
                .and_then(|node| node.plugin_effects.get(index).cloned())
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("plugin effect index {index} does not exist on node `{id}`"),
                    )
                })?;
            project
                .scene
                .update_node(&id, move |node| {
                    if index < node.plugin_effects.len() {
                        node.plugin_effects.remove(index);
                        Ok(())
                    } else {
                        let length = node.plugin_effects.len();
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let (mut payload, _) =
                plugin_effects_payload(&project_file, &project, session_id, &id)?;
            payload["index"] = json!(index);
            payload["plugin_effect"] = serde_json::to_value(&removed).map_err(|error| {
                ErrorInfo::new(
                    ErrorCode::Internal,
                    format!("serialize plugin effect: {error}"),
                )
            })?;
            finish(
                output,
                "node.plugin-effect.remove",
                payload,
                format!("removed plugin effect at index {index} from node `{id}`"),
            )
        }
        NodePluginEffectCommand::List {
            node,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let id = parse_node_id(&node)?;
            if project.scene.node(&id).is_none() {
                return Err(ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{id}` does not exist"),
                ));
            }
            let (payload, effects) =
                plugin_effects_payload(&project_file, &project, session_id, &id)?;
            if output.is_json() {
                output.success("node.plugin-effect.list", &payload)
            } else if effects.is_empty() {
                println!("node `{id}` has no plugin effects");
                Ok(())
            } else {
                for (index, effect) in effects.iter().enumerate() {
                    println!(
                        "{index}: plugin={} enabled={} padding={} params={}",
                        effect["plugin"].as_str().unwrap_or("?"),
                        effect["enabled"],
                        effect["padding"],
                        serde_json::to_string(&effect["params"]).unwrap_or_default()
                    );
                }
                Ok(())
            }
        }
    }
}

fn dispatch_mask(
    command: NodeMaskCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        NodeMaskCommand::Add {
            node,
            id,
            name,
            enabled,
            shape,
            shape_json,
            x,
            y,
            width,
            height,
            corner_radius,
            center,
            radii,
            points,
            position,
            rotation,
            scale,
            anchor,
            feather,
            invert,
            opacity,
            mode,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            let node_data = project.scene.node(&node_id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                )
            })?;
            let mask_id = parse_mask_id(&id)?;
            if node_data.masks.iter().any(|mask| mask.id == mask_id) {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidState,
                    format!("mask `{mask_id}` already exists on node `{node_id}`"),
                ));
            }
            let shape = resolve_mask_shape(
                shape.as_deref(),
                None,
                shape_json.as_deref(),
                x,
                y,
                width,
                height,
                corner_radius,
                center.as_deref(),
                radii.as_deref(),
                points.as_deref(),
            )?
            .ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "mask add requires --shape or --shape-json",
                )
            })?;
            let mut mask = Mask::new(mask_id.clone(), shape);
            if let Some(value) = name {
                mask.name = value;
            }
            mask.enabled = enabled.unwrap_or(true);
            apply_transform_fields(
                &mut mask.transform,
                position.as_deref(),
                rotation.as_deref(),
                scale.as_deref(),
                anchor.as_deref(),
            )?;
            if let Some(value) = feather {
                mask.feather = value;
            }
            mask.invert = invert.unwrap_or(false);
            mask.opacity = opacity.unwrap_or(1.0);
            if let Some(value) = &mode {
                mask.mode = parse_mask_mode(value)?;
            }
            let push_mask = mask.clone();
            project
                .scene
                .update_node(&node_id, move |target| {
                    target.masks.push(push_mask);
                    Ok(())
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let saved = project
                .scene
                .node(&node_id)
                .and_then(|target| target.masks.iter().find(|item| item.id == mask_id))
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize mask: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let count = project
                .scene
                .node(&node_id)
                .map(|target| target.masks.len())
                .unwrap_or(0);
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(mask_id.to_string());
            payload["mask"] = saved;
            payload["masks"] = json!(count);
            finish(
                output,
                "node.mask.add",
                payload,
                format!("added mask `{mask_id}` to node `{node_id}`"),
            )
        }
        NodeMaskCommand::Update {
            node,
            id,
            name,
            enabled,
            shape,
            shape_json,
            x,
            y,
            width,
            height,
            corner_radius,
            center,
            radii,
            points,
            position,
            rotation,
            scale,
            anchor,
            feather,
            invert,
            opacity,
            mode,
            project: project_arg,
        } => {
            let has_change = name.is_some()
                || enabled.is_some()
                || shape.is_some()
                || shape_json.is_some()
                || x.is_some()
                || y.is_some()
                || width.is_some()
                || height.is_some()
                || corner_radius.is_some()
                || center.is_some()
                || radii.is_some()
                || points.is_some()
                || position.is_some()
                || rotation.is_some()
                || scale.is_some()
                || anchor.is_some()
                || feather.is_some()
                || invert.is_some()
                || opacity.is_some()
                || mode.is_some();
            if !has_change {
                return Err(ErrorInfo::new(
                    ErrorCode::InvalidArgument,
                    "mask update requires at least one field flag",
                ));
            }
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            let node_data = project.scene.node(&node_id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                )
            })?;
            let mask_id = parse_mask_id(&id)?;
            let index = node_data
                .masks
                .iter()
                .position(|mask| mask.id == mask_id)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("node `{node_id}` has no mask `{mask_id}`"),
                    )
                })?;
            let mut mask = node_data.masks[index].clone();
            if let Some(new_shape) = resolve_mask_shape(
                shape.as_deref(),
                Some(&mask.shape),
                shape_json.as_deref(),
                x,
                y,
                width,
                height,
                corner_radius,
                center.as_deref(),
                radii.as_deref(),
                points.as_deref(),
            )? {
                mask.shape = new_shape;
            }
            if let Some(value) = name {
                mask.name = value;
            }
            if let Some(value) = enabled {
                mask.enabled = value;
            }
            apply_transform_fields(
                &mut mask.transform,
                position.as_deref(),
                rotation.as_deref(),
                scale.as_deref(),
                anchor.as_deref(),
            )?;
            if let Some(value) = feather {
                mask.feather = value;
            }
            if let Some(value) = invert {
                mask.invert = value;
            }
            if let Some(value) = opacity {
                mask.opacity = value;
            }
            if let Some(value) = &mode {
                mask.mode = parse_mask_mode(value)?;
            }
            let replacement = mask.clone();
            project
                .scene
                .update_node(&node_id, move |target| {
                    let length = target.masks.len();
                    if let Some(slot) = target.masks.get_mut(index) {
                        *slot = replacement;
                        Ok(())
                    } else {
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let saved = project
                .scene
                .node(&node_id)
                .and_then(|target| target.masks.get(index))
                .map(serde_json::to_value)
                .transpose()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize mask: {error}"))
                })?
                .unwrap_or(serde_json::Value::Null);
            let count = project
                .scene
                .node(&node_id)
                .map(|target| target.masks.len())
                .unwrap_or(0);
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(mask_id.to_string());
            payload["mask"] = saved;
            payload["masks"] = json!(count);
            finish(
                output,
                "node.mask.update",
                payload,
                format!("updated mask `{mask_id}` on node `{node_id}`"),
            )
        }
        NodeMaskCommand::Remove {
            node,
            id,
            project: project_arg,
        } => {
            let (project_file, mut project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            let node_data = project.scene.node(&node_id).cloned().ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                )
            })?;
            let mask_id = parse_mask_id(&id)?;
            let index = node_data
                .masks
                .iter()
                .position(|mask| mask.id == mask_id)
                .ok_or_else(|| {
                    ErrorInfo::new(
                        ErrorCode::NotFound,
                        format!("node `{node_id}` has no mask `{mask_id}`"),
                    )
                })?;
            let removed = node_data.masks[index].clone();
            project
                .scene
                .update_node(&node_id, move |target| {
                    let length = target.masks.len();
                    if index < target.masks.len() {
                        target.masks.remove(index);
                        Ok(())
                    } else {
                        Err(ninocut_scene::SceneError::InvalidIndex { index, length })
                    }
                })
                .map_err(scene_error)?;
            save_project(&project_file, &project, session_id)?;
            let count = project
                .scene
                .node(&node_id)
                .map(|target| target.masks.len())
                .unwrap_or(0);
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["id"] = json!(mask_id.to_string());
            payload["removed"] = serde_json::to_value(&removed).map_err(|error| {
                ErrorInfo::new(ErrorCode::Internal, format!("serialize mask: {error}"))
            })?;
            payload["masks"] = json!(count);
            finish(
                output,
                "node.mask.remove",
                payload,
                format!("removed mask `{mask_id}` from node `{node_id}`"),
            )
        }
        NodeMaskCommand::List {
            node,
            project: project_arg,
        } => {
            let (project_file, project) = load_project(project_arg.project, session_id)?;
            let node_id = parse_node_id(&node)?;
            let node_data = project.scene.node(&node_id).ok_or_else(|| {
                ErrorInfo::new(
                    ErrorCode::NotFound,
                    format!("scene node `{node_id}` does not exist"),
                )
            })?;
            let masks = node_data
                .masks
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| {
                    ErrorInfo::new(ErrorCode::Internal, format!("serialize masks: {error}"))
                })?;
            let count = masks.len();
            let mut payload = project_payload(&project_file, session_id);
            payload["node"] = json!(node_id.to_string());
            payload["masks"] = json!(masks);
            payload["count"] = json!(count);
            if output.is_json() {
                output.success("node.mask.list", &payload)
            } else if masks.is_empty() {
                println!("node `{node_id}` has no masks");
                Ok(())
            } else {
                for mask in &masks {
                    println!(
                        "{} shape={} mode={} enabled={}",
                        mask["id"].as_str().unwrap_or("?"),
                        mask["shape"]["type"].as_str().unwrap_or("?"),
                        mask["mode"].as_str().unwrap_or("?"),
                        mask["enabled"]
                    );
                }
                Ok(())
            }
        }
    }
}

/// Legacy `project add-node` implementation delegated to the shared path.
pub fn legacy_add_node(
    kind: String,
    id: String,
    position: String,
    size: String,
    fill: String,
    text: Option<String>,
    project: Option<std::path::PathBuf>,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let (project_file, mut project) = load_project(project, session_id)?;
    let node_id = parse_node_id(&id)?;
    let position = crate::parse_vec2(&position, "position")?;
    let size = crate::parse_vec2(&size, "size")?;
    if size.x <= 0.0 || size.y <= 0.0 {
        return Err(ErrorInfo::new(
            ErrorCode::InvalidArgument,
            "size must be positive",
        ));
    }
    let color = crate::parse_color(&fill)?;
    let node_kind = match kind.as_str() {
        "rect" => NodeKind::rect(size),
        "ellipse" => NodeKind::ellipse(Vec2::new(size.x * 0.5, size.y * 0.5)),
        "text" => NodeKind::text(text.ok_or_else(|| {
            ErrorInfo::new(ErrorCode::InvalidArgument, "text nodes require --text")
        })?),
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("unknown node kind `{other}`; use rect, ellipse, or text"),
            ));
        }
    };
    let mut node = Node::new(node_id.clone(), node_kind);
    node.transform.position = ninocut_core::Vec3::new(position.x, position.y, 0.0);
    if matches!(node.kind, NodeKind::Rect { .. } | NodeKind::Ellipse { .. }) {
        node.material.fill = Some(color);
    }
    project.scene.add_node(node).map_err(|error| {
        ErrorInfo::new(ErrorCode::InvalidState, format!("add node: {error}"))
    })?;
    save_project(&project_file, &project, session_id)?;
    let mut payload = project_payload(&project_file, session_id);
    payload["node"] = json!(node_id.to_string());
    payload["kind"] = json!(node_id.as_str());
    payload["nodes"] = json!(project.scene.node_count());
    if output.is_json() {
        output.success("project.add-node", &payload)
    } else {
        println!(
            "added {} node `{}` ({} node(s) total)",
            node_id,
            kind,
            project.scene.node_count()
        );
        Ok(())
    }
}
