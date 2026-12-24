//! M37 atomic project patches: strict ninocut.patch/v1 validation, in-memory
//! sequential apply, deterministic conflict detection, dry-run diff reporting,
//! optional revision checks, and atomic save through the session watcher.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ninocut_core::{ErrorCode, ErrorInfo, NodeId};
use ninocut_engine::Project;
use ninocut_scene::{Node, NodeKind, Scene};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::cli::ProjectPatchCommand;
use crate::editor::common::{
    engine_error, parse_asset_id, parse_color_arg, parse_node_id, parse_precomp_id, project_payload,
    read_project_json_bytes, read_project_json_string, read_session_text_file, scene_error,
    ProjectArg, MAX_PROJECT_JSON_BYTES,
};
use crate::editor::node::{apply_node_edits, parse_kind, placeholder_kind};
use crate::editor::precomp::validate_precomp_source;
use crate::editor::template::{self, TemplateLocks};
use crate::editor_cli::NodeEditArgs;
use crate::output::Output;

/// Input document schema for atomic project patches.
pub(crate) const PATCH_SCHEMA: &str = "ninocut.patch/v1";
/// Output payload schema for project patch results.
pub(crate) const PATCH_RESULT_SCHEMA: &str = "ninocut.patch.result/v1";
const MAX_PATCH_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PATCH_OPERATIONS: usize = 1000;

const SUPPORTED_OPERATIONS: &[&str] = &[
    "node.update",
    "node.create",
    "node.delete",
    "node.reparent",
];

const SUPPORTED_SET_FIELDS: &[&str] = &[
    "name",
    "visible",
    "opacity",
    "blend_mode",
    "position",
    "rotation",
    "scale",
    "anchor",
    "anchor_mode",
    "adjustment",
    "tags",
    "track_matte",
    "fill",
    "stroke_color",
    "stroke_width",
    "size",
    "corner_radius",
    "corner_top_left",
    "corner_top_right",
    "corner_bottom_right",
    "corner_bottom_left",
    "asset",
    "fit",
    "source_in",
    "source_out",
    "speed",
    "volume",
    "looped",
    "content",
    "font_family",
    "font_size",
    "font_weight",
    "font_style",
    "text_color",
    "line_height",
    "letter_spacing",
    "text_align",
    "max_width",
    "box_size",
    "markup",
    "commands",
    "closed",
    "fill_rule",
    "precomp",
    "time_offset",
    "time_scale",
];

struct PatchSet {
    edit: NodeEditArgs,
    fields: Vec<String>,
}

enum PatchOperation {
    NodeUpdate { id: NodeId, set: PatchSet },
    NodeCreate {
        id: NodeId,
        kind: &'static str,
        parent: Option<NodeId>,
        set: PatchSet,
    },
    NodeDelete { id: NodeId },
    NodeReparent {
        id: NodeId,
        parent: Option<NodeId>,
        index: Option<usize>,
    },
}

impl PatchOperation {
    fn name(&self) -> &'static str {
        match self {
            Self::NodeUpdate { .. } => "node.update",
            Self::NodeCreate { .. } => "node.create",
            Self::NodeDelete { .. } => "node.delete",
            Self::NodeReparent { .. } => "node.reparent",
        }
    }
}

struct PatchContext<'a> {
    project: &'a mut Project,
    locks: Option<&'a TemplateLocks>,
    touched: BTreeMap<(String, String), usize>,
    deleted: BTreeMap<String, usize>,
    created: BTreeMap<String, usize>,
    changes: Vec<Value>,
    changed_nodes: Vec<String>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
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

fn patch_error(path: &str, message: impl Into<String>) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidArgument,
        format!("invalid patch field `{path}`: {}", message.into()),
    )
}

fn op_typed_error(
    code: ErrorCode,
    index: usize,
    path: &str,
    message: impl Into<String>,
) -> ErrorInfo {
    let full = if path.is_empty() {
        format!("operations[{index}]")
    } else {
        format!("operations[{index}].{path}")
    };
    ErrorInfo::new(
        code,
        format!(
            "patch operation {index} field `{full}`: {}",
            message.into()
        ),
    )
}

fn op_error(index: usize, path: &str, message: impl Into<String>) -> ErrorInfo {
    op_typed_error(ErrorCode::InvalidArgument, index, path, message)
}

fn wrap_op_error(index: usize, op: &str, error: ErrorInfo) -> ErrorInfo {
    ErrorInfo::new(
        error.code,
        format!("patch operation {index} ({op}): {}", error.message),
    )
}

fn conflict_error(
    index: usize,
    node: &NodeId,
    field: &str,
    message: String,
    previous: Option<usize>,
) -> ErrorInfo {
    let mut error = ErrorInfo::new(
        ErrorCode::InvalidState,
        format!("patch conflict at operation {index}: {message}"),
    )
    .with_context("kind", "conflict")
    .with_context("operation", index.to_string())
    .with_context("node", node.to_string())
    .with_context("field", field);
    if let Some(previous) = previous {
        error = error.with_context("previous_operation", previous.to_string());
    }
    error
}

fn stale_revision_error(expected: &str, actual: &str, message: &str) -> ErrorInfo {
    ErrorInfo::new(
        ErrorCode::InvalidState,
        format!("stale_revision: {message}: expected {expected}, actual {actual}"),
    )
    .with_context("kind", "stale_revision")
    .with_context("expected", expected)
    .with_context("actual", actual)
}

fn set_type_error(index: usize, path: &str, expected: &str, value: &Value) -> ErrorInfo {
    op_error(
        index,
        path,
        format!("must be {expected}, got {}", json_type_name(value)),
    )
}

fn set_string(index: usize, path: &str, value: &Value) -> Result<String, ErrorInfo> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| set_type_error(index, path, "a string", value))
}

fn set_bool(index: usize, path: &str, value: &Value) -> Result<bool, ErrorInfo> {
    value
        .as_bool()
        .ok_or_else(|| set_type_error(index, path, "a boolean", value))
}

fn set_finite_f32(index: usize, path: &str, value: &Value) -> Result<f32, ErrorInfo> {
    let number = value
        .as_f64()
        .ok_or_else(|| set_type_error(index, path, "a finite number", value))?;
    if !number.is_finite() {
        return Err(op_error(index, path, "must be a finite number"));
    }
    let finite = number as f32;
    if !finite.is_finite() {
        return Err(op_error(index, path, "must be a finite 32-bit number"));
    }
    Ok(finite)
}

fn vec2_text(
    index: usize,
    path: &str,
    value: &Value,
    non_negative: bool,
    label: &str,
) -> Result<String, ErrorInfo> {
    match value {
        Value::String(text) => {
            let parsed = crate::parse_vec2(text, label)
                .map_err(|error| op_error(index, path, error.message))?;
            if non_negative && (parsed.x < 0.0 || parsed.y < 0.0) {
                return Err(op_error(index, path, format!("{label} must be non-negative")));
            }
            Ok(text.clone())
        }
        Value::Array(items) if items.len() == 2 => {
            let mut numbers = [0.0f32; 2];
            for (slot, item) in items.iter().enumerate() {
                numbers[slot] = set_finite_f32(index, path, item)?;
            }
            if non_negative && (numbers[0] < 0.0 || numbers[1] < 0.0) {
                return Err(op_error(index, path, format!("{label} must be non-negative")));
            }
            Ok(format!("{},{}", numbers[0], numbers[1]))
        }
        _ => Err(set_type_error(
            index,
            path,
            "a \"x,y\" string or [x, y] number array",
            value,
        )),
    }
}

fn vec3_text(index: usize, path: &str, value: &Value, label: &str) -> Result<String, ErrorInfo> {
    match value {
        Value::String(text) => {
            crate::parse_vec3(text).map_err(|error| op_error(index, path, error.message))?;
            Ok(text.clone())
        }
        Value::Array(items) if items.len() == 2 || items.len() == 3 => {
            let mut numbers = [0.0f32; 3];
            for (slot, item) in items.iter().enumerate() {
                numbers[slot] = set_finite_f32(index, path, item)?;
            }
            let text = if items.len() == 2 {
                format!("{},{}", numbers[0], numbers[1])
            } else {
                format!("{},{},{}", numbers[0], numbers[1], numbers[2])
            };
            crate::parse_vec3(&text).map_err(|error| op_error(index, path, error.message))?;
            Ok(text)
        }
        _ => Err(set_type_error(
            index,
            path,
            &format!("a \"x,y[,z]\" string or [x, y(, z)] number array for {label}"),
            value,
        )),
    }
}

fn time_text(index: usize, path: &str, value: &Value) -> Result<String, ErrorInfo> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        _ => Err(set_type_error(
            index,
            path,
            "a rational/decimal time string or number",
            value,
        )),
    }
}

fn box_size_text(index: usize, path: &str, value: &Value) -> Result<String, ErrorInfo> {
    match value {
        Value::String(text) => {
            if text.trim().eq_ignore_ascii_case("auto") {
                return Ok(text.clone());
            }
            vec2_text(index, path, value, true, "box size")
        }
        Value::Array(_) => vec2_text(index, path, value, true, "box size"),
        _ => Err(set_type_error(
            index,
            path,
            "\"auto\", a \"w,h\" string, or [w, h] number array",
            value,
        )),
    }
}

fn parse_patch_set(
    op_index: usize,
    value: &Value,
    require_non_empty: bool,
) -> Result<PatchSet, ErrorInfo> {
    let Some(object) = value.as_object() else {
        return Err(op_error(
            op_index,
            "set",
            format!("must be a JSON object, got {}", json_type_name(value)),
        ));
    };
    if require_non_empty && object.is_empty() {
        return Err(op_error(op_index, "set", "must contain at least one property"));
    }
    let mut fields: Vec<String> = object.keys().cloned().collect();
    fields.sort();
    for field in &fields {
        if !SUPPORTED_SET_FIELDS.contains(&field.as_str()) {
            return Err(op_error(
                op_index,
                &format!("set.{field}"),
                format!("unknown node set field `{field}`"),
            ));
        }
    }
    let mut edit = NodeEditArgs::default();
    for field in &fields {
        let path = format!("set.{field}");
        let field_value = &object[field.as_str()];
        match field.as_str() {
            "name" => edit.name = Some(set_string(op_index, &path, field_value)?),
            "visible" => edit.visible = Some(set_bool(op_index, &path, field_value)?),
            "opacity" => {
                let opacity = set_finite_f32(op_index, &path, field_value)?;
                if !(0.0..=1.0).contains(&opacity) {
                    return Err(op_error(op_index, &path, "must be within 0..=1"));
                }
                edit.opacity = Some(opacity);
            }
            "blend_mode" => edit.blend_mode = Some(set_string(op_index, &path, field_value)?),
            "position" | "rotation" | "scale" => {
                let text = vec3_text(op_index, &path, field_value, field)?;
                match field.as_str() {
                    "position" => edit.position = Some(text),
                    "rotation" => edit.rotation = Some(text),
                    _ => edit.scale = Some(text),
                }
            }
            "anchor" => {
                edit.anchor = Some(vec2_text(op_index, &path, field_value, false, "anchor")?);
            }
            "anchor_mode" => edit.anchor_mode = Some(set_string(op_index, &path, field_value)?),
            "adjustment" => edit.adjustment = Some(set_bool(op_index, &path, field_value)?),
            "tags" => {
                let Some(items) = field_value.as_array() else {
                    return Err(set_type_error(
                        op_index,
                        &path,
                        "an array of tag strings",
                        field_value,
                    ));
                };
                let mut tags = Vec::with_capacity(items.len());
                for (tag_index, item) in items.iter().enumerate() {
                    let Some(tag) = item.as_str() else {
                        return Err(op_error(
                            op_index,
                            &format!("{path}[{tag_index}]"),
                            format!("must be a string, got {}", json_type_name(item)),
                        ));
                    };
                    tags.push(tag.to_owned());
                }
                if tags.is_empty() {
                    edit.clear_tags = true;
                } else {
                    edit.tags = tags;
                }
            }
            "track_matte" => {
                if field_value.is_null() {
                    edit.clear_track_matte = true;
                } else {
                    edit.track_matte = Some(set_string(op_index, &path, field_value)?);
                }
            }
            "fill" => {
                if field_value.is_null() {
                    edit.clear_fill = true;
                } else {
                    let text = set_string(op_index, &path, field_value)?;
                    parse_color_arg(&text, "fill")
                        .map_err(|error| op_error(op_index, &path, error.message))?;
                    edit.fill = Some(text);
                }
            }
            "stroke_color" => {
                let text = set_string(op_index, &path, field_value)?;
                parse_color_arg(&text, "stroke color")
                    .map_err(|error| op_error(op_index, &path, error.message))?;
                edit.stroke_color = Some(text);
            }
            "stroke_width" => {
                let width = set_finite_f32(op_index, &path, field_value)?;
                if width < 0.0 {
                    return Err(op_error(op_index, &path, "must be non-negative"));
                }
                edit.stroke_width = Some(width);
            }
            "size" => {
                edit.size = Some(vec2_text(op_index, &path, field_value, true, "size")?);
            }
            "corner_radius" | "corner_top_left" | "corner_top_right"
            | "corner_bottom_right" | "corner_bottom_left" => {
                let radius = set_finite_f32(op_index, &path, field_value)?;
                if radius < 0.0 {
                    return Err(op_error(op_index, &path, "must be non-negative"));
                }
                match field.as_str() {
                    "corner_radius" => edit.corner_radius = Some(radius),
                    "corner_top_left" => edit.corner_top_left = Some(radius),
                    "corner_top_right" => edit.corner_top_right = Some(radius),
                    "corner_bottom_right" => edit.corner_bottom_right = Some(radius),
                    _ => edit.corner_bottom_left = Some(radius),
                }
            }
            "asset" => {
                let text = set_string(op_index, &path, field_value)?;
                parse_asset_id(&text).map_err(|error| op_error(op_index, &path, error.message))?;
                edit.asset = Some(text);
            }
            "fit" => edit.fit = Some(set_string(op_index, &path, field_value)?),
            "source_in" => edit.source_in = Some(time_text(op_index, &path, field_value)?),
            "source_out" => {
                if field_value.is_null() {
                    edit.clear_source_out = true;
                } else {
                    edit.source_out = Some(time_text(op_index, &path, field_value)?);
                }
            }
            "speed" => {
                let speed = set_finite_f32(op_index, &path, field_value)?;
                if speed <= 0.0 {
                    return Err(op_error(op_index, &path, "must be greater than 0"));
                }
                edit.speed = Some(speed);
            }
            "volume" => {
                let volume = set_finite_f32(op_index, &path, field_value)?;
                if volume < 0.0 {
                    return Err(op_error(op_index, &path, "must be non-negative"));
                }
                edit.volume = Some(volume);
            }
            "looped" => edit.looped = Some(set_bool(op_index, &path, field_value)?),
            "content" => edit.content = Some(set_string(op_index, &path, field_value)?),
            "font_family" => edit.font_family = Some(set_string(op_index, &path, field_value)?),
            "font_size" => {
                let size = set_finite_f32(op_index, &path, field_value)?;
                if size <= 0.0 {
                    return Err(op_error(op_index, &path, "must be greater than 0"));
                }
                edit.font_size = Some(size);
            }
            "font_weight" => {
                let weight = field_value
                    .as_u64()
                    .and_then(|value| u16::try_from(value).ok())
                    .filter(|value| (1..=1000).contains(value))
                    .ok_or_else(|| {
                        op_error(op_index, &path, "must be an integer within 1..=1000")
                    })?;
                edit.font_weight = Some(weight);
            }
            "font_style" => edit.font_style = Some(set_string(op_index, &path, field_value)?),
            "text_color" => {
                let text = set_string(op_index, &path, field_value)?;
                parse_color_arg(&text, "text color")
                    .map_err(|error| op_error(op_index, &path, error.message))?;
                edit.text_color = Some(text);
            }
            "line_height" => {
                let height = set_finite_f32(op_index, &path, field_value)?;
                if height <= 0.0 {
                    return Err(op_error(op_index, &path, "must be greater than 0"));
                }
                edit.line_height = Some(height);
            }
            "letter_spacing" => {
                edit.letter_spacing = Some(set_finite_f32(op_index, &path, field_value)?);
            }
            "text_align" => edit.text_align = Some(set_string(op_index, &path, field_value)?),
            "max_width" => {
                if field_value.is_null() {
                    edit.clear_max_width = true;
                } else {
                    let width = set_finite_f32(op_index, &path, field_value)?;
                    if width <= 0.0 {
                        return Err(op_error(op_index, &path, "must be greater than 0"));
                    }
                    edit.max_width = Some(width);
                }
            }
            "box_size" => {
                if field_value.is_null() {
                    edit.clear_box = true;
                } else {
                    edit.box_size = Some(box_size_text(op_index, &path, field_value)?);
                }
            }
            "markup" => edit.markup = Some(set_string(op_index, &path, field_value)?),
            "commands" => match field_value {
                Value::String(text) => edit.commands = Some(text.clone()),
                Value::Array(_) => {
                    let raw = serde_json::to_string(field_value).map_err(|error| {
                        ErrorInfo::new(
                            ErrorCode::Internal,
                            format!("serialize patch path commands: {error}"),
                        )
                    })?;
                    edit.commands = Some(raw);
                }
                _ => {
                    return Err(set_type_error(
                        op_index,
                        &path,
                        "a JSON command array or JSON command string",
                        field_value,
                    ));
                }
            },
            "closed" => edit.closed = Some(set_bool(op_index, &path, field_value)?),
            "fill_rule" => edit.fill_rule = Some(set_string(op_index, &path, field_value)?),
            "precomp" => {
                let text = set_string(op_index, &path, field_value)?;
                parse_precomp_id(&text)
                    .map_err(|error| op_error(op_index, &path, error.message))?;
                edit.precomp = Some(text);
            }
            "time_offset" => edit.time_offset = Some(time_text(op_index, &path, field_value)?),
            "time_scale" => edit.time_scale = Some(time_text(op_index, &path, field_value)?),
            other => {
                return Err(op_error(
                    op_index,
                    &format!("set.{other}"),
                    format!("unknown node set field `{other}`"),
                ));
            }
        }
    }
    Ok(PatchSet { edit, fields })
}

fn parse_required_id(
    op_index: usize,
    object: &Map<String, Value>,
    field: &str,
) -> Result<NodeId, ErrorInfo> {
    let value = object
        .get(field)
        .ok_or_else(|| op_error(op_index, field, "missing required string field"))?;
    let Some(text) = value.as_str() else {
        return Err(set_type_error(
            op_index,
            field,
            "a node id string",
            value,
        ));
    };
    parse_node_id(text).map_err(|error| op_error(op_index, field, error.message))
}

fn parse_parent_field(
    op_index: usize,
    object: &Map<String, Value>,
    required: bool,
) -> Result<Option<NodeId>, ErrorInfo> {
    let Some(value) = object.get("parent") else {
        if required {
            return Err(op_error(
                op_index,
                "parent",
                "missing required field; use null to move to root",
            ));
        }
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(text) = value.as_str() else {
        return Err(set_type_error(
            op_index,
            "parent",
            "a node id string or null",
            value,
        ));
    };
    parse_node_id(text)
        .map(Some)
        .map_err(|error| op_error(op_index, "parent", error.message))
}

fn parse_operation(index: usize, value: &Value) -> Result<PatchOperation, ErrorInfo> {
    let Some(object) = value.as_object() else {
        return Err(op_error(
            index,
            "",
            format!("must be a JSON object, got {}", json_type_name(value)),
        ));
    };
    let op_value = object
        .get("op")
        .ok_or_else(|| op_error(index, "op", "missing required string field"))?;
    let Some(op) = op_value.as_str() else {
        return Err(set_type_error(index, "op", "a string", op_value));
    };
    let allowed: &[&str] = match op {
        "node.update" => &["op", "id", "set"],
        "node.create" => &["op", "id", "kind", "parent", "set"],
        "node.delete" => &["op", "id"],
        "node.reparent" => &["op", "id", "parent", "index"],
        other => {
            return Err(op_error(
                index,
                "op",
                format!(
                    "unsupported patch operation `{other}`; supported operations are node.update, node.create, node.delete, and node.reparent"
                ),
            ));
        }
    };
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(op_error(index, key, format!("unknown field `{key}`")));
        }
    }
    let id = parse_required_id(index, object, "id")?;
    match op {
        "node.update" => {
            let value = object
                .get("set")
                .ok_or_else(|| op_error(index, "set", "missing required object field"))?;
            let set = parse_patch_set(index, value, true)?;
            Ok(PatchOperation::NodeUpdate { id, set })
        }
        "node.create" => {
            let kind_value = object
                .get("kind")
                .ok_or_else(|| op_error(index, "kind", "missing required string field"))?;
            let Some(kind_text) = kind_value.as_str() else {
                return Err(set_type_error(index, "kind", "a node kind string", kind_value));
            };
            let kind =
                parse_kind(kind_text).map_err(|error| op_error(index, "kind", error.message))?;
            let parent = parse_parent_field(index, object, false)?;
            let set = match object.get("set") {
                Some(value) => parse_patch_set(index, value, false)?,
                None => PatchSet {
                    edit: NodeEditArgs::default(),
                    fields: Vec::new(),
                },
            };
            Ok(PatchOperation::NodeCreate {
                id,
                kind,
                parent,
                set,
            })
        }
        "node.delete" => Ok(PatchOperation::NodeDelete { id }),
        "node.reparent" => {
            let parent = parse_parent_field(index, object, true)?;
            let index_value = match object.get("index") {
                None => None,
                Some(Value::Number(number)) => {
                    let Some(raw) = number.as_u64() else {
                        return Err(op_error(
                            index,
                            "index",
                            "must be a non-negative integer",
                        ));
                    };
                    let Some(parsed) = usize::try_from(raw).ok() else {
                        return Err(op_error(index, "index", "is out of range"));
                    };
                    Some(parsed)
                }
                Some(other) => {
                    return Err(set_type_error(
                        index,
                        "index",
                        "a non-negative integer",
                        other,
                    ));
                }
            };
            Ok(PatchOperation::NodeReparent {
                id,
                parent,
                index: index_value,
            })
        }
        _ => Err(ErrorInfo::new(
            ErrorCode::Internal,
            "patch operation validated above",
        )),
    }
}

fn parse_patch_document(raw: &str) -> Result<Vec<PatchOperation>, ErrorInfo> {
    let value: Value = serde_json::from_str(raw).map_err(|error| {
        ErrorInfo::new(ErrorCode::InvalidArgument, format!("invalid patch JSON: {error}"))
    })?;
    let root = match value {
        Value::Object(root) => root,
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("patch must be a JSON object, got {}", json_type_name(&other)),
            ));
        }
    };
    for key in root.keys() {
        if key != "schema" && key != "operations" {
            return Err(patch_error(
                key,
                format!("unknown patch field `{key}`"),
            ));
        }
    }
    let schema = root
        .get("schema")
        .ok_or_else(|| patch_error("schema", "missing required string field"))?;
    let Some(schema_text) = schema.as_str() else {
        return Err(patch_error(
            "schema",
            format!("must be a string, got {}", json_type_name(schema)),
        ));
    };
    if schema_text != PATCH_SCHEMA {
        return Err(patch_error(
            "schema",
            format!("unsupported patch schema `{schema_text}`; expected `{PATCH_SCHEMA}`"),
        ));
    }
    let operations = root
        .get("operations")
        .ok_or_else(|| patch_error("operations", "missing required array field"))?;
    let Some(array) = operations.as_array() else {
        return Err(patch_error(
            "operations",
            format!("must be an array, got {}", json_type_name(operations)),
        ));
    };
    if array.len() > MAX_PATCH_OPERATIONS {
        return Err(patch_error(
            "operations",
            format!(
                "contains {} operations; the maximum is {MAX_PATCH_OPERATIONS}",
                array.len()
            ),
        ));
    }
    let mut parsed = Vec::with_capacity(array.len());
    for (index, item) in array.iter().enumerate() {
        parsed.push(parse_operation(index, item)?);
    }
    Ok(parsed)
}

fn validate_asset_references(project: &Project) -> Result<(), ErrorInfo> {
    for reference in project.scene.asset_references() {
        if !project.assets.contains_key(&reference.asset) {
            let location = match &reference.precomp {
                Some(precomp) => format!("precomp `{precomp}` node `{}`", reference.node),
                None => format!("node `{}`", reference.node),
            };
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                format!("{location} references unmapped asset `{}`", reference.asset),
            ));
        }
    }
    if let Some(timeline) = &project.timeline {
        for track in &timeline.tracks {
            for clip in &track.clips {
                if let Some(asset) = &clip.asset {
                    if !project.assets.contains_key(asset) {
                        return Err(ErrorInfo::new(
                            ErrorCode::InvalidArgument,
                            format!(
                                "timeline clip `{}` on track `{}` references unmapped asset `{asset}`",
                                clip.id, track.id
                            ),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn validate_after_operation(
    project: &Project,
    op_index: usize,
    op: &str,
) -> Result<(), ErrorInfo> {
    project
        .validate()
        .map_err(|error| wrap_op_error(op_index, op, engine_error(error)))?;
    validate_asset_references(project).map_err(|error| wrap_op_error(op_index, op, error))?;
    Ok(())
}

/// Run the full project validation on an already-invalid candidate so the
/// caller reports the same typed error as the old per-operation validation.
fn full_validation_error(project: &Project, op_index: usize, op: &str) -> Result<(), ErrorInfo> {
    match project.validate() {
        Ok(()) => Ok(()),
        Err(error) => Err(wrap_op_error(op_index, op, engine_error(error))),
    }
}

/// Cheap structural check for a node's track-matte reference. Any failure
/// falls back to full project validation to preserve the exact SceneError.
fn track_matte_relation_ok(scene: &Scene, id: &NodeId) -> bool {
    let Some(node) = scene.node(id) else {
        return false;
    };
    let Some(matte) = &node.track_matte else {
        return true;
    };
    if &matte.layer == id {
        return false;
    }
    let Some(layer_node) = scene.node(&matte.layer) else {
        return false;
    };
    if layer_node.parent != node.parent {
        return false;
    }
    let mut visited = BTreeSet::new();
    let mut current = Some(id.clone());
    while let Some(candidate) = current {
        if !visited.insert(candidate.clone()) {
            return false;
        }
        current = scene
            .node(&candidate)
            .and_then(|candidate_node| candidate_node.track_matte.as_ref())
            .map(|candidate_matte| candidate_matte.layer.clone());
    }
    true
}

fn node_has_unmapped_asset(project: &Project, node: &Node) -> bool {
    node.kind
        .asset()
        .is_some_and(|asset| !project.assets.contains_key(asset))
}

fn local_structural_and_asset_check(
    project: &Project,
    id: &NodeId,
    op_index: usize,
    op: &str,
) -> Result<(), ErrorInfo> {
    if let Some(node) = project.scene.node(id) {
        if node.track_matte.is_some() && !track_matte_relation_ok(&project.scene, id) {
            full_validation_error(project, op_index, op)?;
        }
        if node_has_unmapped_asset(project, node) {
            validate_asset_references(project)
                .map_err(|error| wrap_op_error(op_index, op, error))?;
        }
    }
    Ok(())
}

fn record_change_node(ctx: &mut PatchContext<'_>, id: &str) {
    if !ctx.changed_nodes.iter().any(|existing| existing == id) {
        ctx.changed_nodes.push(id.to_owned());
    }
}

fn check_deleted(ctx: &PatchContext<'_>, op_index: usize, id: &NodeId, field: &str) -> Result<(), ErrorInfo> {
    let id_text = id.to_string();
    if let Some(previous) = ctx.deleted.get(&id_text) {
        return Err(conflict_error(
            op_index,
            id,
            field,
            format!("operation on deleted node `{id}`: it was deleted by operation {previous}"),
            Some(*previous),
        ));
    }
    Ok(())
}

fn check_field_conflict(
    ctx: &PatchContext<'_>,
    op_index: usize,
    id: &NodeId,
    field: &str,
) -> Result<(), ErrorInfo> {
    let id_text = id.to_string();
    if let Some(previous) = ctx
        .touched
        .get(&(id_text.clone(), field.to_owned()))
    {
        return Err(conflict_error(
            op_index,
            id,
            field,
            format!("node `{id}` field `{field}` was already modified by operation {previous}"),
            Some(*previous),
        ));
    }
    Ok(())
}

fn touch_field(ctx: &mut PatchContext<'_>, op_index: usize, id: &NodeId, field: &str) {
    ctx.touched
        .insert((id.to_string(), field.to_owned()), op_index);
}

fn serialize_node_for_diff(node: &Node) -> Result<Value, ErrorInfo> {
    serde_json::to_value(node).map_err(|error| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("serialize node for patch diff: {error}"),
        )
    })
}

fn patch_field_value(node: &Node, value: &Value, field: &str) -> Result<Value, ErrorInfo> {
    let pointer = |path: &str| value.pointer(path).cloned().unwrap_or(Value::Null);
    let field_value = match field {
        "name" => pointer("/name"),
        "visible" => pointer("/visible"),
        "opacity" => pointer("/opacity"),
        "blend_mode" => pointer("/blend_mode"),
        "position" => pointer("/transform/position"),
        "rotation" => pointer("/transform/rotation"),
        "scale" => pointer("/transform/scale"),
        "anchor" => pointer("/transform/anchor"),
        "anchor_mode" => serde_json::to_value(node.anchor_mode).map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, format!("serialize anchor mode: {error}"))
        })?,
        "adjustment" => json!(node.adjustment),
        "tags" => json!(node.tags),
        "track_matte" => pointer("/track_matte"),
        "fill" => pointer("/material/fill"),
        "stroke_color" => pointer("/material/stroke/color"),
        "stroke_width" => pointer("/material/stroke/width"),
        "size" => match &node.kind {
            NodeKind::Ellipse { .. } => pointer("/radii"),
            _ => pointer("/size"),
        },
        "corner_radius" => pointer("/corner_radii"),
        "corner_top_left" => pointer("/corner_radii/top_left"),
        "corner_top_right" => pointer("/corner_radii/top_right"),
        "corner_bottom_right" => pointer("/corner_radii/bottom_right"),
        "corner_bottom_left" => pointer("/corner_radii/bottom_left"),
        "asset" => pointer("/asset"),
        "fit" => pointer("/fit"),
        "source_in" => pointer("/source_in"),
        "source_out" => pointer("/source_out"),
        "speed" => pointer("/speed"),
        "volume" => pointer("/volume"),
        "looped" => pointer("/looped"),
        "content" => pointer("/content"),
        "font_family" => pointer("/style/font_family"),
        "font_size" => pointer("/style/font_size"),
        "font_weight" => pointer("/style/font_weight"),
        "font_style" => {
            let raw = pointer("/style/font_style");
            if raw.is_null() {
                json!("normal")
            } else {
                raw
            }
        }
        "text_color" => pointer("/style/color"),
        "line_height" => pointer("/style/line_height"),
        "letter_spacing" => pointer("/style/letter_spacing"),
        "text_align" => pointer("/style/align"),
        "max_width" => pointer("/style/max_width"),
        "box_size" => pointer("/box_size"),
        "markup" => pointer("/markup"),
        "commands" => pointer("/commands"),
        "closed" => {
            let raw = pointer("/closed");
            if raw.is_null() {
                json!(false)
            } else {
                raw
            }
        }
        "fill_rule" => {
            let raw = pointer("/fill_rule");
            if raw.is_null() {
                json!("non_zero")
            } else {
                raw
            }
        }
        "precomp" => pointer("/precomp"),
        "time_offset" => pointer("/time_offset"),
        "time_scale" => pointer("/time_scale"),
        other => {
            return Err(ErrorInfo::new(
                ErrorCode::Internal,
                format!("patch diff has no value mapping for set field `{other}`"),
            ));
        }
    };
    Ok(field_value)
}

fn apply_update(
    ctx: &mut PatchContext<'_>,
    op_index: usize,
    id: &NodeId,
    set: &PatchSet,
    session_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    let id_text = id.to_string();
    if let Some(previous) = ctx.deleted.get(&id_text) {
        return Err(conflict_error(
            op_index,
            id,
            "node",
            format!("update after delete: node `{id}` was deleted by operation {previous}"),
            Some(*previous),
        ));
    }
    let Some(before_node) = ctx.project.scene.node(id).cloned() else {
        return Err(op_typed_error(
            ErrorCode::NotFound,
            op_index,
            "id",
            format!("scene node `{id}` does not exist"),
        ));
    };
    if let Some(locks) = ctx.locks {
        let fields: Vec<&str> = set.fields.iter().map(String::as_str).collect();
        locks.check_update_fields(
            &format!("patch operation {op_index} (node.update)"),
            id,
            &fields,
        )?;
    }
    for field in &set.fields {
        check_field_conflict(ctx, op_index, id, field)?;
    }
    let mut candidate = before_node.clone();
    apply_node_edits(
        &mut candidate,
        &set.edit,
        false,
        ctx.project.fps,
        session_id,
    )
    .map_err(|error| wrap_op_error(op_index, "node.update", error))?;
    validate_precomp_source(&ctx.project.scene, &candidate)
        .map_err(|error| wrap_op_error(op_index, "node.update", error))?;
    ctx.project
        .scene
        .update_node(id, move |node| {
            *node = candidate;
            Ok(())
        })
        .map_err(|error| wrap_op_error(op_index, "node.update", scene_error(error)))?;
    local_structural_and_asset_check(ctx.project, id, op_index, "node.update")?;
    let after_node = ctx
        .project
        .scene
        .node(id)
        .cloned()
        .ok_or_else(|| ErrorInfo::new(ErrorCode::Internal, "updated node vanished"))?;
    let before_serialized = serialize_node_for_diff(&before_node)?;
    let after_serialized = serialize_node_for_diff(&after_node)?;
    let mut field_diffs = Vec::new();
    for field in &set.fields {
        let before_value = patch_field_value(&before_node, &before_serialized, field)?;
        let after_value = patch_field_value(&after_node, &after_serialized, field)?;
        if before_value != after_value {
            field_diffs.push(json!({
                "field": field,
                "before": before_value,
                "after": after_value,
            }));
        }
    }
    for field in &set.fields {
        touch_field(ctx, op_index, id, field);
    }
    if !field_diffs.is_empty() {
        ctx.changes.push(json!({
            "operation": op_index,
            "op": "node.update",
            "id": id_text,
            "change": "updated",
            "fields": field_diffs,
        }));
        record_change_node(ctx, &id_text);
    }
    Ok(())
}

fn apply_create(
    ctx: &mut PatchContext<'_>,
    op_index: usize,
    id: &NodeId,
    kind: &'static str,
    parent: &Option<NodeId>,
    set: &PatchSet,
    session_id: Option<&str>,
) -> Result<(), ErrorInfo> {
    let id_text = id.to_string();
    if let Some(previous) = ctx.created.get(&id_text) {
        return Err(conflict_error(
            op_index,
            id,
            "id",
            format!("duplicate create: node `{id}` was already created by operation {previous}"),
            Some(*previous),
        ));
    }
    if let Some(previous) = ctx.deleted.get(&id_text) {
        return Err(conflict_error(
            op_index,
            id,
            "id",
            format!("duplicate id: node `{id}` was deleted by operation {previous}"),
            Some(*previous),
        ));
    }
    if ctx.project.scene.node(id).is_some() {
        return Err(conflict_error(
            op_index,
            id,
            "id",
            format!("create duplicate id: scene node `{id}` already exists"),
            None,
        ));
    }
    if let Some(parent_id) = parent {
        check_deleted(ctx, op_index, parent_id, "parent")?;
        if ctx.project.scene.node(parent_id).is_none() {
            return Err(op_typed_error(
                ErrorCode::NotFound,
                op_index,
                "parent",
                format!("parent node `{parent_id}` does not exist"),
            ));
        }
    }
    if let Some(locks) = ctx.locks {
        locks.check_create(
            &format!("patch operation {op_index} (node.create)"),
            id,
            parent.as_ref(),
        )?;
    }
    for field in &set.fields {
        check_field_conflict(ctx, op_index, id, field)?;
    }
    let mut node = Node::new(
        id.clone(),
        placeholder_kind(kind).map_err(|error| {
            ErrorInfo::new(ErrorCode::Internal, error.message)
        })?,
    );
    apply_node_edits(&mut node, &set.edit, true, ctx.project.fps, session_id)
        .map_err(|error| wrap_op_error(op_index, "node.create", error))?;
    validate_precomp_source(&ctx.project.scene, &node)
        .map_err(|error| wrap_op_error(op_index, "node.create", error))?;
    if let Some(parent_id) = parent {
        node.parent = Some(parent_id.clone());
    }
    ctx.project
        .scene
        .add_node(node)
        .map_err(|error| wrap_op_error(op_index, "node.create", scene_error(error)))?;
    local_structural_and_asset_check(ctx.project, id, op_index, "node.create")?;
    let created = ctx
        .project
        .scene
        .node(id)
        .cloned()
        .ok_or_else(|| ErrorInfo::new(ErrorCode::Internal, "created node vanished"))?;
    let created_serialized = serialize_node_for_diff(&created)?;
    ctx.created.insert(id_text.clone(), op_index);
    for field in &set.fields {
        touch_field(ctx, op_index, id, field);
    }
    let parent_value: Option<String> = parent.as_ref().map(ToString::to_string);
    let mut fields = vec![
        json!({"field": "kind", "before": Value::Null, "after": kind}),
        json!({"field": "parent", "before": Value::Null, "after": &parent_value}),
    ];
    for field in &set.fields {
        let after_value = patch_field_value(&created, &created_serialized, field)?;
        fields.push(json!({
            "field": field,
            "before": Value::Null,
            "after": after_value,
        }));
    }
    ctx.changes.push(json!({
        "operation": op_index,
        "op": "node.create",
        "id": id_text,
        "change": "created",
        "kind": kind,
        "parent": &parent_value,
        "fields": fields,
    }));
    record_change_node(ctx, &id_text);
    Ok(())
}

fn apply_delete(
    ctx: &mut PatchContext<'_>,
    op_index: usize,
    id: &NodeId,
) -> Result<(), ErrorInfo> {
    let id_text = id.to_string();
    if let Some(previous) = ctx.deleted.get(&id_text) {
        return Err(conflict_error(
            op_index,
            id,
            "deleted",
            format!("duplicate delete: node `{id}` was already deleted by operation {previous}"),
            Some(*previous),
        ));
    }
    if ctx.project.scene.node(id).is_none() {
        return Err(op_typed_error(
            ErrorCode::NotFound,
            op_index,
            "id",
            format!("scene node `{id}` does not exist"),
        ));
    }
    if let Some(locks) = ctx.locks {
        locks.check_delete(
            &format!("patch operation {op_index} (node.delete)"),
            &ctx.project.scene,
            id,
        )?;
    }
    let removed = ctx
        .project
        .scene
        .remove_subtree(id)
        .map_err(|error| wrap_op_error(op_index, "node.delete", scene_error(error)))?;
    let removed_nodes: BTreeSet<NodeId> = removed.iter().map(|node| node.id.clone()).collect();
    let html_states_broken = ctx
        .project
        .html_states
        .keys()
        .any(|node_id| removed_nodes.contains(node_id));
    let track_matte_broken = ctx.project.scene.nodes().any(|node| {
        node.track_matte
            .as_ref()
            .is_some_and(|matte| removed_nodes.contains(&matte.layer))
    });
    if html_states_broken || track_matte_broken {
        full_validation_error(ctx.project, op_index, "node.delete")?;
    }
    let removed_ids: Vec<String> = removed.iter().map(|node| node.id.to_string()).collect();
    for removed_id in &removed_ids {
        ctx.deleted.insert(removed_id.clone(), op_index);
    }
    ctx.changes.push(json!({
        "operation": op_index,
        "op": "node.delete",
        "id": id_text,
        "change": "deleted",
        "removed": removed_ids,
        "fields": [],
    }));
    for removed_id in &removed_ids {
        record_change_node(ctx, removed_id);
    }
    Ok(())
}

fn sibling_index(scene: &Scene, id: &NodeId) -> Result<usize, ErrorInfo> {
    let node = scene.node(id).ok_or_else(|| {
        ErrorInfo::new(ErrorCode::Internal, format!("node `{id}` missing for sibling index"))
    })?;
    let position = match &node.parent {
        Some(parent) => scene
            .node(parent)
            .and_then(|parent| parent.children.iter().position(|child| child == id)),
        None => scene.roots().iter().position(|root| root == id),
    };
    position.ok_or_else(|| {
        ErrorInfo::new(
            ErrorCode::Internal,
            format!("node `{id}` missing from its sibling list"),
        )
    })
}

fn apply_reparent(
    ctx: &mut PatchContext<'_>,
    op_index: usize,
    id: &NodeId,
    parent: &Option<NodeId>,
    index: Option<usize>,
) -> Result<(), ErrorInfo> {
    check_deleted(ctx, op_index, id, "parent")?;
    let Some(before_node) = ctx.project.scene.node(id).cloned() else {
        return Err(op_typed_error(
            ErrorCode::NotFound,
            op_index,
            "id",
            format!("scene node `{id}` does not exist"),
        ));
    };
    if let Some(parent_id) = parent {
        check_deleted(ctx, op_index, parent_id, "parent")?;
        if ctx.project.scene.node(parent_id).is_none() {
            return Err(op_typed_error(
                ErrorCode::NotFound,
                op_index,
                "parent",
                format!("parent node `{parent_id}` does not exist"),
            ));
        }
        if ctx
            .project
            .scene
            .subtree_preorder(id)
            .iter()
            .any(|candidate| candidate == parent_id)
        {
            return Err(conflict_error(
                op_index,
                id,
                "parent",
                format!(
                    "reparent cycle: node `{id}` cannot move under itself or descendant `{parent_id}`"
                ),
                None,
            ));
        }
    }
    if let Some(locks) = ctx.locks {
        locks.check_reparent(
            &format!("patch operation {op_index} (node.reparent)"),
            &ctx.project.scene,
            id,
            parent.as_ref(),
        )?;
    }
    check_field_conflict(ctx, op_index, id, "parent")?;
    let before_parent = before_node.parent.as_ref().map(ToString::to_string);
    let before_index = sibling_index(&ctx.project.scene, id)?;
    if let Err(error) = ctx.project.scene.reparent(id, parent.as_ref(), index) {
        return Err(match error {
            ninocut_scene::SceneError::Cycle { .. } => conflict_error(
                op_index,
                id,
                "parent",
                format!("reparent cycle: node `{id}` cannot move under itself or a descendant"),
                None,
            ),
            ninocut_scene::SceneError::InvalidIndex { index, length } => op_error(
                op_index,
                "index",
                format!(
                    "index {index} is out of range for length {length}; reparent index must be in 0..={length}"
                ),
            ),
            other => wrap_op_error(op_index, "node.reparent", scene_error(other)),
        });
    }
    validate_after_operation(ctx.project, op_index, "node.reparent")?;
    touch_field(ctx, op_index, id, "parent");
    let after_node = ctx
        .project
        .scene
        .node(id)
        .cloned()
        .ok_or_else(|| ErrorInfo::new(ErrorCode::Internal, "reparented node vanished"))?;
    let after_parent = after_node.parent.as_ref().map(ToString::to_string);
    let after_index = sibling_index(&ctx.project.scene, id)?;
    let mut field_diffs = Vec::new();
    if before_parent != after_parent {
        field_diffs.push(json!({
            "field": "parent",
            "before": before_parent,
            "after": after_parent,
        }));
    }
    if before_index != after_index {
        field_diffs.push(json!({
            "field": "index",
            "before": before_index,
            "after": after_index,
        }));
    }
    if !field_diffs.is_empty() {
        let id_text = id.to_string();
        ctx.changes.push(json!({
            "operation": op_index,
            "op": "node.reparent",
            "id": id_text,
            "change": "reparented",
            "fields": field_diffs,
        }));
        record_change_node(ctx, &id_text);
    }
    Ok(())
}

fn run_operations(
    ctx: &mut PatchContext<'_>,
    operations: &[PatchOperation],
    session_id: Option<&str>,
    preexisting_asset_error: bool,
    strict_validate: bool,
) -> Result<(), ErrorInfo> {
    for (op_index, operation) in operations.iter().enumerate() {
        match operation {
            PatchOperation::NodeUpdate { id, set } => {
                apply_update(ctx, op_index, id, set, session_id)?;
            }
            PatchOperation::NodeCreate {
                id,
                kind,
                parent,
                set,
            } => {
                apply_create(ctx, op_index, id, kind, parent, set, session_id)?;
            }
            PatchOperation::NodeDelete { id } => {
                apply_delete(ctx, op_index, id)?;
            }
            PatchOperation::NodeReparent { id, parent, index } => {
                apply_reparent(ctx, op_index, id, parent, *index)?;
            }
        }
        if strict_validate || (op_index == 0 && preexisting_asset_error) {
            validate_after_operation(ctx.project, op_index, operation.name())?;
        }
    }
    Ok(())
}

fn new_patch_context<'a>(
    project: &'a mut Project,
    locks: Option<&'a TemplateLocks>,
) -> PatchContext<'a> {
    PatchContext {
        project,
        locks,
        touched: BTreeMap::new(),
        deleted: BTreeMap::new(),
        created: BTreeMap::new(),
        changes: Vec::new(),
        changed_nodes: Vec::new(),
    }
}

fn apply_operations(
    project: &mut Project,
    operations: &[PatchOperation],
    session_id: Option<&str>,
) -> Result<(Vec<Value>, Vec<String>), ErrorInfo> {
    apply_operations_with_locks(project, operations, session_id, None)
}

fn apply_operations_with_locks(
    project: &mut Project,
    operations: &[PatchOperation],
    session_id: Option<&str>,
    locks: Option<&TemplateLocks>,
) -> Result<(Vec<Value>, Vec<String>), ErrorInfo> {
    if operations.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let preexisting_asset_error = validate_asset_references(project).is_err();
    let mut working = project.clone();
    let (changes, changed_nodes) = {
        let mut ctx = new_patch_context(&mut working, locks);
        run_operations(
            &mut ctx,
            operations,
            session_id,
            preexisting_asset_error,
            false,
        )?;
        (ctx.changes, ctx.changed_nodes)
    };
    let last_index = operations.len() - 1;
    let last_operation = &operations[last_index];
    if let Err(final_error) =
        validate_after_operation(&working, last_index, last_operation.name())
    {
        // Localized checks cover every mutation; if full validation still
        // fails, replay the old per-operation validation path to preserve the
        // first failing operation index and exact error.
        let mut replay = project.clone();
        let mut replay_ctx = new_patch_context(&mut replay, locks);
        run_operations(
            &mut replay_ctx,
            operations,
            session_id,
            false,
            true,
        )?;
        return Err(final_error);
    }
    *project = working;
    Ok((changes, changed_nodes))
}

fn print_human(payload: &Value) {
    let mode = if payload["dry_run"].as_bool() == Some(true) {
        "patch valid (dry-run)"
    } else {
        "patch applied"
    };
    println!(
        "{mode}: {} operation(s), {} node(s) changed, revision {} -> {}",
        payload["operations"].as_u64().unwrap_or(0),
        payload["changed_nodes"]
            .as_array()
            .map_or(0, std::vec::Vec::len),
        payload["before"]["revision"].as_str().unwrap_or("?"),
        payload["after"]["revision"].as_str().unwrap_or("?")
    );
    if payload["changed"].as_bool() == Some(false) {
        println!("  no changes");
    }
    if let Some(changes) = payload["changes"].as_array() {
        for change in changes {
            let op = change["op"].as_str().unwrap_or("?");
            let id = change["id"].as_str().unwrap_or("?");
            let operation = change["operation"].as_u64().unwrap_or(0);
            let mut parts = Vec::new();
            if let Some(fields) = change["fields"].as_array() {
                for field in fields {
                    let name = field["field"].as_str().unwrap_or("?");
                    let before = serde_json::to_string(&field["before"]).unwrap_or_default();
                    let after = serde_json::to_string(&field["after"]).unwrap_or_default();
                    parts.push(format!("{name} {before} -> {after}"));
                }
            }
            if let Some(removed) = change["removed"].as_array() {
                let ids: Vec<&str> = removed.iter().filter_map(Value::as_str).collect();
                parts.push(format!("removed {}", ids.join(", ")));
            }
            let detail = if parts.is_empty() {
                change["change"].as_str().unwrap_or("changed").to_owned()
            } else {
                parts.join("; ")
            };
            println!("  operation {operation} {op} `{id}`: {detail}");
        }
    }
}

pub fn dispatch(
    command: ProjectPatchCommand,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    match command {
        ProjectPatchCommand::Apply {
            file,
            dry_run,
            expected_revision,
            project: project_arg,
        } => apply_patch(
            &file,
            dry_run,
            expected_revision.as_deref(),
            project_arg,
            session_id,
            output,
        ),
    }
}

enum PatchRollbackOutcome {
    NothingToDo,
    Restored { notify_error: Option<ErrorInfo> },
    Skipped(String),
    RestoreFailed(std::io::Error),
}

fn rollback_patch_written(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
) -> PatchRollbackOutcome {
    let current = match read_project_json_bytes(project_file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return PatchRollbackOutcome::Skipped(format!(
                "current project bytes could not be read safely: {}",
                error.message
            ))
        }
    };
    if current == original_bytes {
        return PatchRollbackOutcome::NothingToDo;
    }
    if current != written_bytes {
        return PatchRollbackOutcome::Skipped(format!(
            "project file was modified externally after save (current sha256 {}, written sha256 {}); external changes preserved",
            sha256_hex(&current),
            sha256_hex(written_bytes)
        ));
    }
    if let Err(error) = crate::session::write_atomic_exact(project_file, original_bytes) {
        return PatchRollbackOutcome::RestoreFailed(error);
    }
    let notify_error = crate::session::notify_project_changed(session_id).err();
    PatchRollbackOutcome::Restored { notify_error }
}

fn append_error_detail(mut error: ErrorInfo, detail: String) -> ErrorInfo {
    error.message = format!("{}; {detail}", error.message);
    error
}

fn patch_save_failure(cause: ErrorInfo, outcome: PatchRollbackOutcome) -> ErrorInfo {
    match outcome {
        PatchRollbackOutcome::NothingToDo => cause,
        PatchRollbackOutcome::Restored { notify_error: None } => append_error_detail(
            cause,
            "rollback restored the exact original project bytes".to_owned(),
        ),
        PatchRollbackOutcome::Restored {
            notify_error: Some(notify),
        } => append_error_detail(
            cause,
            format!(
                "rollback restored the exact original project bytes, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        PatchRollbackOutcome::Skipped(reason) => {
            append_error_detail(cause, format!("rollback was not applied: {reason}"))
        }
        PatchRollbackOutcome::RestoreFailed(restore) => append_error_detail(
            cause,
            format!("additionally failed to restore exact original project bytes: {restore}"),
        ),
    }
}

fn patch_verification_failure(
    project_file: &Path,
    session_id: &str,
    original_bytes: &[u8],
    written_bytes: &[u8],
    reason: String,
) -> ErrorInfo {
    match rollback_patch_written(project_file, session_id, original_bytes, written_bytes) {
        PatchRollbackOutcome::NothingToDo => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); project file currently matches the original bytes"
            ),
        ),
        PatchRollbackOutcome::Restored { notify_error: None } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored"
            ),
        ),
        PatchRollbackOutcome::Restored {
            notify_error: Some(notify),
        } => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); the exact original project bytes were restored, but rollback watcher notification failed: {}",
                notify.message
            ),
        ),
        PatchRollbackOutcome::Skipped(skip_reason) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); rollback was not applied: {skip_reason}"
            ),
        ),
        PatchRollbackOutcome::RestoreFailed(restore) => ErrorInfo::new(
            ErrorCode::Internal,
            format!(
                "saved project could not be verified ({reason}); additionally failed to restore exact original project bytes: {restore}"
            ),
        ),
    }
}

fn apply_patch(
    patch_file: &Path,
    dry_run: bool,
    expected_revision: Option<&str>,
    project_arg: ProjectArg,
    session_id: Option<&str>,
    output: Output,
) -> Result<(), ErrorInfo> {
    let session = crate::session_required(session_id)?;
    let project_file = crate::resolve_project_path(project_arg.project, session_id)?;
    let project_raw = read_project_json_string(&project_file)?;
    let mut project = Project::from_json(&project_raw).map_err(engine_error)?;
    let before_revision = sha256_hex(project_raw.as_bytes());
    let before_scene_hash = project.scene.content_hash_hex().map_err(scene_error)?;
    let before_node_count = project.scene.node_count();
    let template_locks = template::load_guard_for_project(&project_file, &project)?;

    let patch_raw = read_session_text_file(patch_file, session_id, "patch", MAX_PATCH_BYTES)?;
    let operations = parse_patch_document(&patch_raw)?;
    if let Some(expected) = expected_revision {
        let expected = expected.trim();
        if expected.is_empty() {
            return Err(ErrorInfo::new(
                ErrorCode::InvalidArgument,
                "expected-revision must not be empty",
            ));
        }
        if !expected.eq_ignore_ascii_case(&before_revision) {
            return Err(stale_revision_error(
                expected,
                &before_revision,
                "project revision mismatch",
            ));
        }
    }

    let (changes, changed_nodes) = apply_operations_with_locks(
        &mut project,
        &operations,
        session_id,
        template_locks.as_ref(),
    )?;
    let changed = !changes.is_empty();
    let after_scene_hash = if changed {
        project.scene.content_hash_hex().map_err(scene_error)?
    } else {
        before_scene_hash.clone()
    };
    let projected_json = if changed {
        Some(project.to_json_pretty().map_err(engine_error)?)
    } else {
        None
    };
    let projected_raw = projected_json.as_ref().map(|json| {
        let mut raw = String::with_capacity(json.len() + 1);
        raw.push_str(json);
        raw.push('\n');
        raw
    });

    let after_revision = if !changed {
        before_revision.clone()
    } else if dry_run {
        projected_raw
            .as_ref()
            .map(|raw| sha256_hex(raw.as_bytes()))
            .unwrap_or_else(|| before_revision.clone())
    } else {
        let current = match read_project_json_bytes(&project_file) {
            Ok(bytes) => bytes,
            Err(error) => {
                if !project_file.exists() {
                    return Err(stale_revision_error(
                        &before_revision,
                        "missing",
                        "project file disappeared after patch load",
                    ));
                }
                if error.code == ErrorCode::InvalidArgument {
                    return Err(stale_revision_error(
                        &before_revision,
                        "unreadable_or_oversized",
                        "project changed after patch load",
                    ));
                }
                return Err(error);
            }
        };
        if current != project_raw.as_bytes() {
            let actual = sha256_hex(&current);
            return Err(stale_revision_error(
                &before_revision,
                &actual,
                "project changed after patch load",
            ));
        }
        if let Some(json) = &projected_json {
            Project::save_pretty_json(&project_file, json).map_err(engine_error)?;
        } else {
            project.save(&project_file).map_err(engine_error)?;
        }
        let written: &[u8] = projected_raw
            .as_ref()
            .map(|raw| raw.as_bytes())
            .unwrap_or(&[]);
        let saved_bytes = match read_project_json_bytes(&project_file) {
            Ok(bytes) => bytes,
            Err(error) => {
                return Err(patch_verification_failure(
                    &project_file,
                    session,
                    project_raw.as_bytes(),
                    written,
                    format!("read saved project failed: {}", error.message),
                ))
            }
        };
        if saved_bytes != written {
            let expected = sha256_hex(written);
            let actual = sha256_hex(&saved_bytes);
            return Err(patch_verification_failure(
                &project_file,
                session,
                project_raw.as_bytes(),
                written,
                format!(
                    "saved bytes do not match expected canonical output (expected {expected}, actual {actual})"
                ),
            ));
        }
        if let Err(error) = crate::session::notify_project_changed(session) {
            let outcome = rollback_patch_written(
                &project_file,
                session,
                project_raw.as_bytes(),
                written,
            );
            return Err(patch_save_failure(error, outcome));
        }
        sha256_hex(&saved_bytes)
    };

    let mut payload = project_payload(&project_file, session_id);
    payload["schema"] = json!(PATCH_RESULT_SCHEMA);
    payload["patch"] = json!(patch_file.display().to_string());
    payload["patch_schema"] = json!(PATCH_SCHEMA);
    payload["dry_run"] = json!(dry_run);
    payload["applied"] = json!(!dry_run);
    payload["valid"] = json!(true);
    payload["operations"] = json!(operations.len());
    payload["changed"] = json!(changed);
    payload["changes"] = json!(changes);
    payload["changed_nodes"] = json!(changed_nodes);
    payload["before"] = json!({
        "revision": &before_revision,
        "scene_hash": &before_scene_hash,
        "nodes": before_node_count,
    });
    payload["after"] = json!({
        "revision": &after_revision,
        "scene_hash": &after_scene_hash,
        "nodes": project.scene.node_count(),
    });
    payload["state"] = json!({
        "name": &project.name,
        "fps": format!("{}/{}", project.fps.numerator, project.fps.denominator),
        "width": project.scene.width(),
        "height": project.scene.height(),
        "background": project.scene.background(),
        "nodes": project.scene.node_count(),
        "precomps": project.scene.precomp_count(),
        "assets": project.assets.len(),
        "timeline": project.timeline.is_some(),
    });
    payload["diagnostics"] = json!([]);
    payload["limits"] = json!({
        "max_patch_bytes": MAX_PATCH_BYTES,
        "max_project_json_bytes": MAX_PROJECT_JSON_BYTES,
        "max_operations": MAX_PATCH_OPERATIONS,
        "supported_operations": SUPPORTED_OPERATIONS,
        "supported_set_fields": SUPPORTED_SET_FIELDS,
        "revision": "SHA-256 hex of current project.json raw bytes; checked against the single loaded project and re-checked immediately before atomic save",
        "concurrency": "No OS file lock: another writer between the final revision check and the atomic rename can invalidate the check. Use --expected-revision and retry on stale_revision.",
        "no_op": "Apply mode with changed=false validates the patch but does not rewrite project.json or notify the watcher; applied=true means apply mode was requested (dry_run=false), while changed reflects whether any operation changed project state.",
        "merge": "No three-way merge; operations apply sequentially in memory and duplicate node+field mutations, duplicate creates, operations on deleted nodes, and reparent cycles fail typed.",
        "validation": "Project/scene/timeline/precomp/tag structural validation plus scene/timeline asset-mapping checks after each operation. Installed font/plugin availability, render-time diagnostics, and media decoding are not resolved.",
    });
    if output.is_json() {
        output.success("project.patch.apply", &payload)
    } else {
        print_human(&payload);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let unique = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "ninocut-patch-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn rollback_restores_exact_original_bytes_without_appending_newline() {
        let root = temp_dir("rollback");
        let project_file = root.join("project.json");
        let original = b"{\"a\":1}";
        let written = b"{\"a\":2}\n";
        std::fs::write(&project_file, written).unwrap();
        let outcome = rollback_patch_written(
            &project_file,
            "missing-session-for-test",
            original,
            written,
        );
        match outcome {
            PatchRollbackOutcome::Restored { notify_error } => {
                assert!(
                    notify_error.is_some(),
                    "watcher notify failure must be reported"
                );
            }
            _ => panic!("expected restored rollback outcome"),
        }
        assert_eq!(std::fs::read(&project_file).unwrap(), original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_skips_when_external_edit_replaced_written_bytes() {
        let root = temp_dir("external");
        let project_file = root.join("project.json");
        let original = b"original";
        let written = b"written";
        let external = b"external";
        std::fs::write(&project_file, external).unwrap();
        let outcome = rollback_patch_written(
            &project_file,
            "missing-session-for-test",
            original,
            written,
        );
        assert!(matches!(outcome, PatchRollbackOutcome::Skipped(_)));
        assert_eq!(std::fs::read(&project_file).unwrap(), external);
        let _ = std::fs::remove_dir_all(root);
    }

    fn large_project() -> Project {
        use ninocut_core::Vec2;
        let mut project = Project::new("LargePatch", 320.0, 180.0).unwrap();
        for index in 0..500 {
            let id = NodeId::new(format!("n{index:03}")).unwrap();
            let node = Node::rect(id, Vec2::new(10.0, 20.0));
            project.scene.add_node(node).unwrap();
        }
        project
    }

    #[test]
    fn large_multi_operation_patch_applies_and_validates_once() {
        let mut project = large_project();
        let mut operations = Vec::new();
        for index in 0..500 {
            operations.push(json!({
                "op": "node.update",
                "id": format!("n{index:03}"),
                "set": {"name": format!("Renamed {index}")}
            }));
        }
        for index in 0..500 {
            operations.push(json!({
                "op": "node.create",
                "id": format!("c{index:03}"),
                "kind": "rect",
                "set": {"size": [4, 5]}
            }));
        }
        let document = json!({
            "schema": PATCH_SCHEMA,
            "operations": operations,
        });
        let parsed = parse_patch_document(&document.to_string()).unwrap();
        assert_eq!(parsed.len(), MAX_PATCH_OPERATIONS);
        let (changes, changed_nodes) =
            apply_operations(&mut project, &parsed, None).unwrap();
        assert_eq!(changes.len(), 1000);
        assert_eq!(changed_nodes.len(), 1000);
        assert_eq!(project.scene.node_count(), 1000);
        assert_eq!(
            project.scene.node(&NodeId::new("n499").unwrap()).unwrap().name,
            "Renamed 499"
        );
        project.validate().unwrap();
    }

    #[test]
    fn deferred_validation_keeps_first_failing_operation_index() {
        let mut project = large_project();
        let original_nodes = project.scene.node_count();
        let document = json!({
            "schema": PATCH_SCHEMA,
            "operations": [
                {"op": "node.update", "id": "n000", "set": {"name": "Updated"}},
                {"op": "node.create", "id": "broken", "kind": "rect",
                 "set": {"size": [4, 5], "track_matte": "missing-matte"}}
            ]
        });
        let parsed = parse_patch_document(&document.to_string()).unwrap();
        let error = match apply_operations(&mut project, &parsed, None) {
            Err(error) => error,
            Ok(_) => panic!("expected validation error"),
        };
        assert!(error.message.contains("patch operation 1"), "{}", error.message);
        assert!(error.message.contains("track matte"), "{}", error.message);
        assert_eq!(project.scene.node_count(), original_nodes);
        assert_eq!(
            project.scene.node(&NodeId::new("n000").unwrap()).unwrap().name,
            "n000"
        );
    }
}
